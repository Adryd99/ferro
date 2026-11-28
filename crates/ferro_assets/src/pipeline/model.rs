//! Model import, `ferro import model.glb --profile prop` (design §7, ADR-0032): the eight steps
//! from a raw glTF under `raw/` to a processed GLB with LODs, KTX2 textures, a collision file
//! and the manifest.

use std::collections::BTreeMap;
use std::path::Path;

use ferro_core::AssetPath;
use serde::{Deserialize, Serialize};

use crate::color::ColorSpace;
use crate::gltf_read::{load_gltf, load_gltf_file};
use crate::gltf_write::write_glb;
use crate::hash::ContentHash;
use crate::ktx::write_ktx2;
use crate::meta::{AssetMeta, ImportSettings, InputFile, License, OutputFile, manifest_path};
use crate::model::{Material, Mesh, Model, ModelImage, Node, Primitive, TextureRef, TextureSlot};
use crate::pipeline::blender::{Blender, Script};
use crate::pipeline::cleanup;
use crate::pipeline::collision::{self, COLLISION_SUFFIX};
use crate::pipeline::compress::BcFormat;
use crate::pipeline::config::{Budget, CollisionKind, ImportConfig};
use crate::pipeline::delight::delight;
use crate::pipeline::error::ImportError;
use crate::pipeline::filter::{Edge, Plane, to_oklab, uv_coverage};
use crate::pipeline::lod::build_lods;
use crate::pipeline::maps::{
    FLAT_NORMAL, OrmSources, color_levels, encode, normal_levels, pack_orm, read_raw_map,
};
use crate::pipeline::normalize::{Normalized, append, normalize};
use crate::pipeline::options::{ImportOptions, MeshTools};
use crate::pipeline::preview::{PreviewRequest, PreviewView, preview_path};
use crate::pipeline::report::{
    BudgetCheck, CleanupReport, CollisionReport, ImportReport, LodReport, TextureReport,
    TextureRole,
};
use crate::pipeline::source::{check_output, check_raw};
use crate::pipeline::stylize::{stylize_albedo, stylize_normals};
use crate::pipeline::texel::{SurfaceStats, texture_size};
use crate::raster::{LinearImage, Rgba8Image};
use crate::root::ContentRoot;
use crate::texture::TextureData;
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
        Some(blender) => reduce_with_blender(
            blender,
            &normalized,
            &source_model,
            &plans,
            &budget,
            config,
            options.work,
        )?,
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
        let primitives: Vec<&crate::mesh::MeshData> = lods[0]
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

/// What a material of LOD0 gets: source textures, size, whether it is baked.
#[derive(Debug, Clone)]
struct MaterialPlan<'a> {
    material: Option<usize>,
    base_color: Option<&'a Rgba8Image>,
    metallic_roughness: Option<&'a Rgba8Image>,
    normal: Option<&'a Rgba8Image>,
    occlusion: Option<&'a Rgba8Image>,
    emissive: Option<&'a Rgba8Image>,
    opaque: bool,
    stats: SurfaceStats,
    size: u32,
    /// The profile bakes and Blender is available.
    wants_bake: bool,
    /// Baked: wanted, and the material has UVs.
    bake: bool,
}

fn plan_materials<'a>(
    mesh: &Mesh,
    model: &'a Model,
    budget: &Budget,
    config: &ImportConfig,
    blender: bool,
) -> Vec<MaterialPlan<'a>> {
    let mut stats: BTreeMap<Option<usize>, SurfaceStats> = BTreeMap::new();
    for primitive in &mesh.primitives {
        let entry = stats.entry(primitive.material).or_default();
        *entry = entry.plus(SurfaceStats::of(&primitive.data));
    }
    stats
        .into_iter()
        .map(|(material, stats)| {
            let source = material.and_then(|i| model.materials.get(i));
            let image = |slot: TextureSlot| {
                source
                    .and_then(|m| m.texture(slot))
                    .and_then(|t: TextureRef| model.images.get(t.image))
                    .map(|image: &ModelImage| &image.image)
            };
            let base_color = image(TextureSlot::BaseColor);
            let metallic_roughness = image(TextureSlot::MetallicRoughness);
            let normal = image(TextureSlot::Normal);
            let occlusion = image(TextureSlot::Occlusion);
            let emissive = image(TextureSlot::Emissive);
            let source_edge = [base_color, metallic_roughness, normal, occlusion, emissive]
                .into_iter()
                .flatten()
                .map(|image| image.width().max(image.height()))
                .max();
            let wants_bake = blender && budget.bake;
            MaterialPlan {
                material,
                base_color,
                metallic_roughness,
                normal,
                occlusion,
                emissive,
                opaque: source.is_none_or(|m| m.alpha_mode == crate::model::AlphaMode::Opaque),
                stats,
                size: texture_size(
                    stats,
                    budget,
                    config.texel_density,
                    config.min_texture_size,
                    source_edge,
                ),
                wants_bake,
                bake: wants_bake && stats.uv_area > 0.0,
            }
        })
        .collect()
}

