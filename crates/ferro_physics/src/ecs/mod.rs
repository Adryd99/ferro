//! ECS integration (ADR-0042): the physics components and resources, the systems that keep the
//! [`PhysicsWorld`] resource in step with them, and gameplay queries that return entities.
//!
//! # Components and resources
//!
//! [`register`] registers the components ([`RigidBody`], [`Collider`], [`CollisionFile`],
//! [`CollisionLayers`], [`Hitboxes`], [`CharacterController`], [`MovementParams`],
//! [`MoveIntent`], [`MoveState`], [`BodyVelocity`] and `Transform`) and the [`PhysicsConfig`]
//! resource: they are simulated state, in snapshots and state hashes. [`PhysicsWorld`] and
//! [`CollisionFiles`] (derived) and [`PhysicsDebug`] (visual) are resources that are never
//! registered.
//!
//! - `Transform` + [`Collider`] make a body: static unless a [`RigidBody`] says otherwise, in
//!   the `World` layer unless [`CollisionLayers`] says otherwise.
//! - `Transform` + [`CollisionFile`] make a body the same way, with one collider per shape of the
//!   file (ADR-0130), read through the content folder of the [`CollisionFiles`] resource that the
//!   app inserts (`CollisionFiles::new(content_root)`).
//! - `Transform` + [`CharacterController`] make a character (layers default to
//!   [`CollisionLayers::player`]); it moves only with a [`MoveIntent`], which the input bridge or
//!   a bot writes every tick. Its facing is the rotation of its `Transform`, never touched here.
//! - The body of entity `e` has the id [`body_id`]`(e)`, so ascending ids are entity order.
//!
//! # Systems
//!
//! [`SYSTEMS`] lists the systems in execution order with the name of their `ferro_app` phase:
//! [`sync_bodies`], [`move_characters`], [`step_physics`], [`write_back_poses`] in `Physics`
//! and [`draw_debug`] in `Extract`. Gameplay systems query the world of the previous step
//! ([`raycast`], [`hitscan`], [`hitscan_at_transforms`], ...), which skip the bodies of
//! entities no longer alive. A world restored from a snapshot calls [`rebuild`] before its
//! next tick.
//!
//! One second of a player running forward, driven through the tick protocol of ADR-0013:
//!
//! ```
//! use ferro_core::math::Vec3;
//! use ferro_core::{SimTime, Transform};
//! use ferro_ecs::World;
//! use ferro_physics::ecs::{self, PHYSICS_PHASE};
//! use ferro_physics::{CharacterController, Collider, ColliderShape, MoveIntent, MoveState};
//!
//! let mut world = World::new();
//! ecs::register(&mut world)?;
//! world.insert_resource(SimTime::default());
//! let floor = Collider::new(ColliderShape::Box { half_extents: Vec3::new(10.0, 0.5, 10.0) });
//! world.spawn((Transform::from_translation(Vec3::new(0.0, -0.5, 0.0)), floor))?;
//! let player = world.spawn((
//!     Transform::default(),
//!     CharacterController::default(),
//!     MoveIntent { forward: 1.0, ..MoveIntent::default() },
//! ))?;
//! for _ in 0..128 {
//!     for system in ecs::SYSTEMS.iter().filter(|system| system.phase == PHYSICS_PHASE) {
//!         (system.run)(&mut world);
//!     }
//!     world.apply_commands();
//!     world.resource_mut::<SimTime>().advance();
//! }
//! let feet = world.get::<Transform>(player).map(|transform| transform.translation);
//! assert!(feet.is_some_and(|feet| feet.z < -4.0 && feet.y.abs() < 1e-3));
//! assert!(world.get::<MoveState>(player).is_some_and(|state| state.grounded));
//! # Ok::<(), ferro_ecs::EcsError>(())
//! ```

mod characters;
mod components;
mod debug;
mod ids;
mod issues;
mod queries;
mod step;
mod sync;

use ferro_core::Transform;
use ferro_ecs::{EcsError, World};

