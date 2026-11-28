//! The `physics_sync` system: the physics components of every entity become bodies of the
//! [`PhysicsWorld`] resource (ADR-0042).
//!
//! The ECS has no change detection, so the sync remembers what it applied to each body (the
//! components, the layers, the pose it last saw) and compares: equal values cost nothing, and
//! only real changes reach rapier, where every structural change has a cost (a `refresh`).

use std::collections::BTreeMap;
use std::slice;

use ferro_core::Transform;
use ferro_ecs::{Entity, World};

use super::components::BodyVelocity;
use super::ids::{body_entity, body_id};
use super::issues::{Issues, log_fresh};
use crate::body::{BodyKind, Collider, RigidBody};
use crate::character::CharacterController;
use crate::error::{InvalidValue, PhysicsError};
use crate::layers::CollisionLayers;
use crate::pose::Pose;
use crate::world::{PhysicsConfig, PhysicsWorld};

/// Name of the system, as listed in `SYSTEMS` and in issues.
pub(crate) const SYNC: &str = "physics_sync";

/// What the sync applied to one body.
#[derive(Debug, Clone)]
pub(crate) struct Synced {
    /// The components the body was built from.
    pub(crate) source: Source,
    /// Its collision layers.
    pub(crate) layers: CollisionLayers,
    /// The pose of the body when the sync or the write-back last saw it, i.e. the `Transform`
    /// the entity should have unless gameplay moved it (characters: only the translation).
    pub(crate) pose: Pose,
    /// The velocity last applied or written back (dynamic bodies only).
    pub(crate) velocity: Option<BodyVelocity>,
}

/// The components behind a body.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Source {
    /// A rigid body with its collider.
    Body {
        /// The body settings (`RigidBody::fixed()` when the entity has none).
        body: RigidBody,
        /// The collider.
        collider: Collider,
    },
    /// A character.
    Character(CharacterController),
}

impl Source {
    /// How the write-back treats the body: `None` for static bodies, which never move alone.
    pub(crate) fn moving_kind(&self) -> Option<Moving> {
        match self {
            Self::Character(_) => Some(Moving::Character),
            Self::Body { body, .. } => match body.kind {
                BodyKind::Static => None,
                BodyKind::Kinematic => Some(Moving::Kinematic),
                BodyKind::Dynamic => Some(Moving::Dynamic),
            },
        }
    }
}

/// A body the write-back copies into its entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moving {
    /// Translation only: the facing is gameplay state (ADR-0040).
    Character,
    /// Translation and rotation, reached through kinematic targets.
    Kinematic,
    /// Translation, rotation and velocity, moved by the solver.
    Dynamic,
}

/// The ECS sync's memory, kept inside the [`PhysicsWorld`] it describes, so that a new (or
/// missing) world starts with no memory and gets every body rebuilt.
#[derive(Debug, Default)]
pub(crate) struct SyncState {
    /// The bodies the sync manages, by id (entity order).
    pub(crate) bodies: BTreeMap<u64, Synced>,
    /// Components that could not be applied.
    pub(crate) issues: Issues,
}

impl SyncState {
    /// Number of bodies the sync manages.
    pub(crate) fn len(&self) -> usize {
        self.bodies.len()
    }
}

/// What the components of an entity ask for this tick.
struct Wanted<'a> {
    source: WantedSource<'a>,
    layers: CollisionLayers,
    /// The `Transform` without its scale (physics has none).
    pose: Pose,
    velocity: Option<BodyVelocity>,
}

enum WantedSource<'a> {
    Body {
        body: RigidBody,
        collider: &'a Collider,
    },
    Character(&'a CharacterController),
}

impl<'a> Wanted<'a> {
    /// The body the components ask for: a character with a `CharacterController` (a
    /// `RigidBody` or `Collider` next to it is ignored), a body with a `Collider` (static
    /// without a `RigidBody`), nothing otherwise.
    fn of(
        transform: &Transform,
        body: Option<&RigidBody>,
        collider: Option<&'a Collider>,
        controller: Option<&'a CharacterController>,
        layers: Option<&CollisionLayers>,
        velocity: Option<&BodyVelocity>,
    ) -> Option<Self> {
        let (source, default_layers) = match (controller, collider) {
            (Some(controller), _) => (
                WantedSource::Character(controller),
                CollisionLayers::player(),
            ),
            (None, Some(collider)) => (
                WantedSource::Body {
                    body: body.copied().unwrap_or_else(RigidBody::fixed),
                    collider,
                },
                CollisionLayers::world(),
            ),
            (None, None) => return None,
        };
        Some(Self {
            source,
            layers: layers.copied().unwrap_or(default_layers),
            pose: Pose::from(transform),
            velocity: velocity.copied(),
        })
    }
}

