//! The `physics_sync` system: the physics components of every entity become bodies of the
//! [`PhysicsWorld`] resource (ADR-0042); [`rebuild`] makes a new resource from them.
//!
//! The ECS has no change detection, so the sync remembers what it applied to each body (the
//! components, the layers, the pose it last saw) and compares: equal values cost nothing, and
//! only real changes reach rapier, where every structural change has a cost (a `refresh`). The
//! velocity of a dynamic body is compared with the body itself instead, so that only the
//! components decide it, as in a world rebuilt from them.
//!
//! The colliders of a body come from its `Collider` or from the shapes of its `CollisionFile`,
//! read through the [`CollisionFiles`] resource (ADR-0130).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::slice;
use std::sync::Arc;

use ferro_core::math::Vec3;
use ferro_core::{Diagnostic, Transform};
use ferro_ecs::{Entity, World};

use super::components::BodyVelocity;
use super::ids::{body_entity, body_id};
use super::issues::{Found, Issues, Subject, log_fresh};
use crate::body::{BodyKind, Collider, RigidBody};
use crate::character::CharacterController;
use crate::collision_file::{CollisionFile, CollisionFiles, CollisionShapes};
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
}

/// The components behind a body.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Source {
    /// A rigid body with its colliders.
    Body {
        /// The body settings (`RigidBody::fixed()` when the entity has none).
        body: RigidBody,
        /// Where its colliders come from.
        colliders: Colliders,
    },
    /// A character.
    Character(CharacterController),
}

/// Where the colliders of a body come from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Colliders {
    /// A `Collider` component.
    One(Collider),
    /// A `CollisionFile` component, whose shapes the `Transform` scale scales (ADR-0130).
    File {
        /// The component.
        file: CollisionFile,
        /// The scale of the `Transform`.
        scale: Vec3,
        /// The shapes the colliders were built from, as `CollisionFiles` gave them: shapes
        /// given again for the same path (`CollisionFiles::insert`) rebuild the colliders.
        shapes: Arc<CollisionShapes>,
    },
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
    /// Components and settings that could not be applied.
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
        colliders: WantedColliders<'a>,
    },
    Character(&'a CharacterController),
}

/// The colliders a body asks for.
enum WantedColliders<'a> {
    /// Its `Collider`.
    One(&'a Collider),
    /// The shapes of its `CollisionFile`, read through `CollisionFiles`, at the `Transform`
    /// scale.
    File {
        file: &'a CollisionFile,
        scale: Vec3,
        shapes: Arc<CollisionShapes>,
    },
}

impl WantedColliders<'_> {
    /// The colliders of the body, in order (one per shape of a collision file).
    fn build(&self) -> Cow<'_, [Collider]> {
        match self {
            Self::One(collider) => Cow::Borrowed(slice::from_ref(*collider)),
            Self::File {
                file,
                scale,
                shapes,
            } => Cow::Owned(file.colliders(shapes, *scale)),
        }
    }

    /// What the sync remembers of them once applied.
    fn applied(&self) -> Colliders {
        match self {
            Self::One(collider) => Colliders::One((*collider).clone()),
            Self::File {
                file,
                scale,
                shapes,
            } => Colliders::File {
                file: (*file).clone(),
                scale: *scale,
                shapes: Arc::clone(shapes),
            },
        }
    }

    /// Whether `applied` already gives these colliders: the same component, scale and shapes
    /// (the very shapes `CollisionFiles` keeps for the path, so comparing costs nothing).
    fn matches(&self, applied: &Colliders) -> bool {
        match (self, applied) {
            (Self::One(wanted), Colliders::One(applied)) => *wanted == applied,
            (
                Self::File {
                    file,
                    scale,
                    shapes,
                },
                Colliders::File {
                    file: applied_file,
                    scale: applied_scale,
                    shapes: applied_shapes,
                },
            ) => {
                *file == applied_file
                    && scale == applied_scale
                    && Arc::ptr_eq(shapes, applied_shapes)
            }
            _ => false,
        }
    }
}

/// The components of an entity that the sync reads, in the order of its query.
type BodyComponents<'a> = (
    &'a Transform,
    Option<&'a RigidBody>,
    Option<&'a Collider>,
    Option<&'a CollisionFile>,
    Option<&'a CharacterController>,
    Option<&'a CollisionLayers>,
    Option<&'a BodyVelocity>,
);

