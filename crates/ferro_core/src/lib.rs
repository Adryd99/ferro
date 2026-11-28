//! Core types shared by every Ferro crate: math, time, ids, deterministic RNG and common errors.
//!
//! Layer 0 of the engine (ADR-0005): it depends on no other Ferro crate. The value types here
//! ([`Transform`], [`AssetPath`], [`Diagnostic`], [`Tick`], [`DebugLines`]) are shared contracts
//! between crates that do not know each other (e.g. physics produces debug lines, the renderer
//! draws them). [`WorldRng`] and [`SimTime`] are the simulation's random numbers and clock;
//! [`Hash64`] is the stable hash of states and contents.

pub mod asset_path;
pub mod content;
pub mod debug_draw;
pub mod diagnostic;
pub mod hash;
pub mod rng;
pub mod tick;
pub mod time;
pub mod transform;

/// Math types (glam): vectors, quaternions, matrices.
pub mod math {
    pub use glam::{Affine3A, EulerRot, Mat3, Mat4, Quat, Vec2, Vec3, Vec3A, Vec4};
}

pub use asset_path::{AssetPath, AssetPathError};
pub use content::{from_ron, to_ron};
pub use debug_draw::{DebugLine, DebugLines};
pub use diagnostic::{Diagnostic, Severity};
pub use hash::{Hash64, Hash64ParseError, StableHasher};
pub use rng::{Rng, SampleRange, WorldRng};
pub use tick::{Tick, TickRate, TickRateError};
pub use time::SimTime;
pub use transform::Transform;
