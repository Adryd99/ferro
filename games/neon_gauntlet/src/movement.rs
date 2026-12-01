//! Arena movement and interactive props: emerald jump pads, cyber-dash ability,
//! respawning health pickups and spinning energy monoliths.

use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::{InputControlled, InputFrame, ViewAngles};
use ferro_physics::MoveState;
use ferro_scene::{Attachment, PointLight};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{DashAbility, Health, HealthPickup, JumpPad, SpinProp};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`jump_pads`] system.
pub const JUMP_PADS: &str = "neon_jump_pads";

/// Name of the [`dash`] system.
pub const DASH: &str = "neon_dash";

/// Name of the [`pickups`] system.
pub const PICKUPS: &str = "neon_pickups";

/// Name of the [`spin_props`] system.
pub const SPIN_PROPS: &str = "neon_spin_props";

/// Y coordinate where inactive pickups/entities are stowed out of sight.
pub const STOWED_Y: f32 = -80.0;

/// Emitted when a jump pad launches the player.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JumpPadTriggered {
    /// Player entity launched.
    #[event(by)]
    pub by: Entity,
    /// Jump pad entity triggered.
    #[event(entity)]
    pub pad: Entity,
    /// Launch velocity applied in m/s.
    pub velocity: [f32; 3],
    /// Tick of the launch.
    pub tick: Tick,
}

/// Emitted when the player triggers a cyber-dash.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DashUsed {
    /// Player entity that dashed.
    #[event(by)]
    pub by: Entity,
    /// Unit horizontal dash direction.
    pub direction: [f32; 3],
    /// Tick of the dash.
    pub tick: Tick,
}

/// Emitted when the player collects a health pickup.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PickupCollected {
    /// Player entity healed.
    #[event(by)]
    pub by: Entity,
    /// Pickup entity collected.
    #[event(entity)]
    pub pickup: Entity,
    /// Hit points actually restored.
    pub healed: u32,
    /// Tick of collection.
    pub tick: Tick,
}

/// `neon_jump_pads` (`Gameplay`, before physics): launches any alive player standing on an
/// active [`JumpPad`] by overwriting `MoveState.velocity` and setting `grounded = false`.
pub fn jump_pads(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let players: Vec<(Entity, Vec3)> = world
        .query_filtered::<&Transform, With<InputControlled>>()
        .iter()
        .filter(|(entity, _)| {
            world
                .get::<Health>(*entity)
                .as_deref()
                .is_none_or(Health::is_alive)
        })
        .map(|(entity, transform)| (entity, transform.translation))
        .collect();
    if players.is_empty() {
        return;
    }

    let pads: Vec<(Entity, Vec3, JumpPad)> = world
        .query::<(&Transform, &JumpPad)>()
        .iter()
        .map(|(entity, (transform, pad))| (entity, transform.translation, pad.clone()))
        .collect();

    for (pad_entity, pad_pos, pad) in pads {
        if now < pad.ready_at {
            continue;
        }
        for &(player, player_pos) in &players {
            let dx = player_pos.x - pad_pos.x;
            let dz = player_pos.z - pad_pos.z;
            let dy = player_pos.y - pad_pos.y;
            let horiz_sq = dx * dx + dz * dz;
            if horiz_sq <= pad.radius * pad.radius && (-0.35..=1.25).contains(&dy) {
                let boost = Vec3::from_array(pad.boost_velocity);
                if let Some(move_state) = world.get_mut::<MoveState>(player) {
                    move_state.velocity = boost;
                    move_state.grounded = false;
                } else {
                    let _ = world.insert(
                        player,
                        MoveState {
                            velocity: boost,
                            grounded: false,
                        },
                    );
                }
                let cooldown = ticks_for_ms(pad.cooldown_ms, time.rate);
                if let Some(stored) = world.get_mut::<JumpPad>(pad_entity) {
                    stored.ready_at = after(now, cooldown);
                }
                world.send_event(JumpPadTriggered {
                    by: player,
                    pad: pad_entity,
                    velocity: pad.boost_velocity,
                    tick: now,
                });
                break;
            }
        }
    }
}

/// `neon_dash` (`Gameplay`, before physics): triggers a directional horizontal speed burst when
/// the player presses `DashAbility.action` off cooldown.
pub fn dash(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let current = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now);
    if !current {
        return;
    }

    let dashers: Vec<(Entity, DashAbility, f32)> = world
        .query_filtered::<(&DashAbility, &ViewAngles), With<InputControlled>>()
        .iter()
        .filter(|(entity, _)| {
            world
                .get::<Health>(*entity)
                .as_deref()
                .is_none_or(Health::is_alive)
        })
        .map(|(entity, (ability, view))| (entity, ability.clone(), view.yaw))
        .collect();

    for (player, ability, yaw_deg) in dashers {
        if now < ability.ready_at {
            continue;
        }
        let (pressed, forward_axis, right_axis) = {
            let frame = world.resource::<InputFrame>();
            (
                frame.is_pressed(&ability.action),
                frame.axis("MoveForward"),
                frame.axis("MoveRight"),
            )
        };
        if !pressed {
            continue;
        }

        let yaw_rad = yaw_deg.to_radians();
        let forward = Vec3::new(-libm::sinf(yaw_rad), 0.0, -libm::cosf(yaw_rad));
        let right = Vec3::new(libm::cosf(yaw_rad), 0.0, -libm::sinf(yaw_rad));
        let wish = forward * forward_axis + right * right_axis;
        let dir = wish.try_normalize().unwrap_or(forward);

        let cur_y = world
            .get::<MoveState>(player)
            .map_or(0.0, |state| state.velocity.y);
        let velocity = Vec3::new(
            dir.x * ability.speed,
            cur_y.max(ability.lift),
            dir.z * ability.speed,
        );
        if let Some(move_state) = world.get_mut::<MoveState>(player) {
            move_state.velocity = velocity;
            move_state.grounded = false;
        } else {
            let _ = world.insert(
                player,
                MoveState {
                    velocity,
                    grounded: false,
                },
            );
        }

        let cooldown = ticks_for_ms(ability.cooldown_ms, time.rate);
        if let Some(stored) = world.get_mut::<DashAbility>(player) {
            stored.ready_at = after(now, cooldown);
            stored.last_used = Some(now);
        }
        world.send_event(DashUsed {
            by: player,
            direction: dir.to_array(),
            tick: now,
        });
    }
}

