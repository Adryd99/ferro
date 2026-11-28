//! Model import, `ferro import model.glb --profile prop` (design §7, ADR-0032): the eight steps
//! from a raw glTF under `raw/` to a processed GLB with LODs, KTX2 textures, a collision file
//! and the manifest. The request is checked before any work and nothing is written until the
//! whole import has succeeded.

use std::collections::BTreeMap;

use ferro_core::{AssetPath, Diagnostic};

use crate::gltf_read::load_gltf;
use crate::gltf_write::write_glb;
use crate::hash::ContentHash;
use crate::ktx::write_ktx2;
use crate::mesh::MeshData;
use crate::meta::{AssetMeta, ImportProfile, ImportSettings, InputFile, License, MaterialTexture};
use crate::model::{Material, Mesh, Model, Node};
use crate::pipeline::bake::{Reduced, reduce_with_blender};
use crate::pipeline::cleanup;
use crate::pipeline::collision::{self, COLLISION_SUFFIX, CollisionError};
use crate::pipeline::config::{Budget, CollisionKind};
use crate::pipeline::error::ImportError;
use crate::pipeline::filter::to_oklab;
use crate::pipeline::lod::build_lods;
use crate::pipeline::normalize::normalize;
use crate::pipeline::options::{ImportOptions, MeshTools};
use crate::pipeline::outputs::{Outputs, check_request, commit};
use crate::pipeline::preview::{PreviewRequest, PreviewView, preview_path};
use crate::pipeline::report::{
    BudgetCheck, CleanupReport, CollisionReport, ImportReport, LodReport, TextureReport,
};
use crate::pipeline::source::{check_output, check_raw, output_base};
use crate::pipeline::textures::{material_textures, plan_materials};
use crate::root::ContentRoot;
use crate::uri::join_relative;

/// How far above its target a LOD may stay before the report warns (seams and open borders
/// stop the simplifier early).
const LOD_SLACK: f64 = 1.2;

/// A model import request.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelImport {
    /// The raw glTF or GLB under `raw/`.
    pub source: AssetPath,
    /// The processed GLB to write under `processed/`; textures, collision and manifest go next
    /// to it.
    pub output: AssetPath,
    /// Profile (required), height and stylization.
    pub settings: ImportSettings,
    /// License and provenance of the source.
    pub license: License,
}

