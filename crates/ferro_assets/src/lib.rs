//! Asset database: glTF and texture loading, import pipeline, manifests with hashes and licenses.
//!
//! [`MeshData`] and [`TextureData`] are the CPU-side contract between asset loading (this
//! crate) and the renderer (`ferro_render`, one layer above). Fields may be added; renaming or
//! removing one requires an ADR because both sides depend on it.
//!
//! - [`ContentRoot`] (from `ferro_core`, ADR-0093) resolves and reads
//!   [`AssetPath`](ferro_core::AssetPath)s inside `content/` with exact letter case on every
//!   platform, and [`write_content`] writes there (ADR-0132); [`AssetDb`] loads and caches
//!   models and textures and drops them on [`AssetDb::invalidate`] (ADR-0030).
//! - glTF/GLB: [`load_gltf`] and [`load_gltf_file`] give a [`Model`] (meshes, materials,
//!   images, nodes, and the features it skipped); every primitive has normals, UVs and
//!   MikkTSpace tangents. [`write_glb`] writes one back, deterministically.
//! - Textures: [`decode_texture`] (PNG, JPEG, HDR, EXR, mips filtered in linear light),
//!   [`read_ktx2`] and [`write_ktx2`].
//! - Manifests: [`AssetMeta`] (`*.meta.ron`, ADR-0031: source, settings, license, outputs and
//!   the material and role of every texture) and [`collect_licenses`].
//! - The import pipeline behind `ferro import` ([`pipeline`], ADR-0032 to ADR-0034): models
//!   (Blender cleanup, decimation and bake, delighting, LODs, collision, BC7/BC5 KTX2),
//!   tileable materials and HDRIs.

pub mod color;
pub mod content;
pub mod db;
pub mod decode;
pub mod error;
pub mod geometry;
pub mod gltf_read;
pub mod gltf_write;
pub mod hash;
pub mod ktx;
pub mod licenses;
pub mod mesh;
pub mod meta;
pub mod model;
pub mod pipeline;
pub mod raster;
pub mod texture;
mod uri;

pub use color::ColorSpace;
pub use content::write_content;
pub use db::{AssetDb, MeshRef};
pub use decode::{DecodeError, ImageFileFormat, decode_linear, decode_rgba8, decode_texture};
pub use error::AssetError;
pub use ferro_core::ContentRoot;
pub use gltf_read::{GltfError, load_gltf, load_gltf_file};
pub use gltf_write::write_glb;
pub use hash::{ContentHash, ContentHashError};
pub use ktx::{Ktx2Error, read_ktx2, write_ktx2};
pub use licenses::{LicenseEntry, LicenseReport, collect_licenses};
pub use mesh::{MeshData, MeshError};
pub use meta::{
    AssetMeta, ImportProfile, ImportSettings, InputFile, License, MaterialTexture, OutputFile,
    TextureRole, manifest_path,
};
pub use model::{
    AlphaMode, IgnoredFeatures, Material, Mesh, MeshInstance, Model, ModelImage, Node, Primitive,
    SelectError, TextureRef, TextureSlot,
};
pub use raster::{HdrFormat, LinearImage, Mips, RasterError, Rgba8Image};
pub use texture::{TextureData, TextureError, TextureFormat};
