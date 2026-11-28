//! Physics on top of rapier: bodies, colliders, character controller, raycasts and collision layers.
//!
//! Layer 3 of the engine (ADR-0005): it depends on `ferro_core` and `ferro_ecs`. The decisions
//! behind the API are in ADR-0040 (bodies by user id, deterministic queries, hitboxes outside
//! rapier), ADR-0041 (movement model and its defaults) and ADR-0042 (ECS integration).
//!
//! - **Data** ([`RigidBody`], [`Collider`], [`CollisionFile`], [`CollisionLayers`],
//!   [`Hitboxes`], [`CharacterController`], [`MovementParams`], [`MoveIntent`], [`MoveState`],
//!   [`BodyVelocity`], [`PhysicsConfig`]): plain serde structs that load from RON with
//!   [`ferro_core::from_ron`] and are the ECS components (and resource) of the physics.
//! - **Collision files** ([`collision_file`], ADR-0130): the `*.collision.ron` files of imported
//!   models ([`ferro_core::CollisionAsset`]) checked into [`CollisionShapes`] and read through
//!   the content folder by the [`CollisionFiles`] resource; a [`CollisionFile`] body has one
//!   collider per shape, in file order.
//! - **World** ([`PhysicsWorld`]): every body carries an opaque `u64` user id; the simulation
//!   advances only in [`PhysicsWorld::step`], single-threaded with rapier's
//!   `enhanced-determinism`, and everything that lists bodies does so in ascending id order.
//!   [`PhysicsWorld::write_back`] copies a body's pose into its entity's transform (only the
//!   translation of a character: its facing is gameplay state).
//! - **Queries**: raycast, raycast_all, shapecast, overlap and hitscan with layer filters, an
//!   optional excluded id and results that never depend on insertion history.
//! - **Movement** ([`movement`]): the Quake/Source model as pure functions, fed to
//!   [`PhysicsWorld::move_character`].
//! - **Debug**: collider and hitbox wireframes into [`ferro_core::DebugLines`].
//! - **ECS** ([`ecs`]): [`ecs::register`], the systems of [`ecs::SYSTEMS`] that keep the
//!   [`PhysicsWorld`] resource in step with the components (body id = [`ecs::body_id`] of the
//!   entity), [`ecs::rebuild`] for a world restored from a snapshot, and gameplay queries that
//!   return live entities.
//!
//! One second of a player running forward on the id-based API (the [`ecs`] module drives the
//! same calls from components):
//!
//! ```
//! use ferro_core::math::Vec3;
//! use ferro_physics::{
//!     CharacterController, Collider, ColliderShape, CollisionLayers, MoveInput, MoveState,
//!     MovementParams, PhysicsWorld, Pose, RigidBody, movement,
//! };
//!
//! let mut world = PhysicsWorld::default();
//! let floor = Collider::new(ColliderShape::Box { half_extents: Vec3::new(10.0, 0.5, 10.0) });
//! let below = Pose::from_translation(Vec3::new(0.0, -0.5, 0.0));
//! world.add_body(1, below, &RigidBody::fixed(), &[floor], CollisionLayers::world())?;
//! let controller = CharacterController::default();
//! world.add_character(2, Vec3::ZERO, &controller, CollisionLayers::player())?;
//!
//! let (params, dt) = (MovementParams::default(), 1.0 / 128.0);
//! let mut state = MoveState::default();
//! let input = MoveInput { forward: 1.0, ..MoveInput::default() };
//! for _ in 0..128 {
//!     let planned = movement::plan_velocity(state, &input, 0.0, &params, dt);
//!     let moved = world.move_character(2, planned * dt, dt)?;
//!     state = movement::resolve_move(planned, &moved);
//!     world.step(dt)?;
//! }
//! let feet = world.pose(2).map(|pose| pose.translation);
//! assert!(feet.is_some_and(|feet| feet.z < -4.0 && feet.y.abs() < 1e-3));
//! # Ok::<(), ferro_physics::PhysicsError>(())
//! ```

pub mod body;
pub mod character;
pub mod collision_file;
pub mod debug;
pub mod ecs;
pub mod error;
pub mod hitbox;
pub mod layers;
pub mod movement;
pub mod pose;
pub mod query;
pub mod shapes;
pub mod world;

pub use body::{BodyKind, Collider, RigidBody};
pub use character::{CharacterController, CharacterMove};
pub use collision_file::{CollisionFile, CollisionFiles, CollisionShapes, LoadedCollision};
pub use debug::{colors, draw_hitboxes};
pub use ecs::{BodyVelocity, MoveIntent, PhysicsDebug};
pub use error::{InvalidValue, PhysicsError};
pub use hitbox::{Hitbox, HitboxHit, Hitboxes, HitscanTarget, hitscan};
pub use layers::{CollisionLayers, Layer, LayerMask, QueryFilter};
pub use movement::{MoveInput, MoveState, MovementParams};
pub use pose::Pose;
pub use query::{Ray, RayHit, ShapeHit, ShotHit};
pub use shapes::{ColliderShape, PrimitiveShape};
pub use world::{PhysicsConfig, PhysicsWorld};