/// Imports a model (ADR-0032): normalization, cleanup and decimation, bake, delighting, LODs,
/// collision, textures, manifest and preview. Same source and settings, same output bytes. A
/// failed import writes nothing.
pub fn import_model(
    root: &ContentRoot,
    request: &ModelImport,
    options: &ImportOptions<'_>,
) -> Result<ImportReport, ImportError> {
    let profile = request.settings.profile.ok_or_else(|| {
        ImportError::source(
            &request.source,
            "a model import needs a profile (hero_weapon, character, prop, prop_large or \
             architecture)",
        )
    })?;
    check_raw(&request.source)?;
    check_output(&request.output, "glb")?;
    let extension = request.source.extension().unwrap_or_default();
    if extension != "glb" && extension != "gltf" {
        return Err(ImportError::source(
            &request.source,
            format!("models are imported from `glb` or `gltf` files, not `{extension}`"),
        ));
    }
    let config = options.config;
    let problems = config.validate("import configuration");
    if !problems.is_empty() {
        return Err(ImportError::Invalid(problems));
    }
    // The request and the configuration file before any work (the bake takes minutes).
    let config_input = options.config_input(root)?;
    check_request(
        &request.source,
        &request.settings,
        &request.license,
        config_input.as_slice(),
    )?;
    options.prepare_work()?;
    let budget = config.budget(profile);
    let mut warnings = Vec::new();

    // 1. Normalization.
    let (source_bytes, source_model, mut inputs) = load_source(root, &request.source)?;
    let ignored = &source_model.ignored;
    if !ignored.is_empty() {
        let animated = ignored.skins > 0 || ignored.animations > 0 || ignored.morph_targets > 0;
        warnings.push(format!(
            "the import drops what Ferro does not load yet: {}{} (ADR-0032)",
            ignored.describe().join(", "),
            if animated {
                "; the processed model is static"
            } else {
                ""
            }
        ));
    }
    let height = request.settings.height.or(budget.height);
    let normalized = normalize(&source_model, height)
        .map_err(|error| ImportError::source(&request.source, error.to_string()))?;

    // Texture plans from the normalized mesh (areas barely change with decimation).
    let blender = match options.tools {
        MeshTools::Blender(blender) => Some(blender),
        MeshTools::Builtin => None,
    };
    let plans = plan_materials(
        &normalized.mesh,
        &source_model,
        &budget,
        config,
        blender.is_some(),
    );
    for plan in plans.iter().filter(|plan| plan.wants_bake && !plan.bake) {
        warnings.push(format!(
            "material {} has no UV map: no normal or AO bake",
            material_label(plan.material)
        ));
    }

    // 2-3. Cleanup, decimation and bake.
    let reduced = match blender {
        Some(blender) => {
            let bakes: Vec<(Option<usize>, u32)> = plans
                .iter()
                .filter(|plan| plan.bake)
                .map(|plan| (plan.material, plan.size))
                .collect();
            reduce_with_blender(
                blender,
                &normalized,
                &source_model,
                &bakes,
                &budget,
                config,
                options.work,
            )?
        }
        None => {
            let target = budget
                .triangles
                .max
                .filter(|_| budget.bake)
                .map(|max| max as usize);
            let (lod0, stats) =
                cleanup::reduce(&normalized.mesh, config.cleanup.min_island_area, target);
            if budget.bake {
                warnings.push(
                    "builtin tools: no normal or AO bake; the source's maps are reused".to_owned(),
                );
            }
            Reduced {
                lod0,
                cleanup: CleanupReport {
                    triangles_in: stats.triangles_in,
                    islands: stats.islands,
                    islands_removed: stats.islands_removed,
                    triangles_cleaned: stats.triangles_cleaned,
                    triangles_out: stats.triangles_out,
                },
                baked: BTreeMap::new(),
            }
        }
    };
    let lod0 = reduced.lod0;
    if lod0.triangle_count() == 0 {
        return Err(ImportError::source(
            &request.source,
            "nothing is left after cleanup (every piece was below the minimum island area)",
        ));
    }

    // 5. LODs, 6. collision.
    let coarser = build_lods(&lod0, &budget.lods);
    let mut lods = vec![lod0];
    lods.extend(coarser);
    let collision =
        collision::generate(budget.collision, &lods, &config.decomposition).map_err(|error| {
            match error {
                CollisionError::Flat => ImportError::Invalid(vec![flat_collision(
                    &request.source,
                    profile,
                    budget.collision,
                )]),
                CollisionError::Empty => {
                    ImportError::source(&request.source, format!("collision: {error}"))
                }
                CollisionError::Hull(message) => ImportError::internal("collision", message),
            }
        })?;

    // 4. Delighting and 7. textures.
    let base = output_base(&request.output);
    let palette: Vec<[f32; 3]> = config
        .palette
        .iter()
        .map(|c| to_oklab(c.linear()))
        .collect();
    let present: Vec<Option<usize>> = lods[0].primitives.iter().map(|p| p.material).collect();
    let mut textures = Vec::new();
    for plan in plans.iter().filter(|plan| present.contains(&plan.material)) {
        let primitives: Vec<&MeshData> = lods[0]
            .primitives
            .iter()
            .filter(|p| p.material == plan.material)
            .map(|p| &p.data)
            .collect();
        let maps = material_textures(
            plan,
            &primitives,
            reduced.baked.get(&plan.material),
            config,
            &palette,
            request.settings.stylize,
            options.threads,
        );
        let prefix = texture_prefix(&base, plan.material, source_model.materials.len());
        for (role, texture) in maps {
            let path = asset(&format!("{prefix}_{role}.ktx2"))?;
            textures.push((plan, role, path, texture));
        }
    }

    // The processed GLB: LOD meshes, source materials without textures, one node.
    let name = base.rsplit('/').next().unwrap_or(&base).to_owned();
    let glb = write_glb(&output_model(&source_model, &lods, &name)).map_err(|error| {
        ImportError::Gltf {
            path: request.output.to_string(),
            error,
        }
    })?;

    // Every output in memory, then one commit: validated manifest, files, manifest last.
    let mut outputs = Outputs::default();
    outputs.add(request.output.clone(), glb);
    let mut texture_reports = Vec::new();
    for (plan, role, path, texture) in &textures {
        let bytes = write_ktx2(texture).map_err(|error| ImportError::Ktx2 {
            path: path.to_string(),
            error,
        })?;
        outputs.add(path.clone(), bytes);
        texture_reports.push(TextureReport {
            material: plan.material,
            role: *role,
            path: path.clone(),
            size: texture.width,
            format: format!("{:?}", texture.format),
            mips: texture.mips.len(),
            texel_density: plan.stats.texel_density(texture.width),
        });
    }
    let collision_report = match &collision {
        Some(asset) => {
            let path = AssetPath::parse(&format!("{base}{COLLISION_SUFFIX}"))
                .map_err(|error| ImportError::internal("collision", error.to_string()))?;
            let text = asset
                .to_ron()
                .map_err(|diagnostic| ImportError::internal("collision", diagnostic.message))?;
            outputs.add(path.clone(), text.into_bytes());
            CollisionReport {
                kind: budget.collision,
                path: Some(path),
                shapes: asset.shapes.len(),
                points: asset.point_count(),
            }
        }
        None => CollisionReport {
            kind: budget.collision,
            path: None,
            shapes: 0,
            points: 0,
        },
    };
    inputs.extend(config_input);
    let tools = vec![options.tools.description()];
    let meta = AssetMeta {
        source: request.source.clone(),
        source_hash: ContentHash::of(&source_bytes),
        settings: request.settings.clone(),
        inputs,
        license: request.license.clone(),
        tools: tools.clone(),
        outputs: Vec::new(),
        textures: texture_reports
            .iter()
            .map(|texture| MaterialTexture {
                material: texture.material,
                role: texture.role,
                path: texture.path.clone(),
            })
            .collect(),
    };
    let committed = commit(root, &request.output, meta, outputs)?;

    // 8. Preview.
    let preview = render_preview(
        root,
        options,
        &request.output,
        &texture_reports,
        &mut warnings,
    );

    let lod_reports: Vec<LodReport> = lods
        .iter()
        .enumerate()
        .map(|(level, mesh)| LodReport {
            mesh: format!("lod{level}"),
            triangles: mesh.triangle_count(),
            vertices: mesh.primitives.iter().map(|p| p.data.vertex_count()).sum(),
        })
        .collect();
    let triangles: Vec<usize> = lod_reports.iter().map(|lod| lod.triangles).collect();
    warnings.extend(lod_warnings(&budget.lods, &triangles));
    let checks = budget_checks(&budget, &lod_reports, &texture_reports, &mut warnings);
    Ok(ImportReport {
        source: request.source.clone(),
        manifest: committed.manifest,
        profile: Some(profile),
        budget: Some(budget),
        tools,
        cleanup: Some(reduced.cleanup),
        lods: lod_reports,
        textures: texture_reports,
        collision: Some(collision_report),
        outputs: committed.outputs,
        removed: committed.removed,
        checks,
        warnings,
        preview,
    })
}

