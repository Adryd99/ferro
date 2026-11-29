//! Box-projected decals (design §6, ADR-0153): the decals of a scene as plain data
//! ([`DecalDesc`]), the ring of bullet holes ([`DecalRing`]), the atlas every decal of a frame
//! samples ([`DecalAtlas`]) and the engine's procedural atlas ([`engine_atlas`]).
//!
//! Decals are presentation (ADR-0007): the image at a scene time depends only on the scene at
//! that time. The CPU fades them by age and drops those outside the view; the light culling
//! pass assigns the rest to the clusters of the lights' grid (ADR-0100) and the opaque pass
//! applies the decals of a fragment's cluster to its surface before shading it (the slot of
//! ADR-0028), oldest first.
//!
//! ```
//! use ferro_core::math::Vec3;
//! use ferro_render::decals::{AtlasDecal, DecalDesc, DecalFade, DecalRing};
//!
//! // A 7 cm bullet hole on a wall facing +Z, hit at t = 2 s, gone after 30 s.
//! let hole = DecalDesc {
//!     rect: AtlasDecal::BulletHole.rect(),
//!     roughness: Some(0.95),
//!     start_time: 2.0,
//!     fade: DecalFade::lasting(30.0, 5.0),
//!     ..DecalDesc::on_surface(Vec3::new(0.0, 1.2, -3.0), Vec3::Z, Vec3::splat(0.07), 40.0)
//! };
//! let mut holes = DecalRing::default();
//! holes.push(hole);
//! assert_eq!((holes.len(), holes.capacity()), (1, 256));
//! assert_eq!(hole.opacity_at(1.0), 0.0, "not there yet");
//! assert_eq!(hole.opacity_at(2.5), 1.0);
//! ```

mod atlas;
mod desc;
pub(crate) mod gpu;
mod ring;

#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;

pub use atlas::{ATLAS_CELL, AtlasDecal, AtlasImages, engine_atlas};
pub use desc::{DecalAtlas, DecalDesc, DecalFade, MAX_DECALS};
pub use ring::{DEFAULT_BULLET_HOLES, DecalRing, MAX_BULLET_HOLES};

pub(crate) use gpu::{DecalBuffers, FrameDecals};
pub(crate) use ring::is_default as is_default_ring;
