//! The physics world: bodies addressed by user id, fixed-step simulation, ordered read-back.

use std::collections::BTreeMap;
use std::fmt;

use ferro_core::math::Vec3;
use ferro_core::{Diagnostic, Transform};
use ferro_ecs::Resource;
use rapier3d::dynamics::{RigidBodyBuilder, RigidBodyHandle};
use rapier3d::geometry::{
    BroadPhaseBvh, BvhOptimizationStrategy, Collider as RapierCollider, ColliderHandle,
};
use rapier3d::pipeline::PhysicsWorld as RapierWorld;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::body::{BodyKind, Collider, RigidBody};
use crate::character::CharacterController;
use crate::ecs::SyncState;
use crate::error::{InvalidValue, PhysicsError, diagnostics};
use crate::layers::{CollisionLayers, LayerMask};
use crate::pose::Pose;

/// World settings, loadable from RON: `PhysicsConfig(gravity: (0.0, -9.81, 0.0))`. As a
/// registered ECS resource it is simulated state; the sync applies its gravity every tick
/// (ADR-0042).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PhysicsConfig {
    /// Acceleration of dynamic bodies in m/s² (default `(0, -9.81, 0)`; characters use
    /// [`crate::MovementParams::gravity`]).
    #[schemars(with = "[f32; 3]")]
    pub gravity: Vec3,
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
        }
    }
}

impl PhysicsConfig {
    /// Content checks beyond parsing; empty when valid.
    pub fn validate(&self) -> Vec<Diagnostic> {
        diagnostics(self.problem().into_iter().collect())
    }

    /// What is wrong with the settings, if anything.
    pub(crate) fn problem(&self) -> Option<InvalidValue> {
        (!self.gravity.is_finite()).then(|| {
            InvalidValue::new(
                "gravity",
                "three finite values",
                format!("{:?}", self.gravity.to_array()),
            )
        })
    }
}

/// The rapier handles and settings of one body.
#[derive(Debug, Clone)]
pub(crate) struct BodySlot {
    pub(crate) handle: RigidBodyHandle,
    pub(crate) colliders: Vec<ColliderHandle>,
    pub(crate) layers: CollisionLayers,
    pub(crate) kind: BodyKind,
    pub(crate) character: Option<CharacterController>,
}

impl BodySlot {
    /// The pose the rapier body takes for a requested `pose`: characters never rotate.
    fn body_pose(&self, pose: Pose) -> Pose {
        if self.character.is_some() {
            Pose::from_translation(pose.translation)
        } else {
            pose
        }
    }
}

/// Rigid-body simulation on rapier with every body addressed by an opaque `u64` user id
/// (ADR-0040). It only advances when [`PhysicsWorld::step`] is called; everything that lists
/// bodies does so in ascending id order. Structural changes (add, remove, teleport, new colliders
/// or layers) become visible to queries at the next `step` or [`PhysicsWorld::refresh`].
///
/// In an ECS world it is a resource that is **not registered**: derived state, rebuilt from the
/// components by [`crate::ecs::sync_bodies`] and never part of snapshots or state hashes
/// (ADR-0042). Its bodies then belong to that sync, with ids from [`crate::ecs::body_id`].
#[derive(Resource)]
pub struct PhysicsWorld {
    pub(crate) rapier: RapierWorld,
    pub(crate) bodies: BTreeMap<u64, BodySlot>,
    pending: bool,
    /// What the ECS sync applied to its bodies (empty when the world is used directly).
    pub(crate) sync: SyncState,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new(&PhysicsConfig::default())
    }
}

impl PhysicsWorld {
    /// An empty world with the gravity of `config`; a gravity that is not finite (which
    /// [`PhysicsConfig::validate`] reports) is ignored and the default one is used.
    pub fn new(config: &PhysicsConfig) -> Self {
        let mut rapier = RapierWorld::new();
        // rapier 0.36.1 can defer the incremental optimization of its BVH, moving the tree
        // out of the broad phase until the next step joins it back; a zero-length step (our
        // `refresh`) returns before that join, so every query and character cast after it
        // would see no collider at all. Without the (quality-only) optimization nothing is
        // ever deferred: at the scale of the trainer the tree stays small (ADR-0042).
        rapier.broad_phase =
            BroadPhaseBvh::with_optimization_strategy(BvhOptimizationStrategy::None);
        rapier.gravity = if config.gravity.is_finite() {
            config.gravity
        } else {
            PhysicsConfig::default().gravity
        };
        Self {
            rapier,
            bodies: BTreeMap::new(),
            pending: false,
            sync: SyncState::default(),
        }
    }