/// `neon_pickups` (`Gameplay`): spins active [`HealthPickup`] orbs, heals injured players who
/// touch them, and stows collected orbs until they respawn.
pub fn pickups(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let secs = time.elapsed_secs() as f32;

    let players: Vec<(Entity, Vec3)> = world
        .query_filtered::<&Transform, With<InputControlled>>()
        .iter()
        .filter(|(entity, _)| {
            world
                .get::<Health>(*entity)
                .as_deref()
                .is_none_or(Health::is_alive)
        })
        .map(|(entity, transform)| (entity, transform.translation))
        .collect();

    let items: Vec<(Entity, Transform, HealthPickup)> = world
        .query::<(&Transform, &HealthPickup)>()
        .iter()
        .map(|(entity, (transform, pickup))| (entity, *transform, pickup.clone()))
        .collect();

    for (entity, mut transform, pickup) in items {
        let ready = now >= pickup.available_at;
        if !ready {
            transform.translation.y = STOWED_Y;
            if let Some(stored) = world.get_mut::<Transform>(entity) {
                *stored = transform;
            }
            set_child_point_lights(world, entity, 0.0);
            continue;
        }

        // Bob and spin smoothly when available.
        let bob = libm::sinf(secs * 3.0 + transform.translation.x * 0.7) * 0.16;
        transform.translation.y = pickup.base_y + bob;
        transform.rotation = Quat::from_rotation_y(secs * 1.8);
        if let Some(stored) = world.get_mut::<Transform>(entity) {
            *stored = transform;
        }
        set_child_point_lights(world, entity, pickup.light_intensity);

        // Check player overlap for healing.
        for &(player, player_pos) in &players {
            let dx = player_pos.x - transform.translation.x;
            let dz = player_pos.z - transform.translation.z;
            let dy = (player_pos.y + 0.9) - pickup.base_y;
            if dx * dx + dz * dz <= pickup.radius * pickup.radius && dy.abs() <= 1.6 {
                let healed = world
                    .get_mut::<Health>(player)
                    .map_or(0, |health| health.heal(pickup.heal_amount));
                if healed > 0 {
                    let respawn = ticks_for_ms(pickup.respawn_ms, time.rate);
                    if let Some(stored) = world.get_mut::<HealthPickup>(entity) {
                        stored.available_at = after(now, respawn);
                    }
                    if let Some(stored) = world.get_mut::<Transform>(entity) {
                        stored.translation.y = STOWED_Y;
                    }
                    set_child_point_lights(world, entity, 0.0);
                    world.send_event(PickupCollected {
                        by: player,
                        pickup: entity,
                        healed,
                        tick: now,
                    });
                    break;
                }
            }
        }
    }
}

/// `neon_spin_props` (`Gameplay`): deterministically rotates and bobs [`SpinProp`] meshes.
pub fn spin_props(world: &mut World) {
    let secs = world.resource::<SimTime>().elapsed_secs() as f32;
    let props: Vec<(Entity, SpinProp)> = world
        .query::<&SpinProp>()
        .iter()
        .map(|(entity, prop)| (entity, *prop))
        .collect();
    for (entity, prop) in props {
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            let yaw = (prop.yaw_deg_per_sec * secs).to_radians();
            let tilt = prop.tilt_deg.to_radians();
            transform.rotation =
                (Quat::from_rotation_y(yaw) * Quat::from_rotation_x(tilt)).normalize();
            transform.translation.y = prop.base_y + libm::sinf(secs * prop.bob_freq) * prop.bob_amp;
        }
    }
}

/// Sets the intensity of every `PointLight` on `parent` or its direct children.
pub(crate) fn set_child_point_lights(world: &mut World, parent: Entity, intensity: f32) {
    if let Some(light) = world.get_mut::<PointLight>(parent) {
        light.intensity = intensity;
    }
    let children: Vec<Entity> = world
        .query_filtered::<&Attachment, With<PointLight>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == parent)
        .map(|(entity, _)| entity)
        .collect();
    for child in children {
        if let Some(light) = world.get_mut::<PointLight>(child) {
            light.intensity = intensity;
        }
    }
}