fn material_label(material: Option<usize>) -> String {
    material.map_or("without material".to_owned(), |i| format!("{i}"))
}

/// LOD0 and what the bake produced, per material.
struct Reduced {
    lod0: Mesh,
    cleanup: CleanupReport,
    baked: BTreeMap<Option<usize>, BakedMaps>,
}

/// Baked maps of one material, at the plan's size.
struct BakedMaps {
    normal: LinearImage,
    ao: LinearImage,
}

/// Name of a material in the Blender work files.
fn work_name(material: Option<usize>) -> String {
    material.map_or("ferro_mat_none".to_owned(), |i| format!("ferro_mat_{i}"))
}

/// The material of a Blender work-file name.
fn parse_work_name(name: Option<&str>) -> Option<Option<usize>> {
    match name {
        None | Some("ferro_mat_none") => Some(None),
        Some(name) => name.strip_prefix("ferro_mat_")?.parse().ok().map(Some),
    }
}

/// `clean.py` job (see the script's docstring).
#[derive(Debug, Serialize)]
struct CleanJob {
    input: String,
    output_blend: String,
    output_glb: String,
    merge_distance: f32,
    min_island_area: f32,
    target_triangles: Option<u32>,
    sharp_angle: f32,
}

/// `clean.py` result.
#[derive(Debug, Deserialize)]
struct CleanResult {
    triangles_in: usize,
    islands: usize,
    islands_removed: usize,
    triangles_cleaned: usize,
    triangles_out: usize,
}

/// One map of a `bake.py` job.
#[derive(Debug, Serialize)]
struct BakeMap {
    material: String,
    size: u32,
    normal: String,
    ao: String,
}

/// `bake.py` job (see the script's docstring).
#[derive(Debug, Serialize)]
struct BakeJob {
    output_glb: String,
    threads: u32,
    normal_samples: u32,
    ao_samples: u32,
    cage_extrusion: f32,
    max_ray_distance: f32,
    ao_distance: f32,
    margin: u32,
    maps: Vec<BakeMap>,
}

/// `bake.py` result.
#[derive(Debug, Deserialize)]
struct BakeResult {
    triangles: usize,
    maps: Vec<BakedEntry>,
}

