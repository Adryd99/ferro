//! Tileable material import (design §7 "Materiali per le superfici", ADR-0033): the texture maps
//! of an ambientCG or Poly Haven set become albedo, normal and ORM KTX2 files, optionally
//! stylized (`--stylize`). The albedo is the manifest source, the other maps its inputs.

use ferro_core::AssetPath;

use crate::color::ColorSpace;
use crate::decode::{ImageFileFormat, decode_rgba8};
use crate::hash::ContentHash;
use crate::ktx::write_ktx2;
use crate::meta::{AssetMeta, ImportSettings, InputFile, License, MaterialTexture};
use crate::pipeline::compress::BcFormat;
use crate::pipeline::error::ImportError;
use crate::pipeline::filter::{Edge, to_oklab};
use crate::pipeline::maps::{
    OrmSources, color_levels, encode, flip_green, normal_levels, pack_orm,
};
use crate::pipeline::options::ImportOptions;
use crate::pipeline::outputs::{Outputs, check_request, commit};
use crate::pipeline::report::{ImportReport, TextureReport, TextureRole};
use crate::pipeline::source::check_raw;
use crate::pipeline::stylize::{stylize_albedo, stylize_normals};
use crate::pipeline::texel::nearest_power_of_two;
use crate::raster::{LinearImage, Rgba8Image};
use crate::root::ContentRoot;

/// How a normal map encodes +Y.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NormalConvention {
    /// +Y up the image (OpenGL, glTF, Blender): Ferro's convention.
    #[default]
    OpenGl,
    /// +Y down the image (DirectX): the green channel is flipped on import.
    DirectX,
}

/// The maps of a material set; only the albedo is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialMaps {
    /// Base color (sRGB).
    pub albedo: AssetPath,
    /// Tangent-space normal map.
    pub normal: Option<AssetPath>,
    /// How `normal` encodes +Y.
    pub normal_convention: NormalConvention,
    /// Roughness (grayscale).
    pub roughness: Option<AssetPath>,
    /// Metalness (grayscale).
    pub metallic: Option<AssetPath>,
    /// Ambient occlusion (grayscale).
    pub occlusion: Option<AssetPath>,
    /// Occlusion, roughness and metallic already packed in R, G, B (Poly Haven `arm`).
    pub orm: Option<AssetPath>,
}

/// Map name suffixes of ambientCG and Poly Haven sets, lowercase, longest first per role.
const ALBEDO: &[&str] = &[
    "basecolor",
    "base_color",
    "diffuse",
    "albedo",
    "color",
    "diff",
    "col",
];
const NORMAL_GL: &[&str] = &[
    "normal_opengl",
    "normalgl",
    "normal_gl",
    "nor_gl",
    "normal",
    "nrm",
];
const NORMAL_DX: &[&str] = &["normal_directx", "normaldx", "normal_dx", "nor_dx"];
const ROUGHNESS: &[&str] = &["roughness", "rough"];
const METALLIC: &[&str] = &["metalness", "metallic", "metal"];
const OCCLUSION: &[&str] = &["ambientocclusion", "ambient_occlusion", "occlusion", "ao"];
const PACKED: &[&str] = &["arm", "orm"];
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