impl<'a> Wanted<'a> {
    /// The body the components of body `id` ask for: a character with a `CharacterController`
    /// (a `RigidBody`, `Collider` or `CollisionFile` next to it is ignored), a body with a
    /// `Collider` or a `CollisionFile` (static without a `RigidBody`), nothing otherwise. A body
    /// that cannot be built from them (both collider sources, a scale that cannot scale the
    /// shapes of a file, a file that cannot be read) is the issue to report instead.
    fn of(
        id: u64,
        components: BodyComponents<'a>,
        files: Option<&mut CollisionFiles>,
    ) -> Option<Result<Self, Found>> {
        let (transform, body, collider, file, controller, layers, velocity) = components;
        let (source, default_layers) = match (controller, collider, file) {
            (Some(controller), _, _) => (
                WantedSource::Character(controller),
                CollisionLayers::player(),
            ),
            (None, Some(_), Some(_)) => {
                let both = PhysicsError::TwoColliderSources { id };
                return Some(Err(Found::new(both, None)));
            }
            (None, Some(collider), None) => (
                WantedSource::Body {
                    body: body.copied().unwrap_or_else(RigidBody::fixed),
                    colliders: WantedColliders::One(collider),
                },
                CollisionLayers::world(),
            ),
            (None, None, Some(file)) => {
                let colliders = match file_colliders(id, transform, file, files) {
                    Ok(colliders) => colliders,
                    Err(issue) => return Some(Err(issue)),
                };
                (
                    WantedSource::Body {
                        body: body.copied().unwrap_or_else(RigidBody::fixed),
                        colliders,
                    },
                    CollisionLayers::world(),
                )
            }
            (None, None, None) => return None,
        };
        Some(Ok(Self {
            source,
            layers: layers.copied().unwrap_or(default_layers),
            pose: Pose::from(transform),
            velocity: velocity.copied(),
        }))
    }

    /// The issue for `error`, met while applying this body, with the reflection path of the
    /// field it names.
    fn found(&self, error: PhysicsError) -> Found {
        match &self.source {
            WantedSource::Body {
                colliders: WantedColliders::One(collider),
                ..
            } => Found::new(error, Some(&collider.shape)),
            WantedSource::Body {
                colliders: WantedColliders::File { .. },
                ..
            } => Found::from_file(error),
            WantedSource::Character(_) => Found::new(error, None),
        }
    }
}

/// The colliders of the `CollisionFile` `file` of body `id`: its shapes (read through `files`)
/// at the scale of `transform`, which must be finite and positive on every axis.
fn file_colliders<'a>(
    id: u64,
    transform: &Transform,
    file: &'a CollisionFile,
    files: Option<&mut CollisionFiles>,
) -> Result<WantedColliders<'a>, Found> {
    let scale = transform.scale;
    if !(scale.is_finite() && scale.min_element() > 0.0) {
        let problem = InvalidValue::new(
            "scale",
            "three finite values > 0 (the scale of the collision file's shapes)",
            format!("{:?}", scale.to_array()),
        );
        let error = PhysicsError::Invalid { id, problem };
        return Err(Found::at(error, "Transform.scale"));
    }
    let loaded = match files {
        Some(files) => files.get(&file.collision),
        None => Err(Arc::from(vec![
            Diagnostic::error(format!(
                "no `CollisionFiles` resource to read `{}` from: `ferro_physics::ecs::register` \
                 inserts one, and the app gives it the content folder",
                file.collision
            ))
            .in_file(file.collision.path()),
        ])),
    };
    match loaded {
        Ok(shapes) => Ok(WantedColliders::File {
            file,
            scale,
            shapes,
        }),
        Err(problems) => Err(Found::from_file(PhysicsError::CollisionFile {
            id,
            path: file.collision.to_string(),
            problems: problems.to_vec(),
        })),
    }
}

/// The velocity a body of `body` kind must have: its `BodyVelocity` (zero without one) if it is
/// dynamic, nothing otherwise.
fn dynamic_velocity(body: &RigidBody, velocity: Option<BodyVelocity>) -> Option<BodyVelocity> {
    (body.kind == BodyKind::Dynamic).then(|| velocity.unwrap_or_default())
}

/// Whether `entity` still asks for a body: alive, with a `Transform` and a `Collider`, a
/// `CollisionFile` or a `CharacterController`.
fn wants_body(world: &World, entity: Entity) -> bool {
    world.is_alive(entity)
        && world.contains::<Transform>(entity)
        && (world.contains::<Collider>(entity)
            || world.contains::<CollisionFile>(entity)
            || world.contains::<CharacterController>(entity))
}

/// The `physics_sync` system (phase `Physics`, first): applies the gravity of
/// [`PhysicsConfig`] (one that is not finite is an issue and is ignored), removes the bodies of
/// entities that are gone or no longer ask for one, then, in entity order, creates the new
/// bodies and applies changed components: `Collider` or `CollisionFile` (whose file is read
/// through [`CollisionFiles`] the first time, and whose shapes follow the `Transform` scale),
/// `RigidBody`, `CollisionLayers`, `CharacterController`, a `Transform` moved by gameplay
/// (teleport; target of a kinematic body; translation of a character) and the velocity of a
/// dynamic body when it differs from its `BodyVelocity` (zero without one). Creates the
/// [`PhysicsWorld`] resource if missing. What cannot be applied becomes
/// [`PhysicsWorld::issues`].
pub fn sync_bodies(world: &mut World) {
    let found = apply_components(world);
    let fresh = world
        .resource_mut::<PhysicsWorld>()
        .sync
        .issues
        .replace(SYNC, found);
    log_fresh(world, SYNC, fresh);
}