/// Whether a map of the job was baked (its material still has faces).
#[derive(Debug, Deserialize)]
struct BakedEntry {
    material: String,
    baked: bool,
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn reduce_with_blender(
    blender: &Blender,
    normalized: &Normalized,
    source: &Model,
    plans: &[MaterialPlan<'_>],
    budget: &Budget,
    config: &ImportConfig,
    work: &Path,
) -> Result<Reduced, ImportError> {
    let high = work.join("high.glb");
    let glb = write_glb(&work_model(normalized, source)).map_err(|error| ImportError::Gltf {
        path: path_text(&high),
        error,
    })?;
    write_work(&high, &glb)?;
    let blend = work.join("clean.blend");
    let clean_glb = work.join("clean.glb");
    let job = CleanJob {
        input: path_text(&high),
        output_blend: path_text(&blend),
        output_glb: path_text(&clean_glb),
        merge_distance: config.cleanup.merge_distance,
        min_island_area: config.cleanup.min_island_area,
        target_triangles: budget.triangles.max.filter(|_| budget.bake),
        sharp_angle: config.cleanup.sharp_angle_degrees.to_radians(),
    };
    let clean: CleanResult = blender.run(Script::Clean, None, &job, work)?;
    let cleanup = CleanupReport {
        triangles_in: clean.triangles_in,
        islands: clean.islands,
        islands_removed: clean.islands_removed,
        triangles_cleaned: clean.triangles_cleaned,
        triangles_out: clean.triangles_out,
    };
    let baked_plans: Vec<&MaterialPlan<'_>> = plans.iter().filter(|plan| plan.bake).collect();
    if baked_plans.is_empty() {
        return Ok(Reduced {
            lod0: load_work_mesh(&clean_glb)?,
            cleanup,
            baked: BTreeMap::new(),
        });
    }

    let (min, max) = normalized.bounds;
    let diagonal = (0..3)
        .map(|i| (max[i] - min[i]) * (max[i] - min[i]))
        .sum::<f32>()
        .sqrt()
        .max(1e-3);
    let largest = baked_plans.iter().map(|plan| plan.size).max().unwrap_or(64);
    let maps: Vec<BakeMap> = baked_plans
        .iter()
        .map(|plan| {
            let name = work_name(plan.material);
            BakeMap {
                size: plan.size,
                normal: path_text(&work.join(format!("{name}_normal.f32"))),
                ao: path_text(&work.join(format!("{name}_ao.f32"))),
                material: name,
            }
        })
        .collect();
    for map in &maps {
        // A map of an earlier run must never be read in place of a missing one.
        let _ = std::fs::remove_file(&map.normal);
        let _ = std::fs::remove_file(&map.ao);
    }
    let lod0_glb = work.join("lod0.glb");
    let bake = &config.bake;
    let job = BakeJob {
        output_glb: path_text(&lod0_glb),
        threads: blender.threads(),
        normal_samples: bake.normal_samples,
        ao_samples: bake.ao_samples,
        cage_extrusion: bake.cage_extrusion * diagonal,
        max_ray_distance: bake.max_ray_distance * diagonal,
        ao_distance: bake.ao_distance * diagonal,
        margin: ((largest as f32 * bake.margin).round() as u32).max(2),
        maps,
    };
    let result: BakeResult = blender.run(Script::Bake, Some(&blend), &job, work)?;
    let lod0 = load_work_mesh(&lod0_glb)?;
    if result.triangles != lod0.triangle_count() {
        return Err(ImportError::internal(
            "bake",
            format!(
                "Blender reports {} triangles, the exported mesh has {}",
                result.triangles,
                lod0.triangle_count()
            ),
        ));
    }
    let mut baked = BTreeMap::new();
    for (plan, map) in baked_plans.iter().zip(&job.maps) {
        let done = result
            .maps
            .iter()
            .any(|entry| entry.material == map.material && entry.baked);
        if !done {
            continue;
        }
        let read = |path: &str| -> Result<LinearImage, ImportError> {
            let bytes = std::fs::read(path).map_err(|error| ImportError::Work {
                action: "read",
                path: path.into(),
                error,
            })?;
            read_raw_map(&bytes, map.size, map.size)
                .map_err(|reason| ImportError::internal("bake", format!("`{path}` {reason}")))
        };
        baked.insert(
            plan.material,
            BakedMaps {
                normal: read(&map.normal)?,
                ao: read(&map.ao)?,
            },
        );
    }
    let triangles_out = lod0.triangle_count();
    Ok(Reduced {
        lod0,
        cleanup: CleanupReport {
            triangles_out,
            ..cleanup
        },
        baked,
    })
}

/// The normalized mesh as Blender's input: materials named `ferro_mat_<i>` (same indices as
/// the source), only normal maps kept (they shape the baked normals).
fn work_model(normalized: &Normalized, source: &Model) -> Model {
    let mut images = Vec::new();
    let mut remap: BTreeMap<usize, usize> = BTreeMap::new();
    let materials = source
        .materials
        .iter()
        .enumerate()
        .map(|(index, material)| {
            let normal_texture = material.normal_texture.and_then(|texture| {
                let image = source.images.get(texture.image)?;
                let next = images.len();
                let new_index = *remap.entry(texture.image).or_insert_with(|| {
                    images.push(image.clone());
                    next
                });
                Some(TextureRef {
                    image: new_index,
                    tex_coord: texture.tex_coord,
                })
            });
            Material {
                name: Some(work_name(Some(index))),
                base_color_texture: None,
                metallic_roughness_texture: None,
                occlusion_texture: None,
                emissive_texture: None,
                normal_texture,
                ..material.clone()
            }
        })
        .collect();
    Model {
        meshes: vec![Mesh {
            name: Some("ferro_high".to_owned()),
            primitives: normalized.mesh.primitives.clone(),
        }],
        materials,
        images,
        nodes: vec![Node {
            name: Some("ferro_high".to_owned()),
            mesh: Some(0),
            ..Node::default()
        }],
        scene: vec![0],
    }
}

/// The mesh of a GLB exported by a Blender step, with materials mapped back to source indices.
fn load_work_mesh(path: &Path) -> Result<Mesh, ImportError> {
    let model = load_gltf_file(path).map_err(|error| ImportError::Gltf {
        path: path_text(path),
        error,
    })?;
    let merged = crate::pipeline::normalize::merge_instances(&model);
    let mut buckets: BTreeMap<Option<usize>, crate::mesh::MeshData> = BTreeMap::new();
    for primitive in merged.primitives {
        let name = primitive
            .material
            .and_then(|i| model.materials.get(i))
            .and_then(|m| m.name.as_deref());
        let material = parse_work_name(name).ok_or_else(|| {
            ImportError::internal(
                "blender",
                format!(
                    "unexpected material `{}` in `{}`",
                    name.unwrap_or(""),
                    path.display()
                ),
            )
        })?;
        append(buckets.entry(material).or_default(), &primitive.data);
    }
    Ok(Mesh {
        name: None,
        primitives: buckets
            .into_iter()
            .map(|(material, data)| Primitive { data, material })
            .collect(),
    })
}

/// The textures of one material, by role (ADR-0033).
fn material_textures(
    plan: &MaterialPlan<'_>,
    primitives: &[&crate::mesh::MeshData],
    baked: Option<&BakedMaps>,
    config: &ImportConfig,
    palette: &[[f32; 3]],
    stylize: bool,
    threads: usize,
) -> Vec<(TextureRole, TextureData)> {
    let size = plan.size;
    let margin = ((size as f32 * config.bake.margin).round() as usize).max(2);
    let coverage = uv_coverage(primitives, size as usize, margin);
    let source = |image: &Rgba8Image, space: ColorSpace| image.to_linear(space).resized(size, size);
    let baked = baked.map(|maps| filled(maps, &coverage));
    let occlusion = match &baked {
        Some((_, ao)) => Some(ao.clone()),
        None => plan
            .occlusion
            .map(|image| source(image, ColorSpace::Linear)),
    };
    let mut out = Vec::new();

    if let Some(image) = plan.base_color {
        let mut albedo = source(image, ColorSpace::Srgb);
        if plan.opaque {
            for pixel in albedo.pixels_mut() {
                pixel[3] = 1.0;
            }
        }
        delight(
            &mut albedo,
            occlusion.as_ref(),
            Some(&coverage),
            &config.delight,
            palette,
        );
        if stylize {
            stylize_albedo(
                &mut albedo,
                Some(&coverage),
                &config.stylize,
                palette,
                Edge::Clamp,
            );
        }
        let levels = color_levels(&albedo, ColorSpace::Srgb);
        out.push((
            TextureRole::Albedo,
            encode(&levels, BcFormat::Bc7Srgb, threads),
        ));
    }

    let normal = match &baked {
        Some((normal, _)) => Some(normal.clone()),
        None => plan.normal.map(|image| source(image, ColorSpace::Linear)),
    };
    if let Some(mut normal) = normal {
        if stylize {
            stylize_normals(&mut normal, &config.stylize);
        }
        out.push((
            TextureRole::Normal,
            encode(&normal_levels(&normal), BcFormat::Bc5, threads),
        ));
    }

    let metallic_roughness = plan
        .metallic_roughness
        .map(|image| source(image, ColorSpace::Linear));
    let orm_sources = OrmSources {
        baked_ao: None,
        occlusion: occlusion.as_ref(),
        metallic_roughness: metallic_roughness.as_ref(),
        roughness: None,
        metallic: None,
    };
    if !orm_sources.is_empty() {
        let orm = pack_orm(size, &orm_sources);
        out.push((
            TextureRole::Orm,
            encode(
                &color_levels(&orm, ColorSpace::Linear),
                BcFormat::Bc7Linear,
                threads,
            ),
        ));
    }

    if let Some(image) = plan.emissive {
        let emissive = source(image, ColorSpace::Srgb);
        out.push((
            TextureRole::Emissive,
            encode(
                &color_levels(&emissive, ColorSpace::Srgb),
                BcFormat::Bc7Srgb,
                threads,
            ),
        ));
    }
    out
}

/// Baked maps with the texels outside the UV islands (and their margin) set to neutral
/// values (flat normal, no occlusion), so mips do not bleed the bake's clear color.
fn filled(maps: &BakedMaps, coverage: &Plane) -> (LinearImage, LinearImage) {
    let mut normal = maps.normal.clone();
    let mut ao = maps.ao.clone();
    if normal.pixels().len() == coverage.values.len() {
        for (pixel, inside) in normal.pixels_mut().iter_mut().zip(&coverage.values) {
            if *inside <= 0.0 {
                *pixel = FLAT_NORMAL;
            }
        }
    }
    if ao.pixels().len() == coverage.values.len() {
        for (pixel, inside) in ao.pixels_mut().iter_mut().zip(&coverage.values) {
            if *inside <= 0.0 {
                *pixel = [1.0; 4];
            }
        }
    }
    (normal, ao)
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

fn write_work(path: &Path, bytes: &[u8]) -> Result<(), ImportError> {
    std::fs::write(path, bytes).map_err(|error| ImportError::Work {
        action: "write",
        path: path.to_path_buf(),
        error,
    })
}

/// Writes one output and records its hash.
pub(crate) fn write_output(
    root: &ContentRoot,
    path: &AssetPath,
    bytes: &[u8],
    outputs: &mut Vec<OutputFile>,
) -> Result<(), ImportError> {
    root.write(path, bytes)?;
    outputs.push(OutputFile {
        path: path.clone(),
        hash: ContentHash::of(bytes),
    });
    Ok(())
}

/// The manifest of a previous import with the same primary output, if any.
pub(crate) fn load_previous(root: &ContentRoot, primary: &AssetPath) -> Option<AssetMeta> {
    AssetMeta::load(root, &manifest_path(primary)).ok()
}

/// Validates and writes the manifest next to `primary`; returns its path.
pub(crate) fn save_manifest(
    root: &ContentRoot,
    primary: &AssetPath,
    meta: &AssetMeta,
) -> Result<AssetPath, ImportError> {
    let path = manifest_path(primary);
    let problems: Vec<_> = meta
        .validate(path.path())
        .into_iter()
        .filter(ferro_core::Diagnostic::is_error)
        .collect();
    if !problems.is_empty() {
        return Err(ImportError::Invalid(problems));
    }
    meta.save(root, &path)?;
    Ok(path)
}

/// Deletes the outputs of `previous` that the new import did not write (only under
/// `processed/`); returns them.
pub(crate) fn remove_stale(
    root: &ContentRoot,
    previous: Option<&AssetMeta>,
    outputs: &[OutputFile],
) -> Vec<AssetPath> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for old in &previous.outputs {
        let kept = outputs.iter().any(|output| output.path == old.path);
        if !kept
            && old.path.path().starts_with("processed/")
            && std::fs::remove_file(root.resolve(&old.path)).is_ok()
        {
            removed.push(old.path.clone());
        }
    }
    removed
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

#[cfg(test)]
mod tests {
    use super::{parse_work_name, work_name};

    #[test]
    fn work_names_round_trip() {
        for material in [None, Some(0), Some(12)] {
            assert_eq!(parse_work_name(Some(&work_name(material))), Some(material));
        }
        assert_eq!(parse_work_name(None), Some(None));
        assert_eq!(parse_work_name(Some("Material.001")), None);
    }
}