impl MaterialMaps {
    /// The set an albedo belongs to, found by name next to it: `rock_diff_1k.jpg` finds
    /// `rock_nor_gl_1k.jpg`, `rock_rough_1k.jpg`, ...; `Rock030_1K_Color.jpg` finds
    /// `Rock030_1K_NormalGL.jpg`, ...
    pub fn discover(root: &ContentRoot, albedo: &AssetPath) -> Result<Self, ImportError> {
        let (folder, file) = match albedo.path().rsplit_once('/') {
            Some((folder, file)) => (Some(folder), file),
            None => (None, albedo.path()),
        };
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let (prefix, tail) = split_role(stem, ALBEDO).ok_or_else(|| {
            ImportError::source(
                albedo,
                format!(
                    "the albedo's name has no color suffix ({}); name it like \
                     `name_Color.png` or `name_diff_1k.jpg`",
                    ALBEDO.join(", ")
                ),
            )
        })?;
        let dir = match folder {
            Some(folder) => root.path().join(folder),
            None => root.path().to_path_buf(),
        };
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map_err(|error| ImportError::Work {
                action: "list",
                path: dir.clone(),
                error,
            })?
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        let find = |roles: &[&str]| -> Option<AssetPath> {
            roles.iter().find_map(|role| {
                names.iter().find_map(|name| {
                    let (name_stem, extension) = name.rsplit_once('.')?;
                    let wanted = format!("{prefix}_{role}{tail}");
                    let matches = name_stem.eq_ignore_ascii_case(&wanted)
                        && IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str());
                    matches.then(|| {
                        let path = match folder {
                            Some(folder) => format!("{folder}/{name}"),
                            None => name.clone(),
                        };
                        AssetPath::parse(&path).ok()
                    })?
                })
            })
        };
        let gl = find(NORMAL_GL);
        let dx = find(NORMAL_DX);
        let (normal, normal_convention) = match (gl, dx) {
            (Some(gl), _) => (Some(gl), NormalConvention::OpenGl),
            (None, Some(dx)) => (Some(dx), NormalConvention::DirectX),
            (None, None) => (None, NormalConvention::OpenGl),
        };
        Ok(Self {
            albedo: albedo.clone(),
            normal,
            normal_convention,
            roughness: find(ROUGHNESS),
            metallic: find(METALLIC),
            occlusion: find(OCCLUSION),
            orm: find(PACKED),
        })
    }

    /// The maps besides the albedo, in a fixed order.
    pub fn others(&self) -> Vec<&AssetPath> {
        [
            &self.normal,
            &self.roughness,
            &self.metallic,
            &self.occlusion,
            &self.orm,
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The default output prefix: the albedo's path under `processed/` without the role
    /// suffix (`raw/materials/rock_diff_1k.jpg` → `processed/materials/rock_1k`).
    pub fn default_prefix(&self) -> Result<AssetPath, ImportError> {
        check_raw(&self.albedo)?;
        let relative = &self.albedo.path()["raw/".len()..];
        let (folder, file) = match relative.rsplit_once('/') {
            Some((folder, file)) => (format!("{folder}/"), file),
            None => (String::new(), relative),
        };
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let name = match split_role(stem, ALBEDO) {
            Some((prefix, tail)) => format!("{prefix}{tail}"),
            None => stem.to_owned(),
        };
        AssetPath::parse(&format!("processed/{folder}{name}"))
            .map_err(|error| ImportError::source(&self.albedo, error.to_string()))
    }
}

/// Splits `stem` around the last `_<role>` token (followed by the end, `_` or `-`): returns
/// the part before and the part after (`rock_diff_1k` → `rock`, `_1k`).
fn split_role<'a>(stem: &'a str, roles: &[&str]) -> Option<(&'a str, &'a str)> {
    let lower = stem.to_ascii_lowercase();
    let mut best: Option<(usize, usize)> = None;
    for role in roles {
        let token = format!("_{role}");
        let mut from = 0;
        while let Some(found) = lower[from..].find(&token) {
            let start = from + found;
            let end = start + token.len();
            let boundary = lower[end..].is_empty()
                || lower[end..].starts_with('_')
                || lower[end..].starts_with('-');
            if boundary && best.is_none_or(|(s, _)| start > s) {
                best = Some((start, end));
            }
            from = start + 1;
        }
    }
    best.map(|(start, end)| (&stem[..start], &stem[end..]))
}

/// A tileable material import request.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialImport {
    /// The maps, under `raw/`.
    pub maps: MaterialMaps,
    /// Output prefix under `processed/`: textures are `<prefix>_<role>.ktx2`.
    pub prefix: AssetPath,
    /// Settings (no profile; `stylize`).
    pub settings: ImportSettings,
    /// License and provenance of the set.
    pub license: License,
}