/// The source bytes, the loaded model, and the external files it read (as manifest inputs).
fn load_source(
    root: &ContentRoot,
    source: &AssetPath,
) -> Result<(Vec<u8>, Model, Vec<InputFile>), ImportError> {
    let bytes = root.read(source)?;
    let mut inputs: Vec<InputFile> = Vec::new();
    let model = load_gltf(&bytes, &mut |relative| {
        let path = join_relative(source, relative)?;
        let data = root.read(&path).map_err(|error| error.to_string())?;
        if !inputs.iter().any(|input| input.path == path) {
            inputs.push(InputFile {
                path,
                hash: ContentHash::of(&data),
            });
        }
        Ok(data)
    })
    .map_err(|error| ImportError::Gltf {
        path: source.to_string(),
        error,
    })?;
    inputs.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((bytes, model, inputs))
}

fn material_label(material: Option<usize>) -> String {
    material.map_or("without material".to_owned(), |i| format!("{i}"))
}

/// The file prefix of a material's textures (ADR-0032): `<base>` when the processed GLB has a
/// single material, `<base>_m<i>` when it has several, `<base>_mnone` for primitives without
/// a material. It depends only on the material and on the GLB's material count, so giving
/// another material textures later never renames these files.
fn texture_prefix(base: &str, material: Option<usize>, materials: usize) -> String {
    match material {
        Some(_) if materials <= 1 => base.to_owned(),
        Some(index) => format!("{base}_m{index}"),
        None => format!("{base}_mnone"),
    }
}

