//! Rendering of an app's world (M3 with the M4 renderer and the M8 effects; ADR-0110, ADR-0111,
//! ADR-0113, ADR-0154).
//!
//! - [`RenderExtract`] turns the world into the renderer's [`ferro_render::RenderScene`] every
//!   frame: the camera ([`CameraChoice`]: a named one, else the first `primary`, else the
//!   first), one instance per `MeshRenderer` part (primitives of unit size, glTF meshes through
//!   the asset database) with the `Highlight` of the entity or its nearest ancestor, content
//!   materials converted field by field with their textures, the local lights, the
//!   environment's sun, procedural sky and sky image, the particle effects of the
//!   `ParticleEmitter`s and of the shots, the static decals and bullet holes with the decal
//!   atlas, at the frame's [`scene_time`] (ADR-0154, ADR-0155), and poses blended between the
//!   last two ticks; a [`FrameRequest`] may replace the camera's rotation and field of view (the
//!   player's view between ticks and settings). The frame's [`Look`] is the scene's style file
//!   with its LUT, applied to the render settings with [`Look::settings`]. GPU resources are
//!   cached by asset path (particle effects too); [`RenderExtract::reload`] and
//!   [`RenderExtract::world_rebuilt`] follow hot reload (ADR-0098). A problem of one entity or
//!   resource is an [`ExtractIssue`] naming it and its field; the rest is still drawn. The first
//!   frame of every world first preloads its effects ([`RenderExtract::preload`], [`Preload`]):
//!   the effect files of its emitters and shot effects, the decal atlas and the pipelines the
//!   renderer draws them with, so the first shot reads no file and compiles nothing
//!   (ADR-0193).
//! - [`Offscreen`] captures images without a window ([`ShotSpec`], [`Shot`]), with the file names
//!   ([`shot_stem`]) and the JSON sidecar ([`ShotSidecar`]) of `ferro render`, `ferro shot` and
//!   `ferro sheet`.
//! - The GPU behind the extract is a [`RenderBackend`], so caching and invalidation are tested
//!   without one.
//! - [`check_particle_effect`] reads a particle effect file with the rules of `ferro validate`
//!   and of the games' content tests (ADR-0154).
//! - [`bake_input`] is what `ferro bake` bakes (ADR-0192): the extract of the scene right after
//!   loading on a backend that keeps the CPU data of every upload, as a
//!   [`ferro_render::bake::BakeScene`], without the entities that move ([`BakeInput`]). The
//!   frame's [`ferro_render::RenderScene::probes`] is the grid of `Environment.probes`.
//!
//! The extract reads the world between ticks and never writes it: what is drawn is never
//! simulated state (ADR-0007).

mod backend;
mod bake;
mod cache;
mod camera;
pub(crate) mod convert;
mod effects;
mod environment;
mod error;
mod extract;
mod lights;
mod look;
mod offscreen;
mod overlay;
mod particles;
mod poses;
mod preload;
mod view;

pub use backend::RenderBackend;
pub use bake::{BakeInput, LeftOut, bake_input};
pub use cache::{ReloadFailure, ReloadReport};
pub use camera::{CameraChoice, camera_entities, camera_names, select_camera};
pub use effects::scene_time;
pub use error::{ExtractError, ExtractIssue};
pub use extract::{FrameRequest, RenderExtract, RenderFrame};
pub use look::Look;
pub use offscreen::{
    DEFAULT_SIZE, Offscreen, Shot, ShotError, ShotSidecar, ShotSpec, ShotTimings, sheet_stem,
    shot_stem,
};
pub use overlay::UiOverlay;
pub use particles::check_particle_effect;
pub use preload::{Preload, PreloadFailure};
pub use view::{UnknownView, View};
