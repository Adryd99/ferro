//! wgpu renderer: stylized PBR, shadows, IBL, post-processing, particles, decals, offscreen
//! capture and debug views.
//!
//! Layer 4 of the engine (ADR-0005): it depends only on `ferro_core` and `ferro_assets`.
//! Resources are uploaded once and referenced by handle; every frame the extract step hands
//! over plain data ([`RenderScene`]) and gets an image back (ADR-0020) or presents it to a
//! window surface created by the caller ([`WindowSurface`], ADR-0026). The caller can draw on
//! top of a frame before it is submitted (the HUD: [`Renderer::capture_with`],
//! [`Renderer::render_to_surface_with`], [`FrameOutput`], ADR-0027). GPU conventions
//! (reverse-Z, color spaces, tangents) are in ADR-0021, shaders in ADR-0022, adapter selection
//! in ADR-0023, the HDR frame in ADR-0024 and the stylized shading model in ADR-0025.
//!
//! A frame is an explicit list of passes (ADR-0028): `shadow` (cascaded shadow maps of the sun,
//! ADR-0029), `depth_prepass`, `light_culling` (clustered Forward+ point and spot lights and
//! decals, ADR-0100, ADR-0153), `ssao` (GTAO, ADR-0103), `opaque`, `sky`, `particles`,
//! `transparent`, `bloom` and `tonemap` (the post chain, ADR-0104), then the caller's overlay.
//! Material models, the enemy highlight, frustum culling and the diagnostic debug views are in
//! ADR-0101; the indirect light (HDR environments, the procedural sky baked as one, light
//! probes) in ADR-0102. The look of a game comes from its style file ([`Style`], ADR-0105); the
//! [`reference`](mod@reference) scene fixes the default look and its golden images protect it
//! (ADR-0106). GPU [`particles`] defined in RON are simulated by the `particles` pass and drawn
//! in the transparent one (ADR-0150, ADR-0151); box-projected [`decals`] (the scene's and a ring
//! of bullet holes) are assigned to the light clusters and applied by the opaque pass
//! (ADR-0153); the [`effects`] scene shows the reference effects and decals at frozen times
//! (ADR-0152). Pipelines are created by the first frame that draws with them (ADR-0028), or
//! ahead of it for the particle effects a world can show ([`Renderer::warm_up`], ADR-0193), so
//! that the first shot compiles nothing; [`Renderer::pipeline_count`] tells whether a frame did.
//!
//! ```no_run
//! use ferro_render::{AdapterRequest, Gpu, RenderSettings, Renderer, demo};
//!
//! let gpu = Gpu::new(&AdapterRequest::from_env())?;
//! let mut renderer = Renderer::new(gpu)?;
//! let scene = demo::build(&mut renderer)?;
//! let capture = renderer.capture(&scene, &RenderSettings::default(), 960, 540)?;
//! capture.write("out/demo.png")?; // also writes out/demo.json
//! # Ok::<(), ferro_render::RenderError>(())
//! ```

pub mod bake;
pub mod demo;
pub mod procedural;
pub mod reference;
pub mod sh;
pub mod shader;

// The effects of M8: particles, decals and the scene that shows them (ADR-0150..0153).
pub mod decals;
pub mod effects;
pub mod particles;

mod capture;
mod cascades;
mod culling;
mod draw;
mod error;
mod frame;
mod gpu;
mod handle;
mod ibl;
mod indirect;
mod lights;
mod lut;
mod material;
mod mesh;
mod overlay;
mod passes;
mod pipeline;
mod probes;
mod readback;
mod renderer;
mod resources;
mod ron_paths;
mod scene;
mod settings;
mod style;
mod surface;
mod target;
#[cfg(test)]
mod test_support;
mod texture;
mod timing;

pub use capture::{Capture, CaptureInfo, FrameMetrics, Image, PassMetrics};
pub use decals::{DecalAtlas, DecalDesc, DecalFade, DecalRing};
pub use error::RenderError;
pub use gpu::{AdapterInfo, AdapterRequest, Gpu, GpuBackend, GpuDeviceType, GpuFeatures};
pub use handle::{
    EnvironmentHandle, LutHandle, MaterialHandle, MeshHandle, ParticleEffectHandle,
    ProbeGridHandle, TextureHandle,
};
pub use lights::{Light, MAX_LIGHTS, PointLight, SpotLight};
pub use lut::{LUT_SIZE_RANGE, Lut3d};
pub use material::{MaterialDesc, MaterialError, MaterialModel, StyleParams};
pub use mesh::{MeshUploadError, generate_tangents};
pub use overlay::FrameOutput;
pub use particles::{ParticleAssets, ParticleEffect, ParticleEmitter, ParticleInstance};
pub use probes::{MAX_PROBES, ProbeGrid, ProbeGridError};
pub use renderer::Renderer;
pub use scene::{Camera, Environment, Highlight, RenderInstance, RenderScene, Sky, Sun};
pub use settings::{
    BloomSettings, DebugView, RenderSettings, ShadowSettings, SsaoSettings, Tonemapper, UnknownName,
};
pub use style::{ShadowStyle, Style};
pub use surface::WindowSurface;
pub use texture::{TextureUploadError, wgpu_format};

/// The wgpu version this crate is built on, re-exported for callers that create surfaces.
pub use wgpu;
