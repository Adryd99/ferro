//! The import pipeline behind `ferro import` (design §7, ADR-0032, ADR-0033, ADR-0034): raw
//! assets under `content/raw/` become engine-ready files under `content/processed/`, with a
//! `.meta.ron` manifest, deterministically.
//!
//! - Models ([`import_model`]): normalization, cleanup and decimation to the profile budget and
//!   normal/AO bake (Blender headless, [`Blender`]), delighting, LODs, collision shapes,
//!   BC7/BC5 textures in KTX2, and a preview hook ([`PreviewRenderer`]).
//! - Tileable materials ([`import_material`]): texture maps to albedo, normal and ORM KTX2, with
//!   the optional stylization pass.
//! - HDRIs ([`import_hdri`]): Radiance HDR or OpenEXR to `Rgba16Float` KTX2 with mips.
//!
//! Profiles and every tunable parameter live in [`ImportConfig`] (RON, with the design's
//! defaults, `content/import.ron`: [`CONFIG_FILE`]). Every import checks its request before any
//! work and keeps its outputs in memory until the manifest validates: a failed import writes
//! nothing.
//!
//! `ferro validate` checks a manifest again with [`audit_manifest`] (ADR-0131): its text, its
//! files and the budget of its profile under the current configuration, with the same checks
//! the import reports ([`budget`]).

pub mod audit;
pub mod bake;
pub mod blender;
pub mod budget;
pub mod cleanup;
pub mod collision;
pub mod compress;
pub mod config;
pub mod delight;
pub mod error;
pub mod filter;
pub mod hdri;
pub mod lod;
pub mod maps;
pub mod material;
pub mod model;
pub mod normalize;
pub mod options;
pub mod outputs;
pub mod preview;
pub mod report;
pub mod source;
pub mod stylize;
pub mod texel;
pub mod textures;

pub use audit::{audit_manifest, budget_problems};
pub use blender::{Blender, BlenderError};
pub use budget::{budget_checks, lod_warnings, texture_check, triangle_check};
pub use collision::{COLLISION_SUFFIX, CollisionAsset, CollisionError, CollisionShape};
pub use compress::{BcFormat, DecompressError, compress_levels, decompress_level};
pub use config::{
    BakeSettings, Budget, BudgetPatch, CONFIG_FILE, CleanupSettings, CollisionKind,
    DecompositionSettings, DelightSettings, ImportConfig, PaletteColor, ProfilePatches,
    StylizeSettings, TriangleBudget,
};
pub use error::ImportError;
pub use hdri::{HdriImport, import_hdri};
pub use material::{MaterialImport, MaterialMaps, NormalConvention, import_material};
pub use model::{ModelImport, import_model};
pub use options::{BUILTIN_TOOLS, ImportOptions, MeshTools};
pub use preview::{PreviewRenderer, PreviewRequest, PreviewView};
pub use report::{BudgetCheck, ImportReport, LodReport, TextureReport, TextureRole};
pub use source::{
    ImportKind, StagedSource, category_folder, default_output, output_base, stage_source,
};
