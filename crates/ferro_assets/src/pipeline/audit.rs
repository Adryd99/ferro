//! What `ferro validate` checks on an import manifest (ADR-0031, ADR-0131): its text and
//! structure, the files it lists (hashes) and the budget of its profile under the current import
//! configuration, every problem placed at its field in the manifest.

use ferro_core::{AssetPath, Diagnostic, RonSlice};

use crate::gltf_read::load_gltf;
use crate::ktx::read_ktx2;
use crate::meta::{AssetMeta, ImportProfile, TextureRole};
use crate::pipeline::budget::{lod_warnings, texture_check, triangle_check};
use crate::pipeline::config::ImportConfig;
use crate::pipeline::report::BudgetCheck;
use crate::root::ContentRoot;

/// Every problem of the manifest `manifest`, whose text is `text`: parse errors, its structure
/// ([`AssetMeta::validate`]), the files it lists ([`AssetMeta::verify`]: missing or changed
/// outputs are errors, a changed source or input a warning) and, with a configuration, the
/// budget of its profile ([`budget_problems`]). Each diagnostic without a position is placed at
/// its field in the manifest.
pub fn audit_manifest(
    root: &ContentRoot,
    manifest: &AssetPath,
    text: &str,
    config: Option<&ImportConfig>,
) -> Vec<Diagnostic> {
    let file = manifest.path();
    let meta = match AssetMeta::from_ron(text, file) {
        Ok(meta) => meta,
        Err(error) => return vec![error],
    };
    let mut found = meta.validate(file);
    found.extend(meta.verify(root, file));
    if let Some(config) = config {
        found.extend(budget_problems(root, &meta, config, file));
    }
    let document = RonSlice::document(file, text);
    found
        .into_iter()
        .map(|diagnostic| match diagnostic.field.clone() {
            Some(field) if diagnostic.line.is_none() => document.place(diagnostic, &field),
            _ => diagnostic,
        })
        .collect()
}

/// The budget problems of the files of `meta` (the manifest `file`) under `config`
/// (ADR-0032, ADR-0033): for a model (a manifest with a profile), LOD0 of the processed GLB over
/// the maximum of triangles and every texture over the profile's size are errors, LOD0 below the
/// minimum and LODs that did not simplify are warnings; the textures of a tileable material (no
/// profile) over `material_texture_size` are errors; HDRIs have no budget. Files that are
/// missing are left to [`AssetMeta::verify`].
pub fn budget_problems(
    root: &ContentRoot,
    meta: &AssetMeta,
    config: &ImportConfig,
    file: &str,
) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    let textures = texture_sizes(root, meta, file, &mut found);
    match meta.settings.profile {
        Some(profile) => {
            let budget = config.budget(profile);
            found.extend(model_triangles(root, meta, config, profile, file));
            for (index, path, size) in &textures {
                let check = texture_check(path, *size, budget.texture_size);
                if !check.ok {
                    found.push(over_budget(
                        file,
                        &format!("textures[{index}].path"),
                        path,
                        &format!("profile `{profile}`"),
                        &check,
                        &format!("profiles.{profile}.texture_size"),
                        "px",
                    ));
                }
            }
        }
        None => {
            for (index, path, size) in &textures {
                let check = texture_check(path, *size, config.material_texture_size);
                if !check.ok {
                    found.push(over_budget(
                        file,
                        &format!("textures[{index}].path"),
                        path,
                        "tileable materials",
                        &check,
                        "material_texture_size",
                        "px",
                    ));
                }
            }
        }
    }
    found
}

/// The size (largest side) of every material texture of `meta` that can be read, with its index
/// in `textures`; an unreadable KTX2 is an error in `found`. HDRIs are left out (no budget).
fn texture_sizes<'m>(
    root: &ContentRoot,
    meta: &'m AssetMeta,
    file: &str,
    found: &mut Vec<Diagnostic>,
) -> Vec<(usize, &'m AssetPath, u32)> {
    let mut sizes = Vec::new();
    for (index, texture) in meta.textures.iter().enumerate() {
        if texture.role == TextureRole::Environment {
            continue;
        }
        let Ok(bytes) = root.read(&texture.path) else {
            continue;
        };
        match read_ktx2(&bytes) {
            Ok(data) => sizes.push((index, &texture.path, data.width.max(data.height))),
            Err(error) => found.push(
                Diagnostic::error(format!(
                    "`{}` cannot be read as a KTX2 texture: {error}",
                    texture.path
                ))
                .in_file(file)
                .field(format!("textures[{index}].path")),
            ),
        }
    }
    sizes
}