    /// Gravity applied to dynamic bodies, in m/s².
    pub fn gravity(&self) -> Vec3 {
        self.rapier.gravity
    }

    /// Changes the gravity of dynamic bodies; nothing changes if it is not finite.
    pub fn set_gravity(&mut self, gravity: Vec3) -> Result<(), PhysicsError> {
        let config = PhysicsConfig { gravity };
        if let Some(problem) = config.problem() {
            return Err(PhysicsError::InvalidConfig { problem });
        }
        self.rapier.gravity = gravity;
        Ok(())
    }

    /// Adds body `id` at `pose` with its colliders, all sharing `layers`. Nothing is added if
    /// any input is invalid.
    pub fn add_body(
        &mut self,
        id: u64,
        pose: Pose,
        body: &RigidBody,
        colliders: &[Collider],
        layers: CollisionLayers,
    ) -> Result<(), PhysicsError> {
        self.insert(id, pose, body, colliders, layers, None)
    }

    pub(crate) fn insert(
        &mut self,
        id: u64,
        pose: Pose,
        body: &RigidBody,
        colliders: &[Collider],
        layers: CollisionLayers,
        character: Option<CharacterController>,
    ) -> Result<(), PhysicsError> {
        if self.bodies.contains_key(&id) {
            return Err(PhysicsError::DuplicateId { id });
        }
        let invalid = |problem| PhysicsError::Invalid { id, problem };
        pose.check("pose").map_err(invalid)?;
        body.check().map_err(invalid)?;
        let builders = build_colliders(id, colliders, layers)?;
        let rigid_body = RigidBodyBuilder::new(body.rapier_type())
            .pose(pose.to_rapier())
            .gravity_scale(body.gravity_scale)
            .ccd_enabled(body.ccd)
            .user_data(u128::from(id))
            .build();
        let handle = self.rapier.bodies.insert(rigid_body);
        let colliders = builders
            .into_iter()
            .map(|builder| self.rapier.insert_collider(builder, Some(handle)))
            .collect();
        self.bodies.insert(
            id,
            BodySlot {
                handle,
                colliders,
                layers,
                kind: body.kind,
                character,
            },
        );
        self.pending = true;
        Ok(())
    }

    /// Removes body `id` and its colliders.
    pub fn remove_body(&mut self, id: u64) -> Result<(), PhysicsError> {
        if self.discard(id) {
            Ok(())
        } else {
            Err(PhysicsError::UnknownId { id })
        }
    }

    /// Removes body `id` if it exists; true if it did.
    pub(crate) fn discard(&mut self, id: u64) -> bool {
        let Some(slot) = self.bodies.remove(&id) else {
            return false;
        };
        self.rapier.remove_body(slot.handle);
        self.pending = true;
        true
    }

    /// Changes the kind and options of body `id`, keeping its pose and colliders. Characters
    /// refuse it ([`PhysicsError::CharacterBody`]): they stay kinematic.
    pub fn update_body(&mut self, id: u64, body: &RigidBody) -> Result<(), PhysicsError> {
        body.check()
            .map_err(|problem| PhysicsError::Invalid { id, problem })?;
        let slot = self
            .bodies
            .get_mut(&id)
            .ok_or(PhysicsError::UnknownId { id })?;
        if slot.character.is_some() {
            return Err(PhysicsError::CharacterBody { id });
        }
        let rigid_body = self
            .rapier
            .bodies
            .get_mut(slot.handle)
            .ok_or(PhysicsError::UnknownId { id })?;
        rigid_body.set_body_type(body.rapier_type(), true);
        rigid_body.set_gravity_scale(body.gravity_scale, true);
        rigid_body.enable_ccd(body.ccd);
        slot.kind = body.kind;
        self.pending = true;
        Ok(())
    }

