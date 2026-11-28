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
//! in ADR-0023, the HDR frame passes (opaque, sky, tonemap) in ADR-0024 and the stylized
//! shading model in ADR-0025.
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

pub mod demo;
pub mod procedural;
pub mod shader;

mod capture;
mod error;
mod frame;
mod gpu;
mod handle;
mod material;
mod mesh;
mod overlay;
mod pipeline;
mod readback;
mod renderer;
mod scene;
mod settings;
mod surface;
mod target;
#[cfg(test)]
mod test_support;
mod texture;
mod timing;

pub use capture::{Capture, CaptureInfo, FrameMetrics, Image, PassMetrics};
pub use error::RenderError;
pub use gpu::{AdapterInfo, AdapterRequest, Gpu, GpuBackend, GpuDeviceType, GpuFeatures};
pub use handle::{MaterialHandle, MeshHandle, TextureHandle};
pub use material::{MaterialDesc, MaterialError, MaterialModel, StyleParams};
pub use mesh::{MeshUploadError, generate_tangents};
pub use overlay::FrameOutput;
pub use renderer::Renderer;
pub use scene::{Ambient, Camera, RenderInstance, RenderScene, Sky, Sun};
pub use settings::{DebugView, RenderSettings, Tonemapper, UnknownName};
pub use surface::WindowSurface;
pub use texture::{TextureUploadError, wgpu_format};

/// The wgpu version this crate is built on, re-exported for callers that create surfaces.
pub use wgpu;