/// The triangle checks of the processed GLB of a model: the first `.glb` output, whose mesh `k`
/// is LOD `k` (ADR-0032).
fn model_triangles(
    root: &ContentRoot,
    meta: &AssetMeta,
    config: &ImportConfig,
    profile: ImportProfile,
    file: &str,
) -> Vec<Diagnostic> {
    let Some((index, glb)) = meta
        .outputs
        .iter()
        .enumerate()
        .find(|(_, output)| output.path.extension().as_deref() == Some("glb"))
    else {
        return vec![
            Diagnostic::error(format!(
                "the manifest of a model (profile `{profile}`) lists no processed `.glb`"
            ))
            .in_file(file)
            .field("outputs")
            .expected("the processed GLB among the outputs")
            .found("no `.glb` output"),
        ];
    };
    let field = format!("outputs[{index}]");
    let Ok(bytes) = root.read(&glb.path) else {
        return Vec::new();
    };
    let model = match load_gltf(&bytes, &mut |uri| {
        Err(format!(
            "processed models have no external files, found `{uri}`"
        ))
    }) {
        Ok(model) => model,
        Err(error) => {
            return vec![
                Diagnostic::error(format!(
                    "`{}` cannot be read as a glTF model: {error}",
                    glb.path
                ))
                .in_file(file)
                .field(format!("{field}.path")),
            ];
        }
    };
    let triangles: Vec<usize> = model
        .meshes
        .iter()
        .map(|mesh| mesh.triangle_count())
        .collect();
    let budget = config.budget(profile);
    let mut found = Vec::new();
    if let Some(check) = triangle_check(&budget, triangles.first().copied().unwrap_or(0))
        && !check.ok
    {
        found.push(over_budget(
            file,
            &field,
            &glb.path,
            &format!("profile `{profile}`"),
            &check,
            &format!("profiles.{profile}.triangles.max"),
            "triangles in LOD0",
        ));
    }
    for warning in lod_warnings(&budget, &triangles) {
        found.push(
            Diagnostic::warning(format!("`{}`: {warning}", glb.path))
                .in_file(file)
                .field(field.clone()),
        );
    }
    found
}

