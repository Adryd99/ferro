//! Particle effects (design §6, ADR-0150, ADR-0151): the `content/particles/*.ron` format
//! ([`ParticleEffect`]), the instances placed in a frame ([`ParticleInstance`]) and the GPU
//! simulation and drawing behind them.
//!
//! Particles are presentation (ADR-0007): the image at a scene time depends only on the scene
//! at that time. The CPU lists the live particles of every emitter from its spawn calendar and
//! its ring pool; a compute pass evaluates each one from its birth (closed-form motion, or fixed
//! steps against the frame's depth when it collides), lights it and sorts the alpha-blended
//! ones; the transparent pass draws them between the transparent meshes, far to near.
//!
//! ```
//! use ferro_render::particles::ParticleEffect;
//!
//! let effect = ParticleEffect::parse(
//!     "ParticleEffect(emitters: [(spawn: (bursts: [(time: 0.0, count: 8)]), blend: Additive)])",
//!     "particles/flash.ron",
//! )
//! .expect("a valid effect");
//! assert_eq!(effect.end_time(), Some(2.0), "a one-second cycle, particles living a second");
//! ```

mod curve;
mod effect;
mod format;
pub(crate) mod gpu;
pub(crate) mod hash;
mod instance;
mod order;
mod pipeline;
mod schedule;
mod system;
mod validate;

#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;

pub use curve::{Curve, Gradient, MAX_CURVE_KEYS, ValueRange};
pub use format::{
    Atlas, AtlasAnimation, Blend, Burst, Collision, Lighting, ParticleEffect, ParticleEmitter,
    RenderMode, Rotation, Shape, Spawn,
};
pub use instance::{ParticleAssets, ParticleInstance};
pub use system::MAX_FRAME_PARTICLES;
pub use validate::{
    MAX_BURSTS, MAX_COLLIDING_LIFETIME, MAX_COLLIDING_PARTICLES, MAX_EMITTERS, MAX_LIFETIME,
    MAX_PARTICLES, MAX_SORTED_PARTICLES,
};

pub(crate) use effect::LoadedEffect;
pub(crate) use order::{TransparentItem, merge_into};
pub(crate) use system::{ParticleCounts, ParticleSystem};
