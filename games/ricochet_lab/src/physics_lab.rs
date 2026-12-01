//! Ricochet bounce detection, GPU spark triggers and localized low-gravity test zones.

use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_physics::{BodyKind, BodyVelocity, RigidBody};
use ferro_scene::{Attachment, ParticleEmitter, PointLight};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{ChamberState, LowGravityZone, RicochetOrb};
use crate::ticks::ticks_for_ms;

/// Name of the [`orb_and_zones`] system.
pub const ORB_AND_ZONES: &str = "lab_orb_and_zones";

/// Y coordinate where inactive pooled orbs are stowed.
pub const STOWED_Y: f32 = -80.0;

/// Lifetime in milliseconds before a bouncing orb automatically retires back into the pool.
const ORB_LIFETIME_MS: u32 = 12_000;

/// Minimum ticks between bounce events on the same orb.
const BOUNCE_DEBOUNCE_TICKS: u64 = 5;

/// Emitted when an active [`RicochetOrb`] bounces off a wall, floor, bounce panel or crate.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrbBounced {
    /// Orb entity that bounced.
    #[event(entity)]
    pub orb: Entity,
    /// Cumulative bounce count on this orb (1 = first ricochet, 2 = double bank, ...).
    pub bounces: u32,
    /// World-space bounce position.
    pub position: [f32; 3],
    /// Tick of bounce.
    pub tick: Tick,
}

/// `lab_orb_and_zones` (`Gameplay`): detects dynamic orb ricochets from velocity deflection,
/// triggers 3D bounce sparks, retires expired orbs, and applies buoyancy in [`LowGravityZone`]s.
pub fn orb_and_zones(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let dt = time.dt();
    let secs = time.elapsed_secs() as f32;
    let max_age = u64::from(ticks_for_ms(ORB_LIFETIME_MS, time.rate));

    // 1. Track active RicochetOrbs for ricochet bounce detection & retirement.
    let orbs: Vec<(Entity, RicochetOrb, Vec3, Vec3)> = world
        .query::<(&RicochetOrb, &Transform)>()
        .iter()
        .filter(|(_, (o, _))| o.active)
        .map(|(e, (o, t))| {
            let vel = world
                .get::<BodyVelocity>(e)
                .map_or(Vec3::from_array(o.prev_vel), |v| v.linear);
            (e, o.clone(), t.translation, vel)
        })
        .collect();

    for (entity, mut orb, pos, cur_vel) in orbs {
        let age = now.0.saturating_sub(orb.launched_at.0);
        if age >= max_age || pos.y < -12.0 {
            stow_orb(world, entity, orb.slot);
            continue;
        }

        let prev = Vec3::from_array(orb.prev_vel);
        let prev_speed = prev.length();
        let cur_speed = cur_vel.length();

        // Detect bounce: sharp change in velocity direction (dot < 0.78) after launch grace ticks.
        if age >= 3
            && now.0.saturating_sub(orb.last_bounce_tick.0) >= BOUNCE_DEBOUNCE_TICKS
            && prev_speed > 2.0
            && cur_speed > 1.5
        {
            let cos_angle = (prev / prev_speed).dot(cur_vel / cur_speed);
            if cos_angle < 0.78 {
                orb.bounces = orb.bounces.saturating_add(1);
                orb.last_bounce_tick = now;
                let bounce_count = orb.bounces;
                trigger_child_burst(
                    world,
                    entity,
                    secs,
                    (now.0 as u32).wrapping_add(bounce_count),
                );

                for (_, state) in &mut world.query::<&mut ChamberState>() {
                    state.total_bounces = state.total_bounces.saturating_add(1);
                    state.max_orb_bounces = state.max_orb_bounces.max(bounce_count);
                }
                world.send_event(OrbBounced {
                    orb: entity,
                    bounces: bounce_count,
                    position: pos.to_array(),
                    tick: now,
                });
            }
        }

        orb.prev_vel = cur_vel.to_array();
        if let Some(stored) = world.get_mut::<RicochetOrb>(entity) {
            *stored = orb;
        }
    }

    // 2. Apply upward buoyancy to any Dynamic body inside a LowGravityZone.
    let zones: Vec<(Vec3, LowGravityZone)> = world
        .query::<(&Transform, &LowGravityZone)>()
        .iter()
        .map(|(_, (t, z))| (t.translation, *z))
        .collect();
    if zones.is_empty() {
        return;
    }

    let dynamics: Vec<(Entity, Vec3, BodyVelocity)> = world
        .query::<(&RigidBody, &Transform, &BodyVelocity)>()
        .iter()
        .filter(|(_, (rb, _, _))| rb.kind == BodyKind::Dynamic)
        .map(|(e, (_, t, v))| (e, t.translation, *v))
        .collect();

    for (entity, pos, mut vel) in dynamics {
        let mut boosted = false;
        for &(zpos, zone) in &zones {
            let half = Vec3::from_array(zone.half_extents);
            if (pos.x - zpos.x).abs() <= half.x
                && (pos.y - zpos.y).abs() <= half.y
                && (pos.z - zpos.z).abs() <= half.z
            {
                vel.linear.y += zone.upward_accel * dt;
                // Gentle air damping so floating blocks drift dreamily instead of rocketing.
                vel.linear *= 1.0 - 0.15 * dt;
                boosted = true;
            }
        }
        if boosted && let Some(stored) = world.get_mut::<BodyVelocity>(entity) {
            *stored = vel;
        }
    }
}

/// Stows a pooled [`RicochetOrb`] underground as a static body with its light off.
pub fn stow_orb(world: &mut World, entity: Entity, slot: u32) {
    let _ = world.insert(entity, RigidBody::fixed());
    let _ = world.insert(entity, BodyVelocity::default());
    if let Some(tr) = world.get_mut::<Transform>(entity) {
        *tr = Transform::from_translation(Vec3::new(slot as f32 * 2.0, STOWED_Y, 0.0));
    }
    if let Some(orb) = world.get_mut::<RicochetOrb>(entity) {
        orb.active = false;
        orb.bounces = 0;
        orb.prev_vel = [0.0; 3];
    }
    set_child_point_lights(world, entity, 0.0);
}

pub(crate) fn trigger_child_burst(world: &mut World, parent: Entity, secs: f32, seed: u32) {
    let emitters: Vec<Entity> = world
        .query_filtered::<&Attachment, With<ParticleEmitter>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == parent)
        .map(|(entity, _)| entity)
        .collect();
    for entity in emitters {
        if let Some(em) = world.get_mut::<ParticleEmitter>(entity) {
            em.autoplay = true;
            em.start_delay = secs;
            em.seed = seed;
        }
    }
}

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