/// The diagnostic of a mesh too flat for its profile's convex collision (ADR-0034).
fn flat_collision(source: &AssetPath, profile: ImportProfile, kind: CollisionKind) -> Diagnostic {
    let name = profile.name();
    Diagnostic::error(format!(
        "the mesh is flat, and collision `{}` of profile `{name}` needs volume; set \
         `profiles.{name}.collision` to `tri_mesh` or `none` in the import configuration \
         (`content/import.ron`), or import with another profile",
        kind.name()
    ))
    .in_file(source.path())
    .field(format!("profiles.{name}.collision"))
    .expected("`tri_mesh` or `none` for a flat mesh")
    .found(format!("`{}`", kind.name()))
}

/// The processed model: mesh `k` is LOD k (named `lod<k>`), one node with LOD0, the source
/// materials without textures (the textures are KTX2 files next to the GLB). The normal scale
/// and occlusion strength are in the maps already (ADR-0033), so they are 1 here.
fn output_model(source: &Model, lods: &[Mesh], name: &str) -> Model {
    let materials = source
        .materials
        .iter()
        .map(|material| Material {
            base_color_texture: None,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            emissive_texture: None,
            ..material.clone()
        })
        .collect();
    Model {
        meshes: lods
            .iter()
            .enumerate()
            .map(|(level, mesh)| Mesh {
                name: Some(format!("lod{level}")),
                primitives: mesh.primitives.clone(),
            })
            .collect(),
        materials,
        images: Vec::new(),
        nodes: vec![Node {
            name: Some(name.to_owned()),
            mesh: Some(0),
            ..Node::default()
        }],
        scene: vec![0],
        ..Model::default()
    }
}

fn asset(text: &str) -> Result<AssetPath, ImportError> {
    AssetPath::parse(text).map_err(|error| ImportError::internal("output path", error.to_string()))
}

fn render_preview(
    root: &ContentRoot,
    options: &ImportOptions<'_>,
    output: &AssetPath,
    textures: &[TextureReport],
    warnings: &mut Vec<String>,
) -> Option<AssetPath> {
    let Some(renderer) = options.preview else {
        warnings.push("no preview renderer: the contact sheet was not produced".to_owned());
        return None;
    };
    let path = preview_path(output)?;
    let request = PreviewRequest {
        model: output.clone(),
        textures: textures
            .iter()
            .map(|t| (t.material, t.role, t.path.clone()))
            .collect(),
        views: PreviewView::ALL.to_vec(),
        output: path.clone(),
    };
    match renderer
        .render(root, &request)
        .and_then(|png| root.write(&path, &png).map_err(|error| error.to_string()))
    {
        Ok(()) => Some(path),
        Err(reason) => {
            warnings.push(format!("the contact sheet could not be rendered: {reason}"));
            None
        }
    }
}

