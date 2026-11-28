//! Steps 2 and 3 of a model import with Blender headless (ADR-0032): the normalized mesh goes
//! to `clean.py` (cleanup, decimation) and `bake.py` (normal and AO maps from the high mesh),
//! and comes back as LOD0 with Blender's tangents and the raw baked maps.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::gltf_read::load_gltf_file;
use crate::gltf_write::write_glb;
use crate::mesh::MeshData;
use crate::model::{Material, Mesh, Model, Node, Primitive, TextureRef};
use crate::pipeline::blender::{Blender, Script};
use crate::pipeline::config::{Budget, ImportConfig};
use crate::pipeline::error::ImportError;
use crate::pipeline::maps::read_raw_map;
use crate::pipeline::normalize::{Normalized, append, merge_instances};
use crate::pipeline::report::CleanupReport;
use crate::raster::LinearImage;

/// LOD0 and what the bake produced, per material.
pub(crate) struct Reduced {
    /// The cleaned and decimated mesh, materials as in the source.
    pub lod0: Mesh,
    /// What the cleanup did.
    pub cleanup: CleanupReport,
    /// Baked maps by material.
    pub baked: BTreeMap<Option<usize>, BakedMaps>,
}

/// Baked maps of one material, at the plan's size.
pub(crate) struct BakedMaps {
    /// Tangent-space normal map, encoded.
    pub normal: LinearImage,
    /// Ambient occlusion in red, enlarged to the normal map's size.
    pub ao: LinearImage,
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
    lock_seams: bool,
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
    ao_size: u32,
    normal: String,
    ao: String,
}

/// `bake.py` job (see the script's docstring).
#[derive(Debug, Serialize)]
struct BakeJob {
    output_glb: String,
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

/// Steps 2 and 3 with Blender: `clean.py` (cleanup and decimation to the budget), then, for
/// the `(material, size)` pairs in `bakes`, `bake.py` (normal and AO maps) and the reduced mesh
/// with Blender's tangents.
pub(crate) fn reduce_with_blender(
    blender: &Blender,
    normalized: &Normalized,
    source: &Model,
    bakes: &[(Option<usize>, u32)],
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
        lock_seams: config.cleanup.lock_seams,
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
    if bakes.is_empty() {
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
    let largest = bakes.iter().map(|&(_, size)| size).max().unwrap_or(64);
    let maps: Vec<BakeMap> = bakes
        .iter()
        .map(|&(material, size)| {
            let name = work_name(material);
            BakeMap {
                size,
                ao_size: ao_size(size),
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
    for (&(material, _), map) in bakes.iter().zip(&job.maps) {
        let done = result
            .maps
            .iter()
            .any(|entry| entry.material == map.material && entry.baked);
        if !done {
            continue;
        }
        let read = |path: &str, size: u32| -> Result<LinearImage, ImportError> {
            let bytes = std::fs::read(path).map_err(|error| ImportError::Work {
                action: "read",
                path: path.into(),
                error,
            })?;
            read_raw_map(&bytes, size, size)
                .map_err(|reason| ImportError::internal("bake", format!("`{path}` {reason}")))
        };
        baked.insert(
            material,
            BakedMaps {
                normal: read(&map.normal, map.size)?,
                // Baked at half size (ADR-0032), enlarged with linear filtering.
                ao: read(&map.ao, map.ao_size)?.resized(map.size, map.size),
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
        ..Model::default()
    }
}

/// Size of the AO bake for a map of `size`: half, since occlusion is low frequency (ADR-0032).
fn ao_size(size: u32) -> u32 {
    (size / 2).max(32).min(size)
}

/// The mesh of a GLB exported by a Blender step, with materials mapped back to source indices.
fn load_work_mesh(path: &Path) -> Result<Mesh, ImportError> {
    let model = load_gltf_file(path).map_err(|error| ImportError::Gltf {
        path: path_text(path),
        error,
    })?;
    let merged = merge_instances(&model);
    let mut buckets: BTreeMap<Option<usize>, MeshData> = BTreeMap::new();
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

fn write_work(path: &Path, bytes: &[u8]) -> Result<(), ImportError> {
    std::fs::write(path, bytes).map_err(|error| ImportError::Work {
        action: "write",
        path: path.to_path_buf(),
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::{ao_size, parse_work_name, work_name};

    #[test]
    fn work_names_round_trip() {
        for material in [None, Some(0), Some(12)] {
            assert_eq!(parse_work_name(Some(&work_name(material))), Some(material));
        }
        assert_eq!(parse_work_name(None), Some(None));
        assert_eq!(parse_work_name(Some("Material.001")), None);
    }

    #[test]
    fn ao_is_baked_at_half_size() {
        assert_eq!(ao_size(1024), 512);
        assert_eq!(ao_size(64), 32);
        assert_eq!(ao_size(32), 32);
        assert_eq!(ao_size(16), 16);
    }
}
