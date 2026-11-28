//! Gameplay queries through the [`PhysicsWorld`] resource, with entities in the results
//! (ADR-0042). They see the world of the last step and never change it (ADR-0040).
//!
//! Every function takes `&World`, so a system can call it next to its own queries (the hitscans
//! read `Hitboxes` and `Transform`: no `&mut` query of those may be alive meanwhile, ADR-0010);
//! without the resource no collider is hit. Exclude the shooter or the querying character with
//! [`QueryFilter::excluding_entity`].
//!
//! Only entities that are alive come back: a despawn command applies in `Commands`, after the
//! physics, and the body goes at the next `physics_sync`, so for one tick the resource still has
//! the body of an entity that is gone (a destroyed wall); these queries skip it.

use std::cell::Ref;

use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_ecs::{Entity, World};

use super::ids::{body_entity, body_id};
use crate::hitbox::{self, Hitboxes, HitscanTarget};
use crate::layers::{Layer, QueryFilter};
use crate::pose::Pose;
use crate::query::{Ray, RayHit, ShapeHit, ShotHit};
use crate::shapes::PrimitiveShape;
use crate::world::PhysicsWorld;

/// Whether body `id` belongs to an entity of `world` that is alive.
fn alive(world: &World) -> impl Fn(u64) -> bool + '_ {
    move |id| world.is_alive(body_entity(id))
}

/// The closest collider of a live entity hit by `ray` within `max_distance`, and its entity
/// ([`PhysicsWorld::raycast`]).
pub fn raycast(
    world: &World,
    ray: Ray,
    max_distance: f32,
    filter: &QueryFilter,
) -> Option<(Entity, RayHit)> {
    let physics = world.get_resource::<PhysicsWorld>()?;
    let hit = physics.raycast_among(ray, max_distance, filter, &alive(world))?;
    Some((body_entity(hit.id), hit))
}

/// Every collider of a live entity hit by `ray` within `max_distance`, sorted by distance, then
/// entity ([`PhysicsWorld::raycast_all`]).
pub fn raycast_all(
    world: &World,
    ray: Ray,
    max_distance: f32,
    filter: &QueryFilter,
) -> Vec<(Entity, RayHit)> {
    let Some(physics) = world.get_resource::<PhysicsWorld>() else {
        return Vec::new();
    };
    physics
        .raycast_all_among(ray, max_distance, filter, &alive(world))
        .into_iter()
        .map(|hit| (body_entity(hit.id), hit))
        .collect()
}

/// The first collider of a live entity touched by `shape` swept from `pose` along `direction`,
/// and its entity ([`PhysicsWorld::shapecast`]).
pub fn shapecast(
    world: &World,
    shape: &PrimitiveShape,
    pose: Pose,
    direction: Vec3,
    max_distance: f32,
    filter: &QueryFilter,
) -> Option<(Entity, ShapeHit)> {
    let physics = world.get_resource::<PhysicsWorld>()?;
    let hit =
        physics.shapecast_among(shape, pose, direction, max_distance, filter, &alive(world))?;
    Some((body_entity(hit.id), hit))
}

/// The live entities with a collider overlapping `shape` at `pose`, in entity order
/// ([`PhysicsWorld::overlap`]).
pub fn overlap(
    world: &World,
    shape: &PrimitiveShape,
    pose: Pose,
    filter: &QueryFilter,
) -> Vec<Entity> {
    let Some(physics) = world.get_resource::<PhysicsWorld>() else {
        return Vec::new();
    };
    physics
        .overlap_among(shape, pose, filter, &alive(world))
        .into_iter()
        .map(body_entity)
        .collect()
}

/// A hitscan shot ([`PhysicsWorld::hitscan`]) against the world colliders of live entities and
/// the [`Hitboxes`] of the entities in `poses`, each tested at the pose given with it: the
/// shooting system passes the poses the player saw at the click, interpolated between two ticks
/// (ADR-0009). Entities without hitboxes (or no longer alive) are skipped. Returns the entity hit
/// (a wall's or a target's) with the hit.
pub fn hitscan(
    world: &World,
    ray: Ray,
    max_distance: f32,
    filter: &QueryFilter,
    poses: &[(Entity, Pose)],
) -> Option<(Entity, ShotHit)> {
    let found: Vec<(Entity, Pose, Ref<'_, Hitboxes>)> = poses
        .iter()
        .filter_map(|&(entity, pose)| Some((entity, pose, world.get::<Hitboxes>(entity)?)))
        .collect();
    let targets: Vec<HitscanTarget<'_>> = found
        .iter()
        .map(|(entity, pose, hitboxes)| HitscanTarget {
            id: body_id(*entity),
            pose: *pose,
            hitboxes,
        })
        .collect();
    shoot(world, ray, max_distance, filter, &targets)
}

/// [`hitscan`] with every entity that has [`Hitboxes`] at the pose of its current `Transform`
/// (the end of the last tick).
pub fn hitscan_at_transforms(
    world: &World,
    ray: Ray,
    max_distance: f32,
    filter: &QueryFilter,
) -> Option<(Entity, ShotHit)> {
    let mut entities = world.query::<(&Transform, &Hitboxes)>();
    let targets: Vec<HitscanTarget<'_>> = entities
        .iter()
        .map(|(entity, (transform, hitboxes))| HitscanTarget {
            id: body_id(entity),
            pose: Pose::from(transform),
            hitboxes,
        })
        .collect();
    shoot(world, ray, max_distance, filter, &targets)
}

/// The shot of [`hitscan`] with its targets ready.
fn shoot(
    world: &World,
    ray: Ray,
    max_distance: f32,
    filter: &QueryFilter,
    targets: &[HitscanTarget<'_>],
) -> Option<(Entity, ShotHit)> {
    let shot = match world.get_resource::<PhysicsWorld>() {
        Some(physics) => physics.hitscan_among(ray, max_distance, filter, targets, &alive(world)),
        // No world colliders: only the hitboxes can be hit.
        None if filter.layers.contains(Layer::Hitbox) => {
            hitbox::hitscan(ray, max_distance, targets, filter.exclude).map(ShotHit::Hitbox)
        }
        None => None,
    }?;
    let id = match &shot {
        ShotHit::World(hit) => hit.id,
        ShotHit::Hitbox(hit) => hit.id,
    };
    Some((body_entity(id), shot))
}