pub use self::characters::move_characters;
pub use self::components::{BodyVelocity, MoveIntent, PhysicsDebug};
pub use self::debug::draw_debug;
pub use self::ids::{body_entity, body_id};
pub use self::issues::PhysicsIssue;
pub use self::queries::{hitscan, hitscan_at_transforms, overlap, raycast, raycast_all, shapecast};
pub use self::step::{step_physics, write_back_poses};
pub(crate) use self::sync::SyncState;
pub use self::sync::{rebuild, sync_bodies};
use crate::body::{Collider, RigidBody};
use crate::character::CharacterController;
use crate::collision_file::{CollisionFile, CollisionFiles};
use crate::hitbox::Hitboxes;
use crate::layers::CollisionLayers;
use crate::movement::{MoveState, MovementParams};
use crate::world::{PhysicsConfig, PhysicsWorld};

/// Name of the `ferro_app` phase of the physics step and its copies (`Phase::Physics`).
pub const PHYSICS_PHASE: &str = "Physics";

/// Name of the `ferro_app` phase that runs only when the app renders (`Phase::Extract`).
pub const EXTRACT_PHASE: &str = "Extract";

/// One system of this crate, as the app schedules it.
#[derive(Debug, Clone, Copy)]
pub struct PhysicsSystem {
    /// Unique system name, as listed in metrics and logs.
    pub name: &'static str,
    /// Name of the `ferro_app` phase it runs in ([`PHYSICS_PHASE`] or [`EXTRACT_PHASE`]).
    pub phase: &'static str,
    /// The system.
    pub run: fn(&mut World),
}

/// The physics systems in execution order (ADR-0042); add them to the app in this order:
///
/// 1. `physics_sync` ([`sync_bodies`], `Physics`): components to bodies (spawns, despawns,
///    changed components, teleports) in entity order;
/// 2. `physics_characters` ([`move_characters`], `Physics`): intent, movement model and
///    character controller, writing [`MoveState`];
/// 3. `physics_step` ([`step_physics`], `Physics`): one fixed step of `SimTime::dt`;
/// 4. `physics_write_back` ([`write_back_poses`], `Physics`): poses into `Transform` (only the
///    translation of characters) and the velocity of dynamic bodies into [`BodyVelocity`];
/// 5. `physics_debug_draw` ([`draw_debug`], `Extract`): wireframes into `DebugLines` when
///    [`PhysicsDebug`] asks for them; only when the app renders.
pub const SYSTEMS: [PhysicsSystem; 5] = [
    PhysicsSystem {
        name: sync::SYNC,
        phase: PHYSICS_PHASE,
        run: sync_bodies,
    },
    PhysicsSystem {
        name: characters::CHARACTERS,
        phase: PHYSICS_PHASE,
        run: move_characters,
    },
    PhysicsSystem {
        name: "physics_step",
        phase: PHYSICS_PHASE,
        run: step_physics,
    },
    PhysicsSystem {
        name: "physics_write_back",
        phase: PHYSICS_PHASE,
        run: write_back_poses,
    },
    PhysicsSystem {
        name: "physics_debug_draw",
        phase: EXTRACT_PHASE,
        run: draw_debug,
    },
];

