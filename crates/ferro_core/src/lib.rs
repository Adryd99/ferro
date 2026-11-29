//! Core types shared by every Ferro crate: math, time, ids, deterministic RNG and common errors.
//!
//! Layer 0 of the engine (ADR-0005): it depends on no other Ferro crate. The value types here
//! ([`Transform`], [`AssetPath`], [`Diagnostic`], [`Tick`], [`DebugLines`]) are shared contracts
//! between crates that do not know each other (e.g. physics produces debug lines, the renderer
//! draws them). [`WorldRng`] and [`SimTime`] are the simulation's random numbers and clock;
//! [`Hash64`] is the stable hash of states and contents.
//!
//! Content files (design §5, ADR-0093) are read through [`ContentRoot`] (case-exact paths on
//! every platform) and parsed with [`from_ron`] or, value by value, with [`RonSlice`];
//! [`SourceMap`] finds where a field path is written, so that every [`Diagnostic`] has a file,
//! a line and a column, and [`suggest`] gives the "did you mean" of mistyped names.
//!
//! [`CollisionAsset`] is the collision file format (`*.collision.ron`, ADR-0130) that the import
//! pipeline writes and the physics reads.

pub mod asset_path;
pub mod collision;
pub mod content;
pub mod content_root;
pub mod debug_draw;
pub mod diagnostic;
pub mod field_path;
pub mod hash;
pub mod rng;
pub mod ron_slice;
pub mod source_map;
pub mod suggest;
pub mod tick;
pub mod time;
pub mod transform;

/// Math types (glam): vectors, quaternions, matrices.
pub mod math {
    pub use glam::{Affine3A, EulerRot, Mat3, Mat4, Quat, Vec2, Vec3, Vec3A, Vec4};
}

pub use asset_path::{AssetPath, AssetPathError};
pub use collision::{COLLISION_SUFFIX, CollisionAsset, CollisionShape};
pub use content::{from_ron, ron_options, to_ron};
pub use content_root::{ContentError, ContentRoot, FileListing};
pub use debug_draw::{DebugLine, DebugLines};
pub use diagnostic::{Diagnostic, Severity};
pub use hash::{Hash64, Hash64ParseError, StableHasher};
pub use rng::{Rng, SampleRange, WorldRng};
pub use ron_slice::RonSlice;
pub use source_map::{
    LineIndex, Location, RonEntry, RonField, RonNode, RonShape, SourceMap, TextPos,
};
pub use suggest::suggest;
pub use tick::{Tick, TickRate, TickRateError};
pub use time::SimTime;
pub use transform::Transform;