    /// Replaces all colliders of body `id`. Nothing changes if any collider is invalid.
    /// Characters refuse it ([`PhysicsError::CharacterBody`]): their capsule comes from
    /// [`PhysicsWorld::set_character_controller`].
    pub fn set_colliders(
        &mut self,
        id: u64,
        colliders: &[Collider],
        layers: CollisionLayers,
    ) -> Result<(), PhysicsError> {
        let slot = self.bodies.get(&id).ok_or(PhysicsError::UnknownId { id })?;
        if slot.character.is_some() {
            return Err(PhysicsError::CharacterBody { id });
        }
        self.replace_colliders(id, colliders, layers)
    }

    /// [`Self::set_colliders`] without the character check.
    pub(crate) fn replace_colliders(
        &mut self,
        id: u64,
        colliders: &[Collider],
        layers: CollisionLayers,
    ) -> Result<(), PhysicsError> {
        let builders = build_colliders(id, colliders, layers)?;
        let slot = self
            .bodies
            .get_mut(&id)
            .ok_or(PhysicsError::UnknownId { id })?;
        for handle in slot.colliders.drain(..) {
            self.rapier.remove_collider(handle);
        }
        slot.colliders = builders
            .into_iter()
            .map(|builder| self.rapier.insert_collider(builder, Some(slot.handle)))
            .collect();
        slot.layers = layers;
        self.pending = true;
        Ok(())
    }

    /// Changes the collision layers of every collider of body `id`.
    pub fn set_layers(&mut self, id: u64, layers: CollisionLayers) -> Result<(), PhysicsError> {
        let slot = self
            .bodies
            .get_mut(&id)
            .ok_or(PhysicsError::UnknownId { id })?;
        for handle in &slot.colliders {
            if let Some(collider) = self.rapier.colliders.get_mut(*handle) {
                collider.set_collision_groups(layers.groups());
            }
        }
        slot.layers = layers;
        self.pending = true;
        Ok(())
    }

    /// Teleports body `id` to `pose` (no sweep: it can end up overlapping other bodies). A
    /// kinematic body also drops its pending target. A character only takes the translation:
    /// its body never rotates (see [`PhysicsWorld::add_character`]).
    pub fn set_pose(&mut self, id: u64, pose: Pose) -> Result<(), PhysicsError> {
        pose.check("pose")
            .map_err(|problem| PhysicsError::Invalid { id, problem })?;
        let slot = self.bodies.get(&id).ok_or(PhysicsError::UnknownId { id })?;
        let pose = slot.body_pose(pose);
        let body = self
            .rapier
            .bodies
            .get_mut(slot.handle)
            .ok_or(PhysicsError::UnknownId { id })?;
        body.set_position(pose.to_rapier(), true);
        self.pending = true;
        Ok(())
    }

    /// Sets where kinematic body `id` will be after the next step; the solver derives its
    /// velocity, so it pushes dynamic bodies along the way. A character only takes the
    /// translation (and goes through walls: move it with [`PhysicsWorld::move_character`]).
    pub fn set_kinematic_target(&mut self, id: u64, pose: Pose) -> Result<(), PhysicsError> {
        pose.check("target")
            .map_err(|problem| PhysicsError::Invalid { id, problem })?;
        let slot = self.bodies.get(&id).ok_or(PhysicsError::UnknownId { id })?;
        if slot.kind != BodyKind::Kinematic {
            return Err(PhysicsError::NotKinematic { id });
        }
        let pose = slot.body_pose(pose);
        let body = self
            .rapier
            .bodies
            .get_mut(slot.handle)
            .ok_or(PhysicsError::UnknownId { id })?;
        body.set_next_kinematic_position(pose.to_rapier());
        Ok(())
    }

    /// Sets the linear velocity of body `id` in m/s (meaningful for dynamic bodies).
    pub fn set_linear_velocity(&mut self, id: u64, velocity: Vec3) -> Result<(), PhysicsError> {
        if !velocity.is_finite() {
            return Err(PhysicsError::Invalid {
                id,
                problem: InvalidValue::new(
                    "velocity",
                    "three finite values",
                    format!("{:?}", velocity.to_array()),
                ),
            });
        }
        let slot = self.bodies.get(&id).ok_or(PhysicsError::UnknownId { id })?;
        let body = self
            .rapier
            .bodies
            .get_mut(slot.handle)
            .ok_or(PhysicsError::UnknownId { id })?;
        body.set_linvel(velocity, true);
        Ok(())
    }