/// Registers the physics components and the [`PhysicsConfig`] resource (simulated state), and
/// inserts the resources the systems need when missing: [`PhysicsConfig`] (defaults),
/// [`PhysicsWorld`] (empty, with the configured gravity if it is finite), [`CollisionFiles`]
/// (without a content folder: the app inserts `CollisionFiles::new(content_root)`, before or
/// after; after a [`rebuild`], it rebuilds again so that the bodies exist before the next tick,
/// ADR-0130) and [`PhysicsDebug`] (off). Calling it again changes nothing; existing resources
/// are kept. The systems also read `SimTime`, which the app inserts.
pub fn register(world: &mut World) -> Result<(), EcsError> {
    world.register::<Transform>()?;
    world.register::<RigidBody>()?;
    world.register::<Collider>()?;
    world.register::<CollisionFile>()?;
    world.register::<CollisionLayers>()?;
    world.register::<Hitboxes>()?;
    world.register::<CharacterController>()?;
    world.register::<MovementParams>()?;
    world.register::<MoveIntent>()?;
    world.register::<MoveState>()?;
    world.register::<BodyVelocity>()?;
    world.register_resource::<PhysicsConfig>()?;
    if !world.contains_resource::<PhysicsConfig>() {
        world.insert_resource(PhysicsConfig::default());
    }
    if !world.contains_resource::<PhysicsWorld>() {
        let config = *world.resource::<PhysicsConfig>();
        world.insert_resource(PhysicsWorld::new(&config));
    }
    if !world.contains_resource::<CollisionFiles>() {
        world.insert_resource(CollisionFiles::default());
    }
    if !world.contains_resource::<PhysicsDebug>() {
        world.insert_resource(PhysicsDebug::default());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, Transform};
    use ferro_ecs::World;
    use serde_json::json;

    use super::{EXTRACT_PHASE, PHYSICS_PHASE, PhysicsDebug, SYSTEMS, register};
    use crate::body::{BodyKind, Collider, RigidBody};
    use crate::shapes::ColliderShape;
    use crate::world::{PhysicsConfig, PhysicsWorld};

    #[test]
    fn registration_covers_the_simulated_state() {
        let mut world = World::new();
        register(&mut world).expect("register");
        assert_eq!(
            world.registry().names(),
            [
                "BodyVelocity",
                "CharacterController",
                "Collider",
                "CollisionFile",
                "CollisionLayers",
                "Hitboxes",
                "MoveIntent",
                "MoveState",
                "MovementParams",
                "Name",
                "RigidBody",
                "Transform"
            ]
        );
        assert_eq!(world.registry().resource_names(), ["PhysicsConfig"]);
        for name in world.registry().names() {
            assert!(world.registry().schema(name).is_ok(), "{name} has a schema");
        }
        // The derived and visual resources are there but never in the snapshot.
        assert!(world.contains_resource::<PhysicsWorld>());
        assert_eq!(*world.resource::<PhysicsDebug>(), PhysicsDebug::default());
        let snapshot = world.snapshot().expect("snapshot");
        assert_eq!(
            snapshot.resources.keys().collect::<Vec<_>>(),
            ["PhysicsConfig"]
        );
    }

    #[test]
    fn registering_twice_keeps_the_resources() {
        let mut world = World::new();
        world.insert_resource(PhysicsConfig {
            gravity: Vec3::new(0.0, -1.0, 0.0),
        });
        register(&mut world).expect("register");
        register(&mut world).expect("again");
        assert_eq!(world.resource::<PhysicsConfig>().gravity.y, -1.0);
        assert_eq!(world.resource::<PhysicsWorld>().gravity().y, -1.0);
    }

    #[test]
    fn systems_are_listed_in_order_with_their_phase() {
        let names: Vec<_> = SYSTEMS.iter().map(|s| (s.name, s.phase)).collect();
        assert_eq!(
            names,
            [
                ("physics_sync", PHYSICS_PHASE),
                ("physics_characters", PHYSICS_PHASE),
                ("physics_step", PHYSICS_PHASE),
                ("physics_write_back", PHYSICS_PHASE),
                ("physics_debug_draw", EXTRACT_PHASE),
            ]
        );
        // The names follow the app's rule for system names.
        for system in SYSTEMS {
            let mut chars = system.name.chars();
            assert!(chars.next().is_some_and(|c| c.is_ascii_lowercase()));
            assert!(chars.all(|c| c.is_ascii_alphanumeric() || c == '_'));
        }
    }

    #[test]
    fn components_load_from_ron_and_by_name_from_json() {
        // The prefab form of ADR-0042, integers included.
        let collider: Collider =
            ferro_core::from_ron("(shape: Box(half_extents: (1, 1, 1)))", "prefab.ron")
                .expect("collider");
        assert_eq!(
            collider,
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::ONE
            })
        );
        let mut world = World::new();
        register(&mut world).expect("register");
        world.insert_resource(SimTime::default());
        let entity = world.spawn(Transform::default()).expect("spawn");
        world
            .insert_json(
                entity,
                "Collider",
                json!({"shape": {"Sphere": {"radius": 0.5}}}),
            )
            .expect("collider by name");
        world
            .insert_json(entity, "RigidBody", json!({"kind": "Dynamic"}))
            .expect("body by name");
        assert_eq!(
            world.get::<RigidBody>(entity).map(|b| b.kind),
            Some(BodyKind::Dynamic)
        );
        assert_eq!(
            world.get_json(entity, "Collider").expect("json"),
            json!({"shape": {"Sphere": {"radius": 0.5}}, "offset": {"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0]}, "friction": 0.5, "restitution": 0.0, "sensor": false})
        );
        // Typos are errors with the declared fields (ADR-0011).
        let typo = world
            .set_field(entity, "Collider.sensr", json!(true))
            .expect_err("unknown field");
        assert!(typo.to_string().contains("sensor"), "{typo}");
    }
}
