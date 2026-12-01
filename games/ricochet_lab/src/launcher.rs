//! Dual-mode physics launcher and gravity controller:
//! - `Fire` (LMB): launches a pooled dynamic [`RicochetOrb`] with high restitution and CCD.
//! - `Impulse` (RMB): casts a ray and triggers a radial shockwave on dynamic Rapier bodies.
//! - `ToggleGravity` (`G`): switches the chamber's `PhysicsConfig.gravity` between Earth and Moon!

use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::{InputControlled, InputFrame, ViewAngles};
use ferro_physics::{
    BodyKind, BodyVelocity, Layer, LayerMask, PhysicsConfig, PhysicsWorld, QueryFilter, Ray,
    RigidBody,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{
    ChamberConfig, ChamberPhase, ChamberState, LabProp, OrbLauncher, RicochetOrb,
};
use crate::physics_lab::{set_child_point_lights, trigger_child_burst};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`launcher`] system.
pub const LAUNCHER: &str = "lab_launcher";

/// Action that launches a dynamic ricochet orb (LMB).
pub const FIRE_ACTION: &str = "Fire";
/// Action that fires a radial force impulse (RMB).
pub const IMPULSE_ACTION: &str = "Impulse";
/// Action that toggles chamber-wide Moon/Low-Gravity mode (`G`).
pub const GRAVITY_ACTION: &str = "ToggleGravity";

/// Emitted when the player launches a dynamic bouncing [`RicochetOrb`].
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrbLaunched {
    /// Player entity who fired.
    #[event(by)]
    pub by: Entity,
    /// Pooled orb entity activated.
    #[event(entity)]
    pub orb: Entity,
    /// Unit launch direction.
    pub direction: [f32; 3],
    /// Tick launched.
    pub tick: Tick,
}

/// Emitted when the player fires a radial force shockwave impulse.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpulseFired {
    /// Player entity who fired.
    #[event(by)]
    pub by: Entity,
    /// World-space shockwave epicenter.
    pub point: [f32; 3],
    /// Number of dynamic bodies pushed by the shockwave.
    pub bodies_pushed: u32,
    /// Tick fired.
    pub tick: Tick,
}

/// Emitted when the player toggles chamber gravity (`G`).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GravityToggled {
    /// Player entity who toggled gravity.
    #[event(by)]
    pub by: Entity,
    /// `true` = Moon/Low-Gravity mode, `false` = Earth normal gravity.
    pub low_gravity: bool,
    /// Tick toggled.
    pub tick: Tick,
}

