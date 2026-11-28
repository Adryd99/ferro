//! HDRI import (design §7, ADR-0032): a Radiance HDR or OpenEXR panorama under `raw/` becomes
//! an `Rgba16Float` KTX2 with a full mip chain (filtered in linear light), at most
//! [`MAX_HDRI_WIDTH`] wide.

use ferro_core::AssetPath;

use crate::color::ColorSpace;
use crate::decode::{ImageFileFormat, decode_linear};
use crate::hash::ContentHash;
use crate::ktx::write_ktx2;
use crate::meta::{AssetMeta, ImportSettings, License};
use crate::pipeline::error::ImportError;
use crate::pipeline::options::ImportOptions;
use crate::pipeline::outputs::{Outputs, check_request, commit};
use crate::pipeline::report::{ImportReport, TextureReport, TextureRole};
use crate::pipeline::source::{check_output, check_raw};
use crate::raster::{HdrFormat, Mips};
use crate::root::ContentRoot;

/// Widest HDRI the import writes; wider panoramas are filtered down (aspect kept).
pub const MAX_HDRI_WIDTH: u32 = 4096;

/// An HDRI import request.
#[derive(Debug, Clone, PartialEq)]
pub struct HdriImport {
    /// The `.hdr` or `.exr` file under `raw/`.
    pub source: AssetPath,
    /// The `.ktx2` to write under `processed/`.
    pub output: AssetPath,
    /// License and provenance (Poly Haven HDRIs are CC0).
    pub license: License,
}

/// Imports an HDRI: linear float pixels (non-finite values made finite before filtering), at
/// most [`MAX_HDRI_WIDTH`] wide, `Rgba16Float` with mips, KTX2, manifest. A failed import
/// writes nothing.
pub fn import_hdri(
    root: &ContentRoot,
    request: &HdriImport,
    options: &ImportOptions<'_>,
) -> Result<ImportReport, ImportError> {
    check_raw(&request.source)?;
    check_output(&request.output, "ktx2")?;
    let format = request
        .source
        .extension()
        .as_deref()
        .and_then(ImageFileFormat::from_extension)
        .filter(|format| format.is_float())
        .ok_or_else(|| ImportError::source(&request.source, "HDRIs are `.hdr` or `.exr` files"))?;
    let settings = ImportSettings::default();
    let config_input = options.config_input(root)?;
    check_request(
        &request.source,
        &settings,
        &request.license,
        config_input.as_slice(),
    )?;
    let bytes = root.read(&request.source)?;
    let mut image = decode_linear(&bytes, format, ColorSpace::Linear)
        .map_err(|error| ImportError::source(&request.source, error.to_string()))?;
    if image.width() > MAX_HDRI_WIDTH {
        let height = (u64::from(image.height()) * u64::from(MAX_HDRI_WIDTH)
            / u64::from(image.width()))
        .max(1) as u32;
        image = image.resized(MAX_HDRI_WIDTH, height);
    }
    let texture = image.to_texture(HdrFormat::Rgba16Float, Mips::Full);
    let ktx2 = write_ktx2(&texture).map_err(|error| ImportError::Ktx2 {
        path: request.output.to_string(),
        error,
    })?;
    let mut outputs = Outputs::default();
    outputs.add(request.output.clone(), ktx2);
    let meta = AssetMeta {
        source: request.source.clone(),
        source_hash: ContentHash::of(&bytes),
        settings,
        inputs: config_input.into_iter().collect(),
        license: request.license.clone(),
        tools: Vec::new(),
        outputs: Vec::new(),
        textures: Vec::new(),
    };
    let committed = commit(root, &request.output, meta, outputs)?;
    Ok(ImportReport {
        source: request.source.clone(),
        manifest: committed.manifest,
        profile: None,
        budget: None,
        tools: Vec::new(),
        cleanup: None,
        lods: Vec::new(),
        textures: vec![TextureReport {
            material: None,
            role: TextureRole::Environment,
            path: request.output.clone(),
            size: texture.width,
            format: format!("{:?}", texture.format),
            mips: texture.mips.len(),
            texel_density: None,
        }],
        collision: None,
        outputs: committed.outputs,
        removed: committed.removed,
        checks: Vec::new(),
        warnings: Vec::new(),
        preview: None,
    })
}
