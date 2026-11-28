//! Asset database: glTF and texture loading, import pipeline, manifests with hashes and licenses.
//!
//! [`MeshData`] and [`TextureData`] are the CPU-side contract between asset loading (this
//! crate) and the renderer (`ferro_render`, one layer above). Fields may be added; renaming or
//! removing one requires an ADR because both sides depend on it.

pub mod mesh;
pub mod texture;

pub use mesh::{MeshData, MeshError};
pub use texture::{TextureData, TextureError, TextureFormat};