/// Whether `entity` still asks for a body: alive, with a `Transform` and a `Collider` or a
/// `CharacterController`.
fn wants_body(world: &World, entity: Entity) -> bool {
    world.is_alive(entity)
        && world.contains::<Transform>(entity)
        && (world.contains::<Collider>(entity) || world.contains::<CharacterController>(entity))
}

/// The `physics_sync` system (phase `Physics`, first): applies the gravity of
/// [`PhysicsConfig`], removes the bodies of entities that are gone or no longer ask for one,
/// then, in entity order, creates the new bodies and applies changed components: `Collider`,
/// `RigidBody`, `CollisionLayers`, `CharacterController`, a `Transform` moved by gameplay
/// (teleport; target of a kinematic body; translation of a character) and a `BodyVelocity`
/// changed by gameplay. Creates the [`PhysicsWorld`] resource if missing. Components that cannot
/// be applied become [`PhysicsWorld::issues`].
pub fn sync_bodies(world: &mut World) {
    if !world.contains_resource::<PhysicsWorld>() {
        let config = world
            .get_resource::<PhysicsConfig>()
            .map(|config| *config)
            .unwrap_or_default();
        world.insert_resource(PhysicsWorld::new(&config));
    }
    let gravity = world
        .get_resource::<PhysicsConfig>()
        .map(|config| config.gravity);
    let fresh = {
        let mut physics = world.resource_mut::<PhysicsWorld>();
        if let Some(gravity) = gravity
            && gravity.is_finite()
            && gravity != physics.gravity()
        {
            physics.set_gravity(gravity);
        }
        let gone: Vec<u64> = physics
            .sync
            .bodies
            .keys()
            .copied()
            .filter(|&id| !wants_body(world, body_entity(id)))
            .collect();
        for id in gone {
            physics.sync.bodies.remove(&id);
            physics.discard(id);
        }
        let mut found = BTreeMap::new();
        let mut entities = world.query::<(
            &Transform,
            Option<&RigidBody>,
            Option<&Collider>,
            Option<&CharacterController>,
            Option<&CollisionLayers>,
            Option<&BodyVelocity>,
        )>();
        for (entity, (transform, body, collider, controller, layers, velocity)) in &mut entities {
            let Some(wanted) = Wanted::of(transform, body, collider, controller, layers, velocity)
            else {
                continue;
            };
            let id = body_id(entity);
            if let Err(error) = physics.apply(id, &wanted) {
                found.insert(id, error);
            }
        }
        physics.sync.issues.replace(SYNC, found)
    };
    log_fresh(world, SYNC, fresh);
}

impl PhysicsWorld {
    /// Brings body `id` in line with `wanted`: creates it, updates it, or rebuilds it when it
    /// changes between body and character.
    fn apply(&mut self, id: u64, wanted: &Wanted<'_>) -> Result<(), PhysicsError> {
        match self.sync.bodies.remove(&id) {
            Some(mut synced) if self.contains(id) && same_kind(&synced.source, &wanted.source) => {
                let result = self.update(id, &mut synced, wanted);
                self.sync.bodies.insert(id, synced);
                result
            }
            Some(_) => {
                self.discard(id);
                self.create(id, wanted)
            }
            None => self.create(id, wanted),
        }
    }

    /// Adds body `id` as `wanted` and starts tracking it (only once it exists).
    fn create(&mut self, id: u64, wanted: &Wanted<'_>) -> Result<(), PhysicsError> {
        let (source, pose) = match &wanted.source {
            WantedSource::Character(controller) => {
                let feet = Pose::from_translation(wanted.pose.translation);
                self.add_character(id, feet.translation, controller, wanted.layers)?;
                (Source::Character(**controller), feet)
            }
            WantedSource::Body { body, collider } => {
                check_velocity(id, wanted.velocity.as_ref(), body)?;
                self.add_body(
                    id,
                    wanted.pose,
                    body,
                    slice::from_ref(*collider),
                    wanted.layers,
                )?;
                let source = Source::Body {
                    body: *body,
                    collider: (*collider).clone(),
                };
                (source, wanted.pose)
            }
        };
        let mut synced = Synced {
            source,
            layers: wanted.layers,
            pose,
            velocity: None,
        };
        let result = self.apply_velocity(id, &mut synced, wanted);
        self.sync.bodies.insert(id, synced);
        result
    }