/// `lab_launcher` (`Gameplay`, before physics): handles orb launches, radial shockwaves and
/// chamber gravity toggles.
pub fn launcher(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let secs = time.elapsed_secs() as f32;

    let current = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now);
    if !current {
        return;
    }

    // Ignore input once chamber is solved.
    let solved = world
        .query::<&ChamberState>()
        .iter()
        .any(|(_, s)| s.phase == ChamberPhase::Solved);
    if solved {
        return;
    }

    let (fire_pressed, impulse_pressed, gravity_pressed) = {
        let frame = world.resource::<InputFrame>();
        (
            frame.is_pressed(FIRE_ACTION),
            frame.is_pressed(IMPULSE_ACTION),
            frame.is_pressed(GRAVITY_ACTION),
        )
    };
    if !fire_pressed && !impulse_pressed && !gravity_pressed {
        return;
    }

    let Some((player, player_pos, view, cfg)) = world
        .query_filtered::<(&Transform, &ViewAngles, &OrbLauncher), With<InputControlled>>()
        .iter()
        .next()
        .map(|(entity, (t, v, l))| (entity, t.translation, *v, l.clone()))
    else {
        return;
    };

    let eye = player_pos + Vec3::Y * 1.62;
    let forward = view_forward(view.yaw, view.pitch);

    // 1. Toggle chamber-wide gravity (`G`).
    if gravity_pressed {
        let low_g_y = world
            .query::<&ChamberConfig>()
            .iter()
            .next()
            .map_or(-2.1, |(_, c)| c.low_gravity_y);
        let mut now_low = false;
        for (_, state) in &mut world.query::<&mut ChamberState>() {
            state.low_gravity = !state.low_gravity;
            now_low = state.low_gravity;
        }
        let target_g = if now_low { low_g_y } else { -9.81 };
        if let Some(mut pcfg) = world.get_resource_mut::<PhysicsConfig>() {
            pcfg.gravity = Vec3::new(0.0, target_g, 0.0);
        } else {
            world.insert_resource(PhysicsConfig {
                gravity: Vec3::new(0.0, target_g, 0.0),
            });
        }
        // Gentle upward float nudge on dynamic props when activating low-G!
        if now_low {
            let props: Vec<Entity> = world.query::<&LabProp>().entities();
            for prop in props {
                let cur = world
                    .get::<BodyVelocity>(prop)
                    .map_or(BodyVelocity::default(), |v| *v);
                let _ = world.insert(
                    prop,
                    BodyVelocity {
                        linear: cur.linear + Vec3::new(0.0, 0.75, 0.0),
                        angular: cur.angular,
                    },
                );
            }
        }
        world.send_event(GravityToggled {
            by: player,
            low_gravity: now_low,
            tick: now,
        });
    }

    // 2. Launch dynamic RicochetOrb (LMB).
    if fire_pressed && now >= cfg.orb_ready_at {
        let orbs: Vec<(Entity, u32)> = world
            .query::<&RicochetOrb>()
            .iter()
            .map(|(e, orb)| (e, orb.slot))
            .collect();
        if !orbs.is_empty() {
            let desired_slot = world
                .query::<&ChamberState>()
                .iter()
                .next()
                .map_or(0, |(_, s)| s.next_orb_slot % orbs.len() as u32);
            let orb_entity = orbs
                .iter()
                .find(|(_, slot)| *slot == desired_slot)
                .map_or(orbs[0].0, |(e, _)| *e);

            let spawn_pos = eye + forward * 0.95;
            let launch_vel = forward * cfg.orb_speed;
            let light_intensity = world
                .get::<RicochetOrb>(orb_entity)
                .map_or(18.0, |o| o.light_intensity);

            // Switch pooled orb to Dynamic with CCD and launch velocity!
            let _ = world.insert(
                orb_entity,
                RigidBody {
                    kind: BodyKind::Dynamic,
                    gravity_scale: 0.52,
                    ccd: true,
                },
            );
            if let Some(tr) = world.get_mut::<Transform>(orb_entity) {
                *tr = Transform::from_translation(spawn_pos);
            }
            let _ = world.insert(
                orb_entity,
                BodyVelocity {
                    linear: launch_vel,
                    angular: Vec3::new(2.5, 4.0, -1.5),
                },
            );
            if let Some(orb) = world.get_mut::<RicochetOrb>(orb_entity) {
                orb.active = true;
                orb.bounces = 0;
                orb.prev_vel = launch_vel.to_array();
                orb.launched_at = now;
                orb.last_bounce_tick = now;
            }
            set_child_point_lights(world, orb_entity, light_intensity);

            let cd = ticks_for_ms(cfg.orb_cooldown_ms, time.rate);
            if let Some(l) = world.get_mut::<OrbLauncher>(player) {
                l.orb_ready_at = after(now, cd);
            }
            for (_, state) in &mut world.query::<&mut ChamberState>() {
                state.orbs_fired = state.orbs_fired.saturating_add(1);
                state.next_orb_slot = state.next_orb_slot.wrapping_add(1);
            }
            world.send_event(OrbLaunched {
                by: player,
                orb: orb_entity,
                direction: forward.to_array(),
                tick: now,
            });
        }
    }

    // 3. Radial shockwave force impulse (RMB).
    if impulse_pressed && now >= cfg.impulse_ready_at {
        let hit_point = world
            .get_resource::<PhysicsWorld>()
            .and_then(|physics| {
                let mask = LayerMask::from_layers(&[Layer::World, Layer::Debris]);
                let filter = QueryFilter::new(mask).excluding_entity(player);
                physics
                    .raycast(Ray::new(eye, forward), 35.0, &filter)
                    .map(|hit| hit.point)
            })
            .unwrap_or(eye + forward * 10.0);

        let radius = cfg.impulse_radius.max(0.5);
        let mut pushed = 0_u32;

        // Push every Dynamic LabProp and active RicochetOrb within radius!
        let dynamics: Vec<(Entity, Vec3)> = world
            .query::<(&RigidBody, &Transform)>()
            .iter()
            .filter(|(_, (rb, _))| rb.kind == BodyKind::Dynamic)
            .map(|(e, (_, t))| (e, t.translation))
            .collect();

        for (entity, pos) in dynamics {
            let delta = pos - hit_point;
            let dist = delta.length();
            if dist > radius {
                continue;
            }
            let falloff = 1.0 - 0.65 * (dist / radius);
            let dir =
                (delta.try_normalize().unwrap_or(forward) + Vec3::Y * 0.55).normalize_or_zero();
            let kick = dir * (cfg.impulse_strength * falloff);
            let cur = world
                .get::<BodyVelocity>(entity)
                .map_or(BodyVelocity::default(), |v| *v);
            let spin = Vec3::new(-dir.z * 4.5, 2.0, dir.x * 4.5) * falloff;
            let _ = world.insert(
                entity,
                BodyVelocity {
                    linear: cur.linear + kick,
                    angular: cur.angular + spin,
                },
            );
            pushed += 1;
        }

        // Trigger shockwave emitter on the chamber's shockwave marker if present.
        if let Some(fx_entity) = world.find_by_name("impulse_fx") {
            if let Some(tr) = world.get_mut::<Transform>(fx_entity) {
                tr.translation = hit_point;
            }
            trigger_child_burst(world, fx_entity, secs, now.0 as u32);
        }

        let cd = ticks_for_ms(cfg.impulse_cooldown_ms, time.rate);
        if let Some(l) = world.get_mut::<OrbLauncher>(player) {
            l.impulse_ready_at = after(now, cd);
        }
        for (_, state) in &mut world.query::<&mut ChamberState>() {
            state.impulses_fired = state.impulses_fired.saturating_add(1);
        }
        world.send_event(ImpulseFired {
            by: player,
            point: hit_point.to_array(),
            bodies_pushed: pushed,
            tick: now,
        });
    }
}

/// Computes unit forward vector from Ferro yaw/pitch degrees (`yaw 0` looks along `-Z`).
pub fn view_forward(yaw_deg: f32, pitch_deg: f32) -> Vec3 {
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let cos_p = libm::cosf(pitch);
    Vec3::new(
        -libm::sinf(yaw) * cos_p,
        libm::sinf(pitch),
        -libm::cosf(yaw) * cos_p,
    )
    .normalize_or_zero()
}