/// The error of a failed budget `check` of `asset`, at `field` of the manifest `file`: what is
/// over which budget (`of`), by how much, the setting that sets it and what to do.
fn over_budget(
    file: &str,
    field: &str,
    asset: &AssetPath,
    of: &str,
    check: &BudgetCheck,
    setting: &str,
    unit: &str,
) -> Diagnostic {
    let limit = check.limit.trim_start_matches("<= ");
    Diagnostic::error(format!(
        "`{asset}` is over the budget of {of}: {} {unit}, at most {limit} (`{setting}`); run \
         `ferro import` again with the current budget, or change `{setting}` in `import.ron`",
        check.value
    ))
    .in_file(file)
    .field(field)
    .expected(format!("at most {limit} {unit}"))
    .found(format!("{} {unit}", check.value))
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::audit_manifest;
    use crate::hash::ContentHash;
    use crate::meta::{AssetMeta, ImportSettings, License, MaterialTexture, OutputFile};
    use crate::meta::{ImportProfile, TextureRole};
    use crate::pipeline::config::{ImportConfig, TriangleBudget};
    use crate::root::ContentRoot;
    use crate::texture::{TextureData, TextureFormat};

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid")
    }

    /// A KTX2 texture of `size` x `size` (RGBA8, one level).
    fn ktx2(size: u32) -> Vec<u8> {
        let side = usize::try_from(size).expect("small");
        let texture = TextureData {
            width: size,
            height: size,
            layers: 1,
            cube: false,
            format: TextureFormat::Rgba8Unorm,
            mips: vec![vec![128; side * side * 4]],
        };
        crate::ktx::write_ktx2(&texture).expect("ktx2")
    }

    /// A processed model of a quad (2 triangles) with a 64 px albedo, and its manifest text.
    fn imported(root: &ContentRoot, profile: Option<ImportProfile>) -> (AssetPath, String) {
        let source = asset("raw/props/quad.glb");
        root.write(&source, b"raw").expect("write");
        let glb = asset("processed/props/quad.glb");
        let mut model = crate::model::Model::default();
        let mut data = crate::geometry::tests::quad();
        data.generate_tangents().expect("tangents");
        model.meshes.push(crate::model::Mesh {
            name: Some("lod0".to_owned()),
            primitives: vec![crate::model::Primitive {
                data,
                material: None,
            }],
        });
        let glb_bytes = crate::gltf_write::write_glb(&model).expect("glb");
        root.write(&glb, &glb_bytes).expect("write");
        let albedo = asset("processed/props/quad_albedo.ktx2");
        let albedo_bytes = ktx2(64);
        root.write(&albedo, &albedo_bytes).expect("write");
        let meta = AssetMeta {
            source,
            source_hash: ContentHash::of(b"raw"),
            settings: ImportSettings {
                profile,
                height: None,
                stylize: false,
            },
            inputs: Vec::new(),
            license: License {
                name: "CC0-1.0".to_owned(),
                author: "Ferro tests".to_owned(),
                source: "generated".to_owned(),
                url: None,
            },
            tools: Vec::new(),
            outputs: vec![
                OutputFile {
                    path: glb.clone(),
                    hash: ContentHash::of(&glb_bytes),
                },
                OutputFile {
                    path: albedo.clone(),
                    hash: ContentHash::of(&albedo_bytes),
                },
            ],
            textures: vec![MaterialTexture {
                material: None,
                role: TextureRole::Albedo,
                path: albedo,
            }],
        };
        let manifest = asset("processed/props/quad.glb.meta.ron");
        let text = meta.to_ron().expect("ron");
        root.write(&manifest, text.as_bytes()).expect("write");
        (manifest, text)
    }

    #[test]
    fn a_manifest_within_budget_has_only_the_warnings_of_its_lods() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let (manifest, text) = imported(&root, Some(ImportProfile::Prop));
        let found = audit_manifest(&root, &manifest, &text, Some(&ImportConfig::default()));
        // Two triangles are below the minimum of a prop (500): a warning at the GLB's entry.
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(!found[0].is_error());
        assert_eq!(found[0].field.as_deref(), Some("outputs[0]"));
        assert!(found[0].line.is_some(), "placed in the manifest");
        assert!(
            found[0]
                .message
                .contains("below the profile's minimum of 500")
        );
        assert_eq!(
            audit_manifest(&root, &manifest, &text, None),
            vec![],
            "no budget without a configuration"
        );
    }

    #[test]
    fn over_budget_assets_are_errors_with_the_numbers() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let (manifest, text) = imported(&root, Some(ImportProfile::Prop));
        let mut config = ImportConfig {
            min_texture_size: 16,
            ..ImportConfig::default()
        };
        config.profiles.prop.triangles = Some(TriangleBudget {
            min: 1,
            max: Some(1),
        });
        config.profiles.prop.texture_size = Some(32);
        let found = audit_manifest(&root, &manifest, &text, Some(&config));
        let summary: Vec<(bool, Option<&str>, Option<&str>)> = found
            .iter()
            .map(|d| (d.is_error(), d.field.as_deref(), d.found.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (true, Some("outputs[0]"), Some("2 triangles in LOD0")),
                (true, Some("textures[0].path"), Some("64 px")),
            ],
            "{found:?}"
        );
        assert!(
            found[0].message.starts_with(
                "`processed/props/quad.glb` is over the budget of profile `prop`: 2 triangles \
                 in LOD0, at most 1 (`profiles.prop.triangles.max`)"
            ),
            "{}",
            found[0]
        );
        assert_eq!(found[1].expected.as_deref(), Some("at most 32 px"));
        assert!(found.iter().all(|d| d.line.is_some()), "{found:?}");

        // A tileable material (no profile) has the budget of `material_texture_size`.
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let (manifest, text) = imported(&root, None);
        config.material_texture_size = 32;
        let found = audit_manifest(&root, &manifest, &text, Some(&config));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].message.contains("tileable materials"),
            "{}",
            found[0]
        );
    }

    #[test]
    fn broken_files_are_errors_in_the_manifest() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let (manifest, text) = imported(&root, Some(ImportProfile::Prop));
        root.write(&asset("processed/props/quad.glb"), b"not a model")
            .expect("write");
        let found = audit_manifest(&root, &manifest, &text, Some(&ImportConfig::default()));
        let fields: Vec<Option<&str>> = found.iter().map(|d| d.field.as_deref()).collect();
        assert_eq!(
            fields,
            [Some("outputs[0].hash"), Some("outputs[0].path")],
            "{found:?}"
        );
        assert!(found.iter().all(|d| d.is_error() && d.line.is_some()));
        // A parse error is the only problem, with its position and field.
        let typo = text.replace("source_hash", "source_hsh");
        let found = audit_manifest(&root, &manifest, &typo, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].field.as_deref(), Some("source_hsh"));
        assert!(
            found[0].message.contains("did you mean `source_hash`?"),
            "{}",
            found[0]
        );
    }
}