/// Imports a tileable material set (ADR-0033): albedo (BC7 sRGB), normal (BC5) and ORM (BC7
/// linear) KTX2 files with full mips, at most `material_texture_size`, stylized on request. A
/// failed import writes nothing.
pub fn import_material(
    root: &ContentRoot,
    request: &MaterialImport,
    options: &ImportOptions<'_>,
) -> Result<ImportReport, ImportError> {
    let config = options.config;
    let problems = config.validate("import configuration");
    if !problems.is_empty() {
        return Err(ImportError::Invalid(problems));
    }
    let maps = &request.maps;
    check_raw(&maps.albedo)?;
    for map in maps.others() {
        check_raw(map)?;
    }
    if request.prefix.label().is_some() || !request.prefix.path().starts_with("processed/") {
        return Err(ImportError::source(
            &request.prefix,
            "the output prefix is a path under `processed/` without `#label`",
        ));
    }
    let config_input = options.config_input(root)?;
    check_request(
        &maps.albedo,
        &request.settings,
        &request.license,
        config_input.as_slice(),
    )?;
    let mut inputs = Vec::new();
    let mut load = |path: &AssetPath, input: bool| -> Result<(Vec<u8>, Rgba8Image), ImportError> {
        let bytes = root.read(path)?;
        let format = path
            .extension()
            .as_deref()
            .and_then(ImageFileFormat::from_extension)
            .filter(|format| !format.is_float())
            .ok_or_else(|| ImportError::source(path, "material maps are PNG or JPEG images"))?;
        let image = decode_rgba8(&bytes, format)
            .map_err(|error| ImportError::source(path, error.to_string()))?;
        if input {
            inputs.push(InputFile {
                path: path.clone(),
                hash: ContentHash::of(&bytes),
            });
        }
        Ok((bytes, image))
    };
    let (albedo_bytes, albedo) = load(&maps.albedo, false)?;
    // The source size (as a power of two), never upscaled, at most the material budget.
    let size = nearest_power_of_two(f64::from(albedo.width().max(albedo.height())))
        .min(config.material_texture_size);
    let linear = |image: &Rgba8Image, space: ColorSpace| image.to_linear(space).resized(size, size);
    let mut load_linear = |path: &Option<AssetPath>| -> Result<Option<LinearImage>, ImportError> {
        path.as_ref()
            .map(|path| load(path, true).map(|(_, image)| linear(&image, ColorSpace::Linear)))
            .transpose()
    };
    let normal = load_linear(&maps.normal)?;
    let roughness = load_linear(&maps.roughness)?;
    let metallic = load_linear(&maps.metallic)?;
    let occlusion = load_linear(&maps.occlusion)?;
    let orm = load_linear(&maps.orm)?;
    inputs.extend(config_input);

    let palette: Vec<[f32; 3]> = config
        .palette
        .iter()
        .map(|c| to_oklab(c.linear()))
        .collect();
    let stylize = request.settings.stylize;
    let threads = options.threads;
    let mut textures = Vec::new();

    let mut base = linear(&albedo, ColorSpace::Srgb);
    if stylize {
        stylize_albedo(&mut base, None, &config.stylize, &palette, Edge::Wrap);
    }
    textures.push((
        TextureRole::Albedo,
        encode(
            &color_levels(&base, ColorSpace::Srgb),
            BcFormat::Bc7Srgb,
            threads,
        ),
    ));
    if let Some(mut normal) = normal {
        if maps.normal_convention == NormalConvention::DirectX {
            flip_green(&mut normal);
        }
        if stylize {
            stylize_normals(&mut normal, &config.stylize);
        }
        textures.push((
            TextureRole::Normal,
            encode(&normal_levels(&normal), BcFormat::Bc5, threads),
        ));
    }
    let sources = match &orm {
        Some(packed) => OrmSources {
            occlusion: Some(packed),
            metallic_roughness: Some(packed),
            ..OrmSources::default()
        },
        None => OrmSources {
            occlusion: occlusion.as_ref(),
            roughness: roughness.as_ref(),
            metallic: metallic.as_ref(),
            ..OrmSources::default()
        },
    };
    if !sources.is_empty() {
        let packed = pack_orm(size, &sources);
        textures.push((
            TextureRole::Orm,
            encode(
                &color_levels(&packed, ColorSpace::Linear),
                BcFormat::Bc7Linear,
                threads,
            ),
        ));
    }

    let path_of = |role: TextureRole| {
        AssetPath::parse(&format!("{}_{role}.ktx2", request.prefix.path()))
            .map_err(|error| ImportError::source(&request.prefix, error.to_string()))
    };
    let primary = path_of(TextureRole::Albedo)?;
    let mut outputs = Outputs::default();
    let mut reports = Vec::new();
    for (role, texture) in &textures {
        let path = path_of(*role)?;
        let bytes = write_ktx2(texture).map_err(|error| ImportError::Ktx2 {
            path: path.to_string(),
            error,
        })?;
        outputs.add(path.clone(), bytes);
        reports.push(TextureReport {
            material: None,
            role: *role,
            path,
            size: texture.width,
            format: format!("{:?}", texture.format),
            mips: texture.mips.len(),
            texel_density: None,
        });
    }
    let meta = AssetMeta {
        source: maps.albedo.clone(),
        source_hash: ContentHash::of(&albedo_bytes),
        settings: request.settings.clone(),
        inputs,
        license: request.license.clone(),
        tools: Vec::new(),
        outputs: Vec::new(),
        textures: reports
            .iter()
            .map(|report| MaterialTexture {
                material: None,
                role: report.role,
                path: report.path.clone(),
            })
            .collect(),
    };
    let committed = commit(root, &primary, meta, outputs)?;
    let mut warnings = Vec::new();
    if maps.normal.is_none() {
        warnings.push("no normal map found next to the albedo".to_owned());
    }
    Ok(ImportReport {
        source: maps.albedo.clone(),
        manifest: committed.manifest,
        profile: None,
        budget: None,
        tools: Vec::new(),
        cleanup: None,
        lods: Vec::new(),
        textures: reports,
        collision: None,
        outputs: committed.outputs,
        removed: committed.removed,
        checks: Vec::new(),
        warnings,
        preview: None,
    })
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{MaterialMaps, NormalConvention, split_role};
    use crate::root::ContentRoot;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid")
    }

    #[test]
    fn role_tokens_split_names_of_both_sources() {
        assert_eq!(
            split_role("rock_wall_diff_1k", &["diff"]),
            Some(("rock_wall", "_1k"))
        );
        assert_eq!(
            split_role("Rock030_1K-JPG_Color", &["color"]),
            Some(("Rock030_1K-JPG", ""))
        );
        assert_eq!(split_role("colorful_rock", &["color"]), None);
        assert_eq!(
            split_role("a_col_b_col", &["col"]),
            Some(("a_col_b", "")),
            "last wins"
        );
    }

    #[test]
    fn sets_are_discovered_by_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        for name in [
            "rock_diff_1k.jpg",
            "rock_nor_dx_1k.jpg",
            "rock_rough_1k.png",
            "rock_arm_1k.jpg",
            "rock_rough_2k.png",
            "other_ao_1k.png",
        ] {
            root.write(&asset(&format!("raw/materials/{name}")), b"x")
                .expect("write");
        }
        let maps = MaterialMaps::discover(&root, &asset("raw/materials/rock_diff_1k.jpg"))
            .expect("discover");
        assert_eq!(maps.normal, Some(asset("raw/materials/rock_nor_dx_1k.jpg")));
        assert_eq!(maps.normal_convention, NormalConvention::DirectX);
        assert_eq!(
            maps.roughness,
            Some(asset("raw/materials/rock_rough_1k.png"))
        );
        assert_eq!(maps.orm, Some(asset("raw/materials/rock_arm_1k.jpg")));
        assert_eq!(maps.occlusion, None, "`other_ao` belongs to another set");
        assert_eq!(maps.others().len(), 3);
        assert_eq!(
            maps.default_prefix().expect("prefix"),
            asset("processed/materials/rock_1k")
        );
        assert!(MaterialMaps::discover(&root, &asset("raw/materials/rock_rough_1k.png")).is_err());
    }
}