/// Warnings for LODs that did not simplify (no fewer triangles than the level before) or that
/// stayed well above their fraction of LOD0; `triangles` starts with LOD0.
fn lod_warnings(fractions: &[f32], triangles: &[usize]) -> Vec<String> {
    let Some(&lod0) = triangles.first() else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (level, (window, &fraction)) in triangles.windows(2).zip(fractions).enumerate() {
        let level = level + 1;
        let [previous, count] = [window[0], window[1]];
        let target = (lod0 as f64 * f64::from(fraction)).round() as usize;
        // Rounded to a tenth of a percent: `0.1f32` reads as 10, not 10.000000149.
        let percent = (f64::from(fraction) * 1000.0).round() / 10.0;
        if count >= previous {
            warnings.push(format!(
                "LOD{level} has {count} triangles, no fewer than LOD{}: UV seams or open borders \
                 stop the simplifier; drop the level from the profile's `lods` or rework the UVs",
                level - 1
            ));
        } else if count as f64 > LOD_SLACK * target as f64 {
            warnings.push(format!(
                "LOD{level} has {count} triangles, above its target of {target} ({percent}% of \
                 LOD0): UV seams or open borders stop the simplifier"
            ));
        }
    }
    warnings
}

fn budget_checks(
    budget: &Budget,
    lods: &[LodReport],
    textures: &[TextureReport],
    warnings: &mut Vec<String>,
) -> Vec<BudgetCheck> {
    let mut checks = Vec::new();
    let triangles = lods.first().map_or(0, |lod| lod.triangles);
    if let Some(max) = budget.triangles.max {
        checks.push(BudgetCheck {
            check: "lod0 triangles".to_owned(),
            limit: format!("<= {max}"),
            value: triangles.to_string(),
            ok: triangles <= max as usize,
        });
    }
    if triangles < budget.triangles.min as usize {
        warnings.push(format!(
            "LOD0 has {triangles} triangles, below the profile's minimum of {}: check that \
             the model keeps enough detail",
            budget.triangles.min
        ));
    }
    for texture in textures {
        checks.push(BudgetCheck {
            check: format!("texture size of `{}`", texture.path),
            limit: format!("<= {}", budget.texture_size),
            value: texture.size.to_string(),
            ok: texture.size <= budget.texture_size,
        });
    }
    if budget.collision == CollisionKind::PrefabHitboxes {
        warnings.push("collision: write the hitboxes in the prefab (ADR-0007)".to_owned());
    }
    checks
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{flat_collision, lod_warnings, texture_prefix};
    use crate::meta::ImportProfile;
    use crate::pipeline::config::CollisionKind;

    #[test]
    fn texture_names_depend_on_the_material_and_the_material_count() {
        let base = "processed/props/crate";
        assert_eq!(texture_prefix(base, Some(0), 1), base);
        assert_eq!(texture_prefix(base, Some(0), 2), "processed/props/crate_m0");
        assert_eq!(texture_prefix(base, Some(3), 4), "processed/props/crate_m3");
        assert_eq!(texture_prefix(base, None, 1), "processed/props/crate_mnone");
        assert_eq!(texture_prefix(base, None, 0), "processed/props/crate_mnone");
    }

    #[test]
    fn lods_short_of_their_target_are_reported() {
        let fractions = [0.5, 0.25, 0.1];
        assert!(lod_warnings(&fractions, &[1000, 500, 250, 100]).is_empty());
        assert!(
            lod_warnings(&fractions, &[1000, 500, 250, 119]).is_empty(),
            "within 20% of the target"
        );
        let warnings = lod_warnings(&fractions, &[1000, 500, 250, 150]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("LOD3 has 150 triangles, above its target of 100 (10% of"),
            "{warnings:?}"
        );
        let warnings = lod_warnings(&fractions, &[1000, 500, 250, 250]);
        assert!(warnings[0].contains("no fewer than LOD2"), "{warnings:?}");
        assert!(lod_warnings(&[], &[12]).is_empty());
        assert!(lod_warnings(&fractions, &[]).is_empty());
    }

    #[test]
    fn flat_meshes_name_the_setting_to_change() {
        let source = AssetPath::parse("raw/props/poster.glb").expect("valid");
        let diagnostic = flat_collision(&source, ImportProfile::Prop, CollisionKind::ConvexHull);
        assert_eq!(diagnostic.file.as_deref(), Some("raw/props/poster.glb"));
        assert_eq!(diagnostic.field.as_deref(), Some("profiles.prop.collision"));
        assert_eq!(diagnostic.found.as_deref(), Some("`convex_hull`"));
        assert!(
            diagnostic.message.contains("`tri_mesh` or `none`"),
            "{diagnostic}"
        );
    }
}