    /// Sets the angular velocity of body `id` in rad/s around each world axis (meaningful for
    /// dynamic bodies).
    pub fn set_angular_velocity(&mut self, id: u64, velocity: Vec3) -> Result<(), PhysicsError> {
        if !velocity.is_finite() {
            return Err(PhysicsError::Invalid {
                id,
                problem: InvalidValue::new(
                    "angular_velocity",
                    "three finite values",
                    format!("{:?}", velocity.to_array()),
                ),
            });
        }
        let slot = self.bodies.get(&id).ok_or(PhysicsError::UnknownId { id })?;
        let body = self
            .rapier
            .bodies
            .get_mut(slot.handle)
            .ok_or(PhysicsError::UnknownId { id })?;
        body.set_angvel(velocity, true);
        Ok(())
    }

    /// Advances the simulation by `dt` seconds (the fixed tick, e.g. 1/128 s).
    pub fn step(&mut self, dt: f32) -> Result<(), PhysicsError> {
        if !(dt.is_finite() && dt > 0.0) {
            return Err(PhysicsError::InvalidTimeStep { dt });
        }
        self.rapier.integration_parameters.dt = dt;
        self.rapier.step();
        self.pending = false;
        Ok(())
    }

    /// Makes pending structural changes visible to queries without advancing time (a rapier
    /// step with `dt = 0`). Does nothing when nothing is pending.
    pub fn refresh(&mut self) {
        if self.pending {
            self.rapier.integration_parameters.dt = 0.0;
            self.rapier.step();
            self.pending = false;
        }
    }

    /// True if some change is not yet visible to queries (see [`Self::refresh`]).
    pub fn has_pending_changes(&self) -> bool {
        self.pending
    }

    /// True if body `id` exists.
    pub fn contains(&self, id: u64) -> bool {
        self.bodies.contains_key(&id)
    }

    /// Number of bodies.
    pub fn len(&self) -> usize {
        self.bodies.len()
    }

    /// True if there is no body.
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// All body ids, ascending.
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.bodies.keys().copied()
    }

    /// The kind of body `id`.
    pub fn kind(&self, id: u64) -> Option<BodyKind> {
        self.bodies.get(&id).map(|slot| slot.kind)
    }

    /// The collision layers of body `id`.
    pub fn layers(&self, id: u64) -> Option<CollisionLayers> {
        self.bodies.get(&id).map(|slot| slot.layers)
    }

    /// The current pose of body `id` (a character's rotation is always the identity).
    pub fn pose(&self, id: u64) -> Option<Pose> {
        let slot = self.bodies.get(&id)?;
        self.rapier
            .bodies
            .get(slot.handle)
            .map(|body| Pose::from_rapier(body.position()))
    }

    /// The poses of all bodies in ascending id order, for state hashes and debugging. Characters
    /// report the identity rotation: their facing is gameplay state, so the ECS write-back goes
    /// through [`Self::write_back`].
    pub fn poses(&self) -> impl Iterator<Item = (u64, Pose)> + '_ {
        self.bodies.iter().filter_map(|(&id, slot)| {
            self.rapier
                .bodies
                .get(slot.handle)
                .map(|body| (id, Pose::from_rapier(body.position())))
        })
    }

    /// The ECS write-back of body `id` into its entity's `transform`, keeping the scale:
    /// translation and rotation of a body, only the translation of a character, whose facing
    /// the gameplay owns. False (and `transform` untouched) if there is no such body.
    pub fn write_back(&self, id: u64, transform: &mut Transform) -> bool {
        let Some((slot, pose)) = self.bodies.get(&id).and_then(|slot| {
            let body = self.rapier.bodies.get(slot.handle)?;
            Some((slot, Pose::from_rapier(body.position())))
        }) else {
            return false;
        };
        if slot.character.is_some() {
            transform.translation = pose.translation;
        } else {
            pose.apply_to(transform);
        }
        true
    }

    /// The linear velocity of body `id` in m/s.
    pub fn linear_velocity(&self, id: u64) -> Option<Vec3> {
        let slot = self.bodies.get(&id)?;
        self.rapier
            .bodies
            .get(slot.handle)
            .map(|body| body.linvel())
    }

    /// The angular velocity of body `id` in rad/s around each world axis.
    pub fn angular_velocity(&self, id: u64) -> Option<Vec3> {
        let slot = self.bodies.get(&id)?;
        self.rapier
            .bodies
            .get(slot.handle)
            .map(|body| body.angvel())
    }
}