/// The work of [`sync_bodies`]: brings the [`PhysicsWorld`] resource (created if missing) in
/// line with the components and returns what could not be applied, by subject, without
/// recording it.
fn apply_components(world: &mut World) -> BTreeMap<Subject, Found> {
    if !world.contains_resource::<PhysicsWorld>() {
        world.insert_resource(PhysicsWorld::default());
    }
    let gravity = world
        .get_resource::<PhysicsConfig>()
        .map(|config| config.gravity);
    let mut physics = world.resource_mut::<PhysicsWorld>();
    let mut found = BTreeMap::new();
    if let Some(gravity) = gravity
        && gravity != physics.gravity()
        && let Err(error) = physics.set_gravity(gravity)
    {
        found.insert(None, Found::new(error, None));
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
    let mut files = world.get_resource_mut::<CollisionFiles>();
    let mut entities = world.query::<BodyComponents<'_>>();
    for (entity, components) in &mut entities {
        let id = body_id(entity);
        let wanted = match Wanted::of(id, components, files.as_deref_mut()) {
            None => continue,
            Some(Err(issue)) => {
                found.insert(Some(id), issue);
                continue;
            }
            Some(Ok(wanted)) => wanted,
        };
        if let Err(error) = physics.apply(id, &wanted) {
            found.insert(Some(id), wanted.found(error));
        }
    }
    found
}

/// Replaces the [`PhysicsWorld`] resource with one built from the components alone: the
/// gravity of [`PhysicsConfig`] and every body at the pose of its `Transform`, created in
/// entity order as [`sync_bodies`] does and made visible to queries
/// ([`PhysicsWorld::refresh`]).
///
/// A world restored from a snapshot calls it right after loading, before its next tick: the
/// rebuilt world then continues exactly like the original for static, kinematic and character
/// bodies, because the kinematic bodies move to the targets of that tick from where the
/// snapshot left them (ADR-0042). Without it, the first `physics_sync` builds the world
/// lazily, after that tick's gameplay has already moved them.
///
/// The issues it finds are in [`PhysicsWorld::issues`] right away, and the next `physics_sync`
/// logs those still open (ADR-0130): an app that completes the world after building it, for
/// example with the content folder of its collision files (`CollisionFiles::new`), rebuilds
/// again, and only what is still wrong reaches the log.
pub fn rebuild(world: &mut World) {
    world.insert_resource(PhysicsWorld::default());
    let found = apply_components(world);
    let mut physics = world.resource_mut::<PhysicsWorld>();
    physics.sync.issues.record_unlogged(SYNC, found);
    physics.refresh();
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
            WantedSource::Body { body, colliders } => {
                if let Some(velocity) = dynamic_velocity(body, wanted.velocity) {
                    check_velocity(id, &velocity)?;
                }
                self.add_body(id, wanted.pose, body, &colliders.build(), wanted.layers)?;
                let source = Source::Body {
                    body: *body,
                    colliders: colliders.applied(),
                };
                (source, wanted.pose)
            }
        };
        let result = self.apply_velocity(id, &source, wanted);
        let synced = Synced {
            source,
            layers: wanted.layers,
            pose,
        };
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
                    colliders: applied_colliders,
                },
                WantedSource::Body { body, colliders },
            ) => {
                if !colliders.matches(applied_colliders) {
                    self.set_colliders(id, &colliders.build(), wanted.layers)?;
                    *applied_colliders = colliders.applied();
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
        self.apply_velocity(id, &synced.source, wanted)
    }

    /// Gives a dynamic body the velocity of its `BodyVelocity` (zero without one) where the
    /// body's own differs: after creation, after becoming dynamic, after gameplay changed the
    /// component (the write-back leaves both equal). Other bodies ignore the component.
    fn apply_velocity(
        &mut self,
        id: u64,
        source: &Source,
        wanted: &Wanted<'_>,
    ) -> Result<(), PhysicsError> {
        let Source::Body { body, .. } = source else {
            return Ok(());
        };
        let Some(velocity) = dynamic_velocity(body, wanted.velocity) else {
            return Ok(());
        };
        // Both checked first: a half-applied velocity would be applied again every tick.
        check_velocity(id, &velocity)?;
        if self.linear_velocity(id) != Some(velocity.linear) {
            self.set_linear_velocity(id, velocity.linear)?;
        }
        if self.angular_velocity(id) != Some(velocity.angular) {
            self.set_angular_velocity(id, velocity.angular)?;
        }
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

/// The velocity of a dynamic body must be finite.
fn check_velocity(id: u64, velocity: &BodyVelocity) -> Result<(), PhysicsError> {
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
