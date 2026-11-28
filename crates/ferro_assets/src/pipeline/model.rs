//! Model import, `ferro import model.glb --profile prop` (design §7, ADR-0032): the eight steps
//! from a raw glTF under `raw/` to a processed GLB with LODs, KTX2 textures, a collision file
//! and the manifest.

use std::collections::BTreeMap;

use ferro_core::AssetPath;

use crate::gltf_read::load_gltf;
use crate::gltf_write::write_glb;
use crate::hash::ContentHash;
use crate::ktx::write_ktx2;
use crate::mesh::MeshData;
use crate::meta::{AssetMeta, ImportSettings, InputFile, License};
use crate::model::{Material, Mesh, Model, Node};
use crate::pipeline::bake::{Reduced, reduce_with_blender};
use crate::pipeline::cleanup;
use crate::pipeline::collision::{self, COLLISION_SUFFIX};
use crate::pipeline::config::{Budget, CollisionKind};
use crate::pipeline::error::ImportError;
use crate::pipeline::filter::to_oklab;
use crate::pipeline::lod::build_lods;
use crate::pipeline::normalize::normalize;
use crate::pipeline::options::{ImportOptions, MeshTools};
use crate::pipeline::outputs::{load_previous, remove_stale, save_manifest, write_output};
use crate::pipeline::preview::{PreviewRequest, PreviewView, preview_path};
use crate::pipeline::report::{
    BudgetCheck, CleanupReport, CollisionReport, ImportReport, LodReport, TextureReport,
};
use crate::pipeline::source::{check_output, check_raw};
use crate::pipeline::textures::{material_textures, plan_materials};
use crate::root::ContentRoot;
use crate::uri::join_relative;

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
/// collision, textures, manifest and preview. Same source and settings, same output bytes.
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
    options.prepare_work()?;
    let budget = config.budget(profile);
    let mut warnings = Vec::new();

    // 1. Normalization.
    let (source_bytes, source_model, mut inputs) = load_source(root, &request.source)?;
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
    let collision = collision::generate(budget.collision, &lods, &config.decomposition)
        .map_err(|reason| ImportError::source(&request.source, format!("collision: {reason}")))?;

    // 4. Delighting and 7. textures.
    let base = request
        .output
        .path()
        .strip_suffix(".glb")
        .unwrap_or(request.output.path())
        .to_owned();
    let palette: Vec<[f32; 3]> = config
        .palette
        .iter()
        .map(|c| to_oklab(c.linear()))
        .collect();
    let present: Vec<Option<usize>> = lods[0].primitives.iter().map(|p| p.material).collect();
    let mut made = Vec::new();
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
        if !maps.is_empty() {
            made.push((plan, maps));
        }
    }
    let single = made.len() == 1;
    let mut textures = Vec::new();
    for (plan, maps) in made {
        let prefix = if single {
            base.clone()
        } else {
            format!(
                "{base}_m{}",
                plan.material.map_or("none".to_owned(), |i| i.to_string())
            )
        };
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

    // Write everything, then the manifest.
    let previous = load_previous(root, &request.output);
    let mut outputs = Vec::new();
    write_output(root, &request.output, &glb, &mut outputs)?;
    let mut texture_reports = Vec::new();
    for (plan, role, path, texture) in &textures {
        let bytes = write_ktx2(texture).map_err(|error| ImportError::Ktx2 {
            path: path.to_string(),
            error,
        })?;
        write_output(root, path, &bytes, &mut outputs)?;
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
            write_output(root, &path, text.as_bytes(), &mut outputs)?;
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
    if let Some(config_input) = options.config_input(root)? {
        inputs.push(config_input);
    }
    let tools = vec![options.tools.description()];
    let meta = AssetMeta {
        source: request.source.clone(),
        source_hash: ContentHash::of(&source_bytes),
        settings: request.settings.clone(),
        inputs,
        license: request.license.clone(),
        tools: tools.clone(),
        outputs: outputs.clone(),
    };
    let manifest = save_manifest(root, &request.output, &meta)?;
    let removed = remove_stale(root, previous.as_ref(), &outputs);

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
    let checks = budget_checks(&budget, &lod_reports, &texture_reports, &mut warnings);
    Ok(ImportReport {
        source: request.source.clone(),
        manifest,
        profile: Some(profile),
        budget: Some(budget),
        tools,
        cleanup: Some(reduced.cleanup),
        lods: lod_reports,
        textures: texture_reports,
        collision: Some(collision_report),
        outputs,
        removed,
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

/// The processed model: mesh `k` is LOD k (named `lod<k>`), one node with LOD0, the source
/// materials without textures (the textures are KTX2 files next to the GLB).
fn output_model(source: &Model, lods: &[Mesh], name: &str) -> Model {
    let materials = source
        .materials
        .iter()
        .map(|material| Material {
            base_color_texture: None,
            metallic_roughness_texture: None,
            normal_texture: None,
            occlusion_texture: None,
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
    checks.push(BudgetCheck {
        check: "lod count".to_owned(),
        limit: format!("{} below lod0", budget.lods.len()),
        value: (lods.len().saturating_sub(1)).to_string(),
        ok: lods.len() == budget.lods.len() + 1,
    });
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
