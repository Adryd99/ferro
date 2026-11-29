//! Errors of the renderer, with the resource label, the field and the expected values
//! (design principle 6).

use std::path::PathBuf;

use thiserror::Error;

use crate::material::MaterialError;
use crate::mesh::MeshUploadError;
use crate::probes::ProbeGridError;
use crate::shader::ShaderError;
use crate::texture::TextureUploadError;

/// Everything that can go wrong in `ferro_render`.
#[derive(Debug, Error)]
pub enum RenderError {
    /// No adapter satisfies the request (ADR-0023).
    #[error(
        "no GPU adapter matches the request ({request}); adapters found: {available}. Install a \
         Vulkan or DX12 driver (Linux without a GPU: Mesa lavapipe) or adjust WGPU_BACKEND, \
         WGPU_ADAPTER_NAME or WGPU_POWER_PREF"
    )]
    NoAdapter {
        /// The request, in words.
        request: String,
        /// Every adapter the instance enumerated, or `none`.
        available: String,
    },
    /// The adapter does not provide what the renderer needs.
    #[error("adapter `{adapter}` is not supported: {reason}")]
    UnsupportedAdapter {
        /// Adapter name.
        adapter: String,
        /// What is missing.
        reason: String,
    },
    /// The device could not be opened.
    #[error("cannot open a GPU device on adapter `{adapter}`: {message}")]
    RequestDevice {
        /// Adapter name.
        adapter: String,
        /// wgpu's explanation.
        message: String,
    },
    /// A mesh cannot be uploaded.
    #[error("mesh `{label}`: {source}")]
    Mesh {
        /// Label given to `add_mesh` (usually the asset path).
        label: String,
        /// What is wrong with it.
        #[source]
        source: MeshUploadError,
    },
    /// A texture cannot be uploaded.
    #[error("texture `{label}`: {source}")]
    Texture {
        /// Label given to `add_texture` (usually the asset path).
        label: String,
        /// What is wrong with it.
        #[source]
        source: TextureUploadError,
    },
    /// A material is invalid.
    #[error("material `{label}`: {source}")]
    Material {
        /// Label given to `add_material` (usually the asset path).
        label: String,
        /// The offending field.
        #[source]
        source: MaterialError,
    },
    /// An image cannot be used as an environment map (ADR-0102).
    #[error("environment `{label}`: expected {expected}, found {found}")]
    InvalidEnvironment {
        /// Label given to `add_environment` (usually the asset path).
        label: String,
        /// What a valid image looks like.
        expected: String,
        /// What was found.
        found: String,
    },
    /// A light probe grid is invalid (ADR-0102).
    #[error("probe grid `{label}`: {source}")]
    ProbeGrid {
        /// Label given to `add_probe_grid` (usually the asset path).
        label: String,
        /// The offending field.
        #[source]
        source: ProbeGridError,
    },
    /// A particle effect is invalid or names assets that were not uploaded (ADR-0150).
    #[error("particle effect `{label}`: {}", summary(problems))]
    ParticleEffect {
        /// Label given to `add_particle_effect` (usually the asset path).
        label: String,
        /// Every problem, with its field.
        problems: Vec<ferro_core::Diagnostic>,
    },
    /// A field of the render scene is invalid.
    #[error("render scene: field `{field}`: expected {expected}, found {found}")]
    InvalidScene {
        /// Dotted path of the field (e.g. `instances[3].mesh`).
        field: String,
        /// What a valid value looks like.
        expected: String,
        /// What was found.
        found: String,
    },
    /// A render setting is invalid.
    #[error("render settings: field `{field}`: expected {expected}, found {found}")]
    InvalidSettings {
        /// Field name (e.g. `exposure_ev`).
        field: &'static str,
        /// What a valid value looks like.
        expected: String,
        /// What was found.
        found: String,
    },
    /// The requested image size is out of range.
    #[error("image size {width}x{height} is invalid: both sides must be between 1 and {max}")]
    InvalidSize {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
        /// Largest side the device supports.
        max: u32,
    },
    /// A handle that does not belong to this renderer.
    #[error("unknown {kind} handle {index}: this renderer has {loaded} of them")]
    UnknownHandle {
        /// `mesh`, `texture` or `material`.
        kind: &'static str,
        /// Index of the handle.
        index: u32,
        /// Resources of that kind loaded so far.
        loaded: usize,
    },
    /// More resources than handles can address.
    #[error("too many {kind} resources (the limit is {max})")]
    TooManyResources {
        /// `mesh`, `texture` or `material`.
        kind: &'static str,
        /// Largest number of resources.
        max: u32,
    },
    /// The window surface cannot be used with this adapter (ADR-0026).
    #[error("the window surface cannot be used with adapter `{adapter}`: {reason}")]
    SurfaceUnsupported {
        /// Adapter name.
        adapter: String,
        /// What is missing.
        reason: String,
    },
    /// The window surface was lost: create a new surface and a new `WindowSurface` (ADR-0026).
    #[error("the window surface was lost; create a new surface from the window")]
    SurfaceLost,
    /// An embedded shader is broken (a bug: the shader tests catch it first).
    #[error(transparent)]
    Shader(#[from] ShaderError),
    /// wgpu reported an error during an operation.
    #[error("GPU error while {operation}: {message}")]
    Gpu {
        /// What the renderer was doing.
        operation: &'static str,
        /// wgpu's explanation.
        message: String,
    },
    /// Reading results back from the GPU failed.
    #[error("GPU readback failed: {0}")]
    Readback(String),
    /// Writing an output file failed.
    #[error("cannot write `{path}`: {source}")]
    Io {
        /// File being written.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: std::io::Error,
    },
    /// PNG encoding failed.
    #[error("cannot encode the PNG image: {0}")]
    Png(#[source] image::ImageError),
    /// Serializing the capture sidecar failed.
    #[error("cannot serialize the capture sidecar: {0}")]
    Json(#[source] serde_json::Error),
}

/// The problems of a particle effect in one line: the first, and how many more there are.
fn summary(problems: &[ferro_core::Diagnostic]) -> String {
    match problems {
        [] => "invalid".to_owned(),
        [only] => only.to_string(),
        [first, rest @ ..] => format!("{first} (and {} more)", rest.len()),
    }
}

impl RenderError {
    /// True if no usable adapter exists: GPU tests skip instead of failing (ADR-0023).
    pub fn is_no_adapter(&self) -> bool {
        matches!(
            self,
            Self::NoAdapter { .. } | Self::UnsupportedAdapter { .. }
        )
    }
}