impl fmt::Debug for PhysicsWorld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PhysicsWorld")
            .field("bodies", &self.bodies.len())
            .field("gravity", &self.rapier.gravity)
            .field("pending", &self.pending)
            .field("synced", &self.sync.len())
            .finish_non_exhaustive()
    }
}

fn build_colliders(
    id: u64,
    colliders: &[Collider],
    layers: CollisionLayers,
) -> Result<Vec<rapier3d::geometry::ColliderBuilder>, PhysicsError> {
    colliders
        .iter()
        .enumerate()
        .map(|(index, collider)| {
            let part = u32::try_from(index).map_err(|_| PhysicsError::Invalid {
                id,
                problem: InvalidValue::new(
                    "colliders",
                    "at most u32::MAX colliders",
                    colliders.len().to_string(),
                ),
            })?;
            collider
                .to_rapier(id, part, layers)
                .map_err(|problem| PhysicsError::Invalid {
                    id,
                    problem: problem.within(&format!("colliders[{index}]")),
                })
        })
        .collect()
}

/// The `user_data` of a collider: the body id in the low 64 bits, the collider index above.
pub(crate) fn collider_user_data(id: u64, index: u32) -> u128 {
    u128::from(id) | (u128::from(index) << 64)
}

/// The body id, collider index and layer membership of a rapier collider.
pub(crate) fn collider_info(collider: &RapierCollider) -> (u64, u32, LayerMask) {
    let data = collider.user_data;
    let id = (data & u128::from(u64::MAX)) as u64;
    let index = (data >> 64) as u32;
    let membership = LayerMask::from_bits(collider.collision_groups().memberships.bits());
    (id, index, membership)
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Quat, Vec3};

    use super::{PhysicsConfig, PhysicsWorld, collider_user_data};
    use crate::body::{BodyKind, Collider, RigidBody};
    use crate::error::PhysicsError;
    use crate::layers::{CollisionLayers, Layer, QueryFilter};
    use crate::pose::Pose;
    use crate::query::Ray;
    use crate::shapes::{ColliderShape, PrimitiveShape};

    fn ball() -> Collider {
        Collider::new(ColliderShape::Sphere { radius: 0.5 })
    }

    fn ground() -> Collider {
        Collider::new(ColliderShape::Box {
            half_extents: Vec3::new(10.0, 0.5, 10.0),
        })
    }

    #[test]
    fn the_world_can_be_an_ecs_resource() {
        fn send_sync<T: Send + Sync + 'static>() {}
        send_sync::<PhysicsWorld>();
        let world = PhysicsWorld::default();
        assert!(format!("{world:?}").starts_with("PhysicsWorld { bodies: 0"));
    }

    #[test]
    fn user_data_packs_id_and_index() {
        let data = collider_user_data(u64::MAX - 1, 3);
        assert_eq!((data & u128::from(u64::MAX)) as u64, u64::MAX - 1);
        assert_eq!((data >> 64) as u32, 3);
    }

    #[test]
    fn bodies_by_id_in_order() {
        let mut world = PhysicsWorld::default();
        for id in [30, 10, 20] {
            world
                .add_body(
                    id,
                    Pose::from_translation(Vec3::new(id as f32, 0.0, 0.0)),
                    &RigidBody::fixed(),
                    &[ball()],
                    CollisionLayers::world(),
                )
                .expect("add");
        }
        assert_eq!(world.ids().collect::<Vec<_>>(), [10, 20, 30]);
        let xs: Vec<_> = world.poses().map(|(id, p)| (id, p.translation.x)).collect();
        assert_eq!(xs, [(10, 10.0), (20, 20.0), (30, 30.0)]);
        assert_eq!(
            world.add_body(
                10,
                Pose::IDENTITY,
                &RigidBody::fixed(),
                &[],
                CollisionLayers::world()
            ),
            Err(PhysicsError::DuplicateId { id: 10 })
        );
        world.remove_body(20).expect("remove");
        assert_eq!(
            world.remove_body(20),
            Err(PhysicsError::UnknownId { id: 20 })
        );
        assert_eq!(world.len(), 2);
        assert!(world.contains(30) && !world.contains(20));
    }

    #[test]
    fn invalid_input_changes_nothing() {
        let mut world = PhysicsWorld::default();
        let bad = Collider::new(ColliderShape::Sphere { radius: -1.0 });
        let err = world
            .add_body(
                1,
                Pose::IDENTITY,
                &RigidBody::dynamic(),
                &[ball(), bad],
                CollisionLayers::world(),
            )
            .expect_err("invalid collider");
        match err {
            PhysicsError::Invalid { id: 1, problem } => {
                assert_eq!(problem.field, "colliders[1].shape.radius");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(world.is_empty());
        let tilted = Pose::new(Vec3::ZERO, Quat::from_xyzw(0.0, 0.0, 0.0, 0.5));
        assert!(matches!(
            world.add_body(
                2,
                tilted,
                &RigidBody::fixed(),
                &[],
                CollisionLayers::world()
            ),
            Err(PhysicsError::Invalid { id: 2, .. })
        ));
        assert_eq!(
            world.step(0.0),
            Err(PhysicsError::InvalidTimeStep { dt: 0.0 })
        );
    }

    #[test]
    fn dynamic_bodies_fall_and_rest_on_static_ones() {
        let mut world = PhysicsWorld::new(&PhysicsConfig::default());
        world
            .add_body(
                1,
                Pose::from_translation(Vec3::new(0.0, -0.5, 0.0)),
                &RigidBody::fixed(),
                &[ground()],
                CollisionLayers::world(),
            )
            .expect("ground");
        world
            .add_body(
                2,
                Pose::from_translation(Vec3::new(0.0, 3.0, 0.0)),
                &RigidBody::dynamic(),
                &[ball()],
                CollisionLayers::debris(),
            )
            .expect("ball");
        let dt = 1.0 / 128.0;
        for _ in 0..512 {
            world.step(dt).expect("step");
        }
        let y = world.pose(2).expect("ball pose").translation.y;
        assert!((y - 0.5).abs() < 0.02, "resting on the ground at {y}");
        assert_eq!(
            world.pose(1),
            Some(Pose::from_translation(Vec3::new(0.0, -0.5, 0.0)))
        );
    }

    #[test]
    fn layers_decide_who_collides() {
        let mut world = PhysicsWorld::default();
        world
            .add_body(
                1,
                Pose::from_translation(Vec3::new(0.0, -0.5, 0.0)),
                &RigidBody::fixed(),
                &[ground()],
                CollisionLayers::world(),
            )
            .expect("ground");
        // A trigger-layer body does not collide with World: it falls through.
        world
            .add_body(
                2,
                Pose::from_translation(Vec3::new(0.0, 1.0, 0.0)),
                &RigidBody::dynamic(),
                &[ball()],
                CollisionLayers::trigger(),
            )
            .expect("ghost");
        world
            .add_body(
                3,
                Pose::from_translation(Vec3::new(3.0, 1.0, 0.0)),
                &RigidBody::dynamic(),
                &[ball()],
                CollisionLayers::debris(),
            )
            .expect("debris");
        for _ in 0..256 {
            world.step(1.0 / 128.0).expect("step");
        }
        assert!(world.pose(2).expect("ghost").translation.y < -2.0);
        assert!(world.pose(3).expect("debris").translation.y > 0.4);
        // Switching the ghost to the debris layer makes it collide again (from above).
        world
            .set_pose(2, Pose::from_translation(Vec3::new(-3.0, 2.0, 0.0)))
            .expect("teleport");
        world.set_linear_velocity(2, Vec3::ZERO).expect("stop");
        world
            .set_layers(2, CollisionLayers::debris())
            .expect("layers");
        for _ in 0..256 {
            world.step(1.0 / 128.0).expect("step");
        }
        assert!(world.pose(2).expect("ghost").translation.y > 0.4);
    }

    #[test]
    fn existing_colliders_stay_visible_after_a_refresh() {
        // A ball falling for a while degrades rapier's tree, so the insertion below asks for
        // an optimization pass that rapier 0.36.1 defers and, in a zero-length step, never
        // joins: the query tree stayed empty until the next step (ADR-0042).
        let mut world = PhysicsWorld::default();
        world
            .add_body(
                1,
                Pose::from_translation(Vec3::new(0.0, -0.5, 0.0)),
                &RigidBody::fixed(),
                &[ground()],
                CollisionLayers::world(),
            )
            .expect("ground");
        world
            .add_body(
                2,
                Pose::from_translation(Vec3::new(3.0, 5.0, 0.0)),
                &RigidBody::dynamic(),
                &[ball()],
                CollisionLayers::debris(),
            )
            .expect("ball");
        let above = Vec3::new(-5.0, 2.0, 0.0);
        let down = Ray::new(above, Vec3::NEG_Y);
        let floor = QueryFilter::from(Layer::World);
        let probe = PrimitiveShape::Sphere { radius: 0.3 };
        for tick in 0..64_u64 {
            world.step(1.0 / 128.0).expect("step");
            let far = Pose::from_translation(Vec3::new(-9.0, 1.0, 9.0 - tick as f32 * 0.25));
            world
                .add_body(
                    100 + tick,
                    far,
                    &RigidBody::fixed(),
                    &[ball()],
                    CollisionLayers::trigger(),
                )
                .expect("far ball");
            world.refresh();
            let ray = world.raycast(down, 10.0, &floor);
            assert_eq!(ray.map(|hit| hit.id), Some(1), "tick {tick}: ray");
            let cast = world.shapecast(
                &probe,
                Pose::from_translation(above),
                Vec3::NEG_Y,
                10.0,
                &floor,
            );
            assert_eq!(cast.map(|hit| hit.id), Some(1), "tick {tick}: shape cast");
        }
    }

    #[test]
    fn gravity_must_be_finite() {
        let nan = PhysicsConfig {
            gravity: Vec3::new(0.0, f32::NAN, 0.0),
        };
        let mut world = PhysicsWorld::new(&nan);
        assert_eq!(world.gravity(), PhysicsConfig::default().gravity);
        let refused = world.set_gravity(nan.gravity).expect_err("not finite");
        assert!(
            matches!(&refused, PhysicsError::InvalidConfig { problem } if problem.field == "gravity"),
            "{refused:?}"
        );
        assert_eq!(world.gravity(), PhysicsConfig::default().gravity);
        world
            .set_gravity(Vec3::new(0.0, -1.0, 0.0))
            .expect("finite");
        assert_eq!(world.gravity().y, -1.0);
        assert_eq!(nan.validate().len(), 1);
    }

    #[test]
    fn kinematic_targets_and_kind_changes() {
        let mut world = PhysicsWorld::default();
        world
            .add_body(
                7,
                Pose::IDENTITY,
                &RigidBody::kinematic(),
                &[ball()],
                CollisionLayers::world(),
            )
            .expect("kinematic");
        let target = Pose::new(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(0.25));
        world.set_kinematic_target(7, target).expect("target");
        assert_eq!(world.pose(7), Some(Pose::IDENTITY), "moves only on step");
        world.step(1.0 / 128.0).expect("step");
        let pose = world.pose(7).expect("pose");
        assert!(pose.translation.abs_diff_eq(target.translation, 1e-6));
        assert!(pose.rotation.abs_diff_eq(target.rotation, 1e-6));
        world
            .update_body(7, &RigidBody::fixed())
            .expect("now static");
        assert_eq!(world.kind(7), Some(BodyKind::Static));
        assert_eq!(
            world.set_kinematic_target(7, target),
            Err(PhysicsError::NotKinematic { id: 7 })
        );
        world
            .set_colliders(7, &[ground()], CollisionLayers::world())
            .expect("new colliders");
        assert!(world.has_pending_changes());
        world.refresh();
        assert!(!world.has_pending_changes());
    }
}