    /// Applies what changed since `synced`, recording each change once it succeeded, so that a
    /// failure retries only what is still missing.
    fn update(
        &mut self,
        id: u64,
        synced: &mut Synced,
        wanted: &Wanted<'_>,
    ) -> Result<(), PhysicsError> {
        match (&mut synced.source, &wanted.source) {
            (Source::Character(applied), WantedSource::Character(controller)) => {
                if applied != *controller {
                    self.set_character_controller(id, controller)?;
                    *applied = **controller;
                }
                if synced.layers != wanted.layers {
                    self.set_layers(id, wanted.layers)?;
                    synced.layers = wanted.layers;
                }
                if synced.pose.translation != wanted.pose.translation {
                    let feet = Pose::from_translation(wanted.pose.translation);
                    self.set_pose(id, feet)?;
                    synced.pose = feet;
                }
            }
            (
                Source::Body {
                    body: applied_body,
                    collider: applied_collider,
                },
                WantedSource::Body { body, collider },
            ) => {
                if applied_collider != *collider {
                    self.set_colliders(id, slice::from_ref(*collider), wanted.layers)?;
                    *applied_collider = (*collider).clone();
                    synced.layers = wanted.layers;
                } else if synced.layers != wanted.layers {
                    self.set_layers(id, wanted.layers)?;
                    synced.layers = wanted.layers;
                }
                if applied_body != body {
                    self.update_body(id, body)?;
                    *applied_body = *body;
                }
                if synced.pose != wanted.pose {
                    // A kinematic body follows its transform; the others jump to it.
                    if body.kind == BodyKind::Kinematic {
                        self.set_kinematic_target(id, wanted.pose)?;
                    } else {
                        self.set_pose(id, wanted.pose)?;
                    }
                    synced.pose = wanted.pose;
                }
            }
            // `apply` only updates bodies whose kind did not change.
            _ => {}
        }
        self.apply_velocity(id, synced, wanted)
    }

    /// Gives a dynamic body the velocity of its `BodyVelocity` when gameplay changed it.
    fn apply_velocity(
        &mut self,
        id: u64,
        synced: &mut Synced,
        wanted: &Wanted<'_>,
    ) -> Result<(), PhysicsError> {
        let Source::Body { body, .. } = &synced.source else {
            return Ok(());
        };
        let Some(velocity) = wanted.velocity else {
            return Ok(());
        };
        if body.kind != BodyKind::Dynamic || synced.velocity == Some(velocity) {
            return Ok(());
        }
        // Both checked first: a half-applied velocity would be applied again every tick.
        check_velocity(id, Some(&velocity), body)?;
        self.set_linear_velocity(id, velocity.linear)?;
        self.set_angular_velocity(id, velocity.angular)?;
        synced.velocity = Some(velocity);
        Ok(())
    }

    /// Whether body `id` is a character managed by the ECS sync.
    pub(crate) fn is_synced_character(&self, id: u64) -> bool {
        self.contains(id)
            && self
                .sync
                .bodies
                .get(&id)
                .is_some_and(|synced| matches!(synced.source, Source::Character(_)))
    }
}

/// True if `applied` and `wanted` are both bodies or both characters.
fn same_kind(applied: &Source, wanted: &WantedSource<'_>) -> bool {
    matches!(
        (applied, wanted),
        (Source::Body { .. }, WantedSource::Body { .. })
            | (Source::Character(_), WantedSource::Character(_))
    )
}

/// The velocity of a dynamic body must be finite (other bodies ignore it).
fn check_velocity(
    id: u64,
    velocity: Option<&BodyVelocity>,
    body: &RigidBody,
) -> Result<(), PhysicsError> {
    let Some(velocity) = velocity else {
        return Ok(());
    };
    if body.kind != BodyKind::Dynamic {
        return Ok(());
    }
    for (field, value) in [
        ("velocity", velocity.linear),
        ("angular_velocity", velocity.angular),
    ] {
        if !value.is_finite() {
            return Err(PhysicsError::Invalid {
                id,
                problem: InvalidValue::new(
                    field,
                    "three finite values",
                    format!("{:?}", value.to_array()),
                ),
            });
        }
    }
    Ok(())
}
