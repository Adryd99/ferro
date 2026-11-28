//! Physics on top of rapier: bodies, colliders, character controller, raycasts and collision layers.
//!
//! Layer 3 of the engine (ADR-0005): it depends only on `ferro_core`. The decisions behind the
//! API are in ADR-0040 (bodies by user id, deterministic queries, hitboxes outside rapier) and
//! ADR-0041 (movement model and its defaults).
//!
//! - **Data** ([`RigidBody`], [`Collider`], [`CollisionLayers`], [`Hitboxes`],
//!   [`CharacterController`], [`MovementParams`], [`PhysicsConfig`]): plain serde structs that
//!   load from RON with [`ferro_core::from_ron`] and become ECS components later.
//! - **World** ([`PhysicsWorld`]): every body carries an opaque `u64` user id; the simulation
//!   advances only in [`PhysicsWorld::step`], single-threaded with rapier's
//!   `enhanced-determinism`, and everything that lists bodies does so in ascending id order.
//! - **Queries**: raycast, raycast_all, shapecast, overlap and hitscan with layer filters, an
//!   optional excluded id and results that never depend on insertion history.
//! - **Movement** ([`movement`]): the Quake/Source model as pure functions, fed to
//!   [`PhysicsWorld::move_character`].
//! - **Debug**: collider and hitbox wireframes into [`ferro_core::DebugLines`].

pub mod body;
pub mod character;
pub mod debug;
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
pub use debug::{colors, draw_hitboxes};
pub use error::{InvalidValue, PhysicsError};
pub use hitbox::{Hitbox, HitboxHit, Hitboxes, HitscanTarget, hitscan};
pub use layers::{CollisionLayers, Layer, LayerMask, QueryFilter};
pub use movement::{MoveInput, MoveState, MovementParams};
pub use pose::Pose;
pub use query::{Ray, RayHit, ShapeHit, ShotHit};
pub use shapes::{ColliderShape, PrimitiveShape};
pub use world::{PhysicsConfig, PhysicsWorld};
