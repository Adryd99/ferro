//! Step 5 of a model import (ADR-0032): levels of detail by meshoptimizer's edge-collapse
//! simplifier, single-threaded and deterministic. Every LOD reuses vertices of the mesh it
//! simplifies (same normals, UVs and tangents, so the same normal map), and UV seams are kept:
//! vertices at the same position with different attributes only collapse along the seam.

use meshopt::{SimplifyOptions, simplify_decoder};

use crate::mesh::MeshData;
use crate::model::{Mesh, Primitive};

/// Fewest triangles a simplified mesh is asked for.
const MIN_TRIANGLES: usize = 4;

/// The mesh simplified to about `target` triangles (all primitives together, so material
/// borders stay closed). Returns the mesh unchanged if it already has no more triangles.
pub fn simplify(mesh: &Mesh, target: usize) -> Mesh {
    let total = mesh.triangle_count();
    let target = target.max(MIN_TRIANGLES);
    if total <= target {
        return mesh.clone();
    }
    // One vertex buffer for all primitives; `owner` remembers each vertex's primitive.
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut owner: Vec<usize> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut starts = Vec::new();
    for (index, primitive) in mesh.primitives.iter().enumerate() {
        let start = positions.len();
        starts.push(start);
        positions.extend_from_slice(&primitive.data.positions);
        owner.extend(std::iter::repeat_n(index, primitive.data.positions.len()));
        let offset = u32::try_from(start).unwrap_or(u32::MAX);
        indices.extend(
            primitive
                .data
                .indices
                .iter()
                .map(|&i| i.saturating_add(offset)),
        );
    }
    // A large error bound: the triangle count is the target (design §7: 50%, 25%, 10%).
    let simplified = simplify_decoder(
        &indices,
        &positions,
        target * 3,
        1.0,
        SimplifyOptions::None,
        None,
    );

    let mut triangles: Vec<Vec<u32>> = vec![Vec::new(); mesh.primitives.len()];
    for triangle in simplified.as_chunks::<3>().0 {
        // Collapses follow edges, and primitives share no edge: a triangle's corners all
        // belong to one primitive. A mixed triangle would be a simplifier bug; it is dropped.
        let primitive = owner[triangle[0] as usize];
        if triangle.iter().any(|&i| owner[i as usize] != primitive) {
            continue;
        }
        let start = starts[primitive] as u32;
        triangles[primitive].extend(triangle.iter().map(|&i| i - start));
    }
    Mesh {
        name: mesh.name.clone(),
        primitives: mesh
            .primitives
            .iter()
            .zip(triangles)
            .filter(|(_, indices)| !indices.is_empty())
            .map(|(primitive, indices)| Primitive {
                data: compact(&primitive.data, &indices),
                material: primitive.material,
            })
            .collect(),
    }
}

/// The LODs after LOD0: one simplification of `lod0` per fraction of its triangles.
pub fn build_lods(lod0: &Mesh, fractions: &[f32]) -> Vec<Mesh> {
    let total = lod0.triangle_count();
    fractions
        .iter()
        .map(|&fraction| {
            let target = (total as f64 * f64::from(fraction)).round() as usize;
            simplify(lod0, target)
        })
        .collect()
}

/// The vertices `indices` use, in order of first use, with the indices remapped.
pub(crate) fn compact(data: &MeshData, indices: &[u32]) -> MeshData {
    let mut remap = vec![u32::MAX; data.positions.len()];
    let mut out = MeshData::default();
    let has_tangents = data.tangents.len() == data.positions.len();
    for &index in indices {
        let old = index as usize;
        if remap[old] == u32::MAX {
            remap[old] = out.positions.len() as u32;
            out.positions.push(data.positions[old]);
            out.normals.push(data.normals[old]);
            out.uvs.push(data.uvs[old]);
            if has_tangents {
                out.tangents.push(data.tangents[old]);
            }
        }
        out.indices.push(remap[old]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{build_lods, compact, simplify};
    use crate::geometry::tests::{quad, sphere};
    use crate::model::{Mesh, Primitive};

    fn sphere_mesh(rings: u32, segments: u32) -> Mesh {
        let mut data = sphere(rings, segments);
        data.generate_tangents().expect("tangents");
        // Split the sphere into two materials: top and bottom hemispheres.
        let (mut top, mut bottom) = (Vec::new(), Vec::new());
        for triangle in data.indices.as_chunks::<3>().0 {
            let above = triangle
                .iter()
                .all(|&i| data.positions[i as usize][1] >= 0.0);
            if above {
                top.extend(triangle);
            } else {
                bottom.extend(triangle);
            }
        }
        Mesh {
            name: Some("sphere".to_owned()),
            primitives: vec![
                Primitive {
                    data: compact(&data, &top),
                    material: Some(0),
                },
                Primitive {
                    data: compact(&data, &bottom),
                    material: Some(1),
                },
            ],
        }
    }

    #[test]
    fn lods_hit_their_fractions_and_keep_materials() {
        let lod0 = sphere_mesh(32, 64);
        let total = lod0.triangle_count();
        let lods = build_lods(&lod0, &[0.5, 0.25, 0.1]);
        assert_eq!(lods.len(), 3);
        for (lod, fraction) in lods.iter().zip([0.5, 0.25, 0.1]) {
            let count = lod.triangle_count();
            let wanted = (total as f64 * fraction).round() as usize;
            assert!(
                count <= wanted && count * 10 >= wanted * 8,
                "{count} triangles for a target of {wanted}"
            );
            let materials: Vec<Option<usize>> = lod.primitives.iter().map(|p| p.material).collect();
            assert_eq!(materials, [Some(0), Some(1)]);
            for primitive in &lod.primitives {
                assert_eq!(primitive.data.validate(), Ok(()));
                assert_eq!(
                    primitive.data.tangents.len(),
                    primitive.data.positions.len()
                );
            }
        }
        assert_eq!(build_lods(&lod0, &[0.5, 0.25, 0.1]), lods, "deterministic");
    }

    #[test]
    fn small_meshes_are_left_alone() {
        let mesh = Mesh {
            name: None,
            primitives: vec![Primitive {
                data: quad(),
                material: None,
            }],
        };
        assert_eq!(simplify(&mesh, 1), mesh);
    }

    #[test]
    fn compaction_keeps_first_use_order() {
        let quad = quad();
        let compacted = compact(&quad, &[2, 3, 0]);
        assert_eq!(
            compacted.positions,
            [quad.positions[2], quad.positions[3], quad.positions[0]]
        );
        assert_eq!(compacted.indices, [0, 1, 2]);
        assert!(compacted.tangents.is_empty());
    }
}
