//! The `physics_step` and `physics_write_back` systems: one fixed step, then the results back
//! into the components (ADR-0040, ADR-0042).

use ferro_core::{SimTime, Transform};
use ferro_ecs::World;

use super::components::BodyVelocity;
use super::ids::body_entity;
use super::sync::Moving;
use crate::pose::Pose;
use crate::world::PhysicsWorld;

/// The `physics_step` system (phase `Physics`, after `physics_characters`): advances the
/// [`PhysicsWorld`] resource by the `dt` of `SimTime`. Does nothing without the resource.
pub fn step_physics(world: &mut World) {
    let dt = world.resource::<SimTime>().dt();
    if let Some(mut physics) = world.get_resource_mut::<PhysicsWorld>() {
        physics
            .step(dt)
            .expect("SimTime::dt is finite and positive: a tick rate is at least 1 Hz");
    }
}

/// The `physics_write_back` system (phase `Physics`, last): in entity order, copies the pose of
/// every dynamic and kinematic body into its `Transform` (translation and rotation; the scale
/// stays) and only the translation of characters, whose facing is gameplay state (ADR-0040).
/// Dynamic bodies also get their velocity in [`BodyVelocity`] (added when missing); on other
/// bodies the component is left as it is, the velocity they take if they become dynamic.
/// Static bodies never move on their own and are left alone.
pub fn write_back_poses(world: &mut World) {
    let mut added = Vec::new();
    {
        let Some(mut physics) = world.get_resource_mut::<PhysicsWorld>() else {
            return;
        };
        let moving: Vec<(u64, Moving)> = physics
            .sync
            .bodies
            .iter()
            .filter_map(|(&id, synced)| Some((id, synced.source.moving_kind()?)))
            .collect();
        let mut transforms = world.query::<&mut Transform>();
        let mut velocities = world.query::<&mut BodyVelocity>();
        for (id, kind) in moving {
            let entity = body_entity(id);
            let Some(transform) = transforms.get(entity) else {
                continue;
            };
            if !physics.write_back(id, transform) {
                continue;
            }
            let pose = match kind {
                Moving::Character => Pose::from_translation(transform.translation),
                Moving::Kinematic | Moving::Dynamic => Pose::from(&*transform),
            };
            if let Some(synced) = physics.sync.bodies.get_mut(&id) {
                synced.pose = pose;
            }
            // The body's own velocity, which the sync compares with the component next tick.
            let velocity = (kind == Moving::Dynamic).then(|| BodyVelocity {
                linear: physics.linear_velocity(id).unwrap_or_default(),
                angular: physics.angular_velocity(id).unwrap_or_default(),
            });
            if let Some(velocity) = velocity {
                match velocities.get(entity) {
                    Some(component) => *component = velocity,
                    None => added.push((entity, velocity)),
                }
            }
        }
    }
    for (entity, velocity) in added {
        world
            .insert(entity, velocity)
            .expect("the body was just written back, so its entity is alive");
    }
}
