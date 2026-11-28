//! Step 6 of a model import (ADR-0034): collision shapes per profile, written as
//! `<name>.collision.ron` for `ferro_physics`. Hulls and the decomposition come from parry3d
//! (the instance Rapier uses, with `enhanced-determinism`); hull points are sorted, so the file
//! does not depend on the order the hull algorithm found them in.
//!
//! ```ron
//! CollisionAsset(shapes: [ConvexHull(points: [(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), ...])])
//! ```

use std::collections::BTreeMap;

use ferro_core::{Diagnostic, from_ron, to_ron};
use parry3d::math::Vector;
use parry3d::transformation::vhacd::{VHACD, VHACDParameters};
use parry3d::transformation::{ConvexHullError, try_convex_hull};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::Mesh;
use crate::pipeline::config::{CollisionKind, DecompositionSettings};

/// Suffix of collision files, after the model's name.
pub const COLLISION_SUFFIX: &str = ".collision.ron";

/// Why no collision can be built from a mesh.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CollisionError {
    /// The mesh has no triangles.
    #[error("the mesh has no triangles")]
    Empty,
    /// The mesh is flat (or a line or a point): a convex hull has no volume.
    #[error("the mesh is flat: a convex hull needs volume")]
    Flat,
    /// The hull algorithm failed on a valid point set (a parry3d bug).
    #[error("the convex hull algorithm failed: {0}")]
    Hull(String),
}

/// The collision of a model in object space; the shapes add up (a compound).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollisionAsset {
    /// Every shape.
    pub shapes: Vec<CollisionShape>,
}

/// One collision shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum CollisionShape {
    /// The convex hull of these points (meters, object space).
    ConvexHull {
        /// The hull's vertices.
        points: Vec<[f32; 3]>,
    },
    /// A triangle mesh for static geometry.
    TriMesh {
        /// Vertex positions (meters, object space).
        vertices: Vec<[f32; 3]>,
        /// Counter-clockwise triangles.
        indices: Vec<[u32; 3]>,
    },
}

impl CollisionAsset {
    /// Parses a collision file; `file` is used in the diagnostic.
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Diagnostic> {
        from_ron(text, file)
    }

    /// The file's text: RON with LF line endings and a final newline.
    pub fn to_ron(&self) -> Result<String, Diagnostic> {
        let mut text = to_ron(self)?.replace("\r\n", "\n");
        if !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
    }

    /// Number of points (hull vertices and mesh vertices) over all shapes.
    pub fn point_count(&self) -> usize {
        self.shapes
            .iter()
            .map(|shape| match shape {
                CollisionShape::ConvexHull { points } => points.len(),
                CollisionShape::TriMesh { vertices, .. } => vertices.len(),
            })
            .sum()
    }
}

/// The collision of `kind` for a model whose LOD0 is `lods[0]` (coarser LODs follow). `None`
/// for kinds without a file (no collision, hitboxes in the prefab). Fails if the geometry is
/// degenerate (flat or empty).
pub fn generate(
    kind: CollisionKind,
    lods: &[Mesh],
    settings: &DecompositionSettings,
) -> Result<Option<CollisionAsset>, CollisionError> {
    let Some(lod0) = lods.first() else {
        return Err(CollisionError::Empty);
    };
    let shapes = match kind {
        CollisionKind::None | CollisionKind::PrefabHitboxes => return Ok(None),
        CollisionKind::ConvexHull => {
            // The coarsest LOD has the same silhouette with far fewer points.
            let coarsest = lods
                .iter()
                .rev()
                .find(|lod| lod.triangle_count() > 0)
                .ok_or(CollisionError::Empty)?;
            let (vertices, _) = welded(coarsest);
            vec![hull(&vertices)?]
        }
        CollisionKind::ConvexDecomposition => decomposition(lod0, settings)?,
        CollisionKind::TriMesh => {
            let (vertices, indices) = welded(lod0);
            if indices.is_empty() {
                return Err(CollisionError::Empty);
            }
            vec![CollisionShape::TriMesh {
                vertices: vertices.iter().map(|v| v.to_array()).collect(),
                indices,
            }]
        }
    };
    Ok(Some(CollisionAsset { shapes }))
}

/// Positions of all primitives with exact duplicates merged, and the triangles that are not
/// degenerate after merging.
fn welded(mesh: &Mesh) -> (Vec<Vector>, Vec<[u32; 3]>) {
    let mut ids: BTreeMap<[u32; 3], u32> = BTreeMap::new();
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for primitive in &mesh.primitives {
        let data = &primitive.data;
        let remap: Vec<u32> = data
            .positions
            .iter()
            .map(|p| {
                let key = p.map(|v| if v == 0.0 { 0 } else { v.to_bits() });
                *ids.entry(key).or_insert_with(|| {
                    vertices.push(Vector::new(p[0], p[1], p[2]));
                    (vertices.len() - 1) as u32
                })
            })
            .collect();
        for triangle in data.indices.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|i| remap[i as usize]);
            if a != b && b != c && c != a {
                triangles.push([a, b, c]);
            }
        }
    }
    (vertices, triangles)
}

/// The convex hull of `points`; fails for flat or degenerate point sets, which have no volume
/// to collide with.
fn hull(points: &[Vector]) -> Result<CollisionShape, CollisionError> {
    let (vertices, triangles) = try_convex_hull(points).map_err(|error| match error {
        ConvexHullError::IncompleteInput | ConvexHullError::MissingSupportPoint => {
            CollisionError::Flat
        }
        other => CollisionError::Hull(other.to_string()),
    })?;
    let (min, max) = vertices.iter().fold(
        (Vector::splat(f32::MAX), Vector::splat(f32::MIN)),
        |(lo, hi), v| (lo.min(*v), hi.max(*v)),
    );
    let size = (max - min).max_element();
    // Six times the volume: the sum of the tetrahedra from the origin to each face.
    let volume6: f32 = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| vertices[i as usize]);
            a.dot(b.cross(c))
        })
        .sum();
    if vertices.len() < 4 || volume6.is_nan() || volume6.abs() <= 6e-6 * size * size * size {
        return Err(CollisionError::Flat);
    }
    Ok(CollisionShape::ConvexHull {
        points: sorted_points(&vertices),
    })
}

/// Points in a canonical order (x, then y, then z, by IEEE total order): the same point set
/// gives the same bytes whatever order the hull algorithm produced it in (ADR-0034).
fn sorted_points(points: &[Vector]) -> Vec<[f32; 3]> {
    let mut sorted: Vec<[f32; 3]> = points.iter().map(|v| v.to_array()).collect();
    sorted.sort_by(|a, b| {
        a[0].total_cmp(&b[0])
            .then(a[1].total_cmp(&b[1]))
            .then(a[2].total_cmp(&b[2]))
    });
    sorted
}

fn decomposition(
    mesh: &Mesh,
    settings: &DecompositionSettings,
) -> Result<Vec<CollisionShape>, CollisionError> {
    let (vertices, triangles) = welded(mesh);
    if triangles.is_empty() {
        return Err(CollisionError::Empty);
    }
    let parameters = VHACDParameters {
        resolution: settings.resolution,
        concavity: settings.concavity,
        max_convex_hulls: settings.max_hulls,
        // The revolution-axis bias needs eigenvalues that glamx computes with the standard
        // library's `acos`/`cos`, whose last bits differ between platforms: without the bias
        // the cut planes, and so the output, are the same everywhere.
        beta: 0.0,
        ..VHACDParameters::default()
    };
    let decomposition = VHACD::decompose(&parameters, &vertices, &triangles, true);
    let mut shapes = Vec::new();
    for (points, _) in decomposition.compute_exact_convex_hulls(&vertices, &triangles) {
        if points.len() >= 4 {
            shapes.push(CollisionShape::ConvexHull {
                points: sorted_points(&points),
            });
        }
    }
    if shapes.is_empty() {
        // A shape too thin for the voxel grid: fall back to one hull.
        shapes.push(hull(&vertices)?);
    }
    Ok(shapes)
}

#[cfg(test)]
mod tests {
    use parry3d::math::Vector;

    use super::{CollisionAsset, CollisionError, CollisionShape, generate, sorted_points};
    use crate::geometry::tests::{quad, sphere};
    use crate::model::{Mesh, Primitive};
    use crate::pipeline::config::{CollisionKind, DecompositionSettings};

    fn mesh(data: crate::mesh::MeshData) -> Mesh {
        Mesh {
            name: None,
            primitives: vec![Primitive {
                data,
                material: None,
            }],
        }
    }

    /// Two unit spheres side by side: one hull covers both, a decomposition separates them.
    fn dumbbell() -> Mesh {
        let mut left = sphere(12, 16);
        let mut right = left.clone();
        for p in &mut left.positions {
            p[0] -= 1.5;
        }
        for p in &mut right.positions {
            p[0] += 1.5;
        }
        let mut both = left.clone();
        crate::pipeline::normalize::append(&mut both, &right);
        mesh(both)
    }

    #[test]
    fn kinds_without_files_return_none() {
        let lods = [dumbbell()];
        let settings = DecompositionSettings::default();
        assert_eq!(generate(CollisionKind::None, &lods, &settings), Ok(None));
        assert_eq!(
            generate(CollisionKind::PrefabHitboxes, &lods, &settings),
            Ok(None)
        );
        assert!(generate(CollisionKind::ConvexHull, &[], &settings).is_err());
    }

    #[test]
    fn convex_hull_encloses_the_mesh() {
        let lods = [dumbbell()];
        let asset = generate(
            CollisionKind::ConvexHull,
            &lods,
            &DecompositionSettings::default(),
        )
        .expect("hull")
        .expect("a file");
        let [CollisionShape::ConvexHull { points }] = asset.shapes.as_slice() else {
            panic!("one hull expected: {asset:?}");
        };
        let max_x = points.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
        assert!((max_x - 2.5).abs() < 1e-5, "{max_x}");
        assert!(points.len() < lods[0].primitives[0].data.positions.len());
        assert!(
            points.windows(2).all(|w| w[0] < w[1]),
            "points are sorted and distinct"
        );
        assert_eq!(
            generate(
                CollisionKind::ConvexHull,
                &[mesh(quad())],
                &DecompositionSettings::default()
            ),
            Err(CollisionError::Flat),
            "a flat quad has no volume"
        );
        assert_eq!(
            generate(
                CollisionKind::TriMesh,
                &[Mesh::default()],
                &DecompositionSettings::default()
            ),
            Err(CollisionError::Empty)
        );
    }

    #[test]
    fn hull_points_do_not_depend_on_their_order() {
        let points = [
            Vector::new(1.0, 0.0, 0.0),
            Vector::new(-1.0, 2.0, 0.0),
            Vector::new(-1.0, -2.0, 3.0),
            Vector::new(-0.0, 0.0, -1.0),
        ];
        let mut reversed = points;
        reversed.reverse();
        assert_eq!(sorted_points(&points), sorted_points(&reversed));
        assert_eq!(
            sorted_points(&points),
            [
                [-1.0, -2.0, 3.0],
                [-1.0, 2.0, 0.0],
                [-0.0, 0.0, -1.0],
                [1.0, 0.0, 0.0]
            ]
        );
    }

    #[test]
    fn decomposition_splits_separate_parts_deterministically() {
        let lods = [dumbbell()];
        let settings = DecompositionSettings {
            resolution: 32,
            ..DecompositionSettings::default()
        };
        let asset = generate(CollisionKind::ConvexDecomposition, &lods, &settings)
            .expect("decompose")
            .expect("a file");
        assert!(asset.shapes.len() >= 2, "{} parts", asset.shapes.len());
        for shape in &asset.shapes {
            let CollisionShape::ConvexHull { points } = shape else {
                panic!("hulls only");
            };
            let all_left = points.iter().all(|p| p[0] < 0.0);
            let all_right = points.iter().all(|p| p[0] > 0.0);
            assert!(all_left || all_right, "a part spans both spheres");
        }
        let again = generate(CollisionKind::ConvexDecomposition, &lods, &settings)
            .expect("decompose")
            .expect("a file");
        assert_eq!(again, asset);
    }

    #[test]
    fn trimesh_welds_positions_and_round_trips_through_ron() {
        let asset = generate(
            CollisionKind::TriMesh,
            &[mesh(sphere(4, 6))],
            &DecompositionSettings::default(),
        )
        .expect("trimesh")
        .expect("a file");
        let CollisionShape::TriMesh { vertices, indices } = &asset.shapes[0] else {
            panic!("a trimesh");
        };
        // 3 inner rings of 6 plus the two poles; the seam and pole copies are merged.
        assert_eq!(vertices.len(), 3 * 6 + 2);
        assert!(
            indices.len() < 4 * 6 * 2,
            "pole triangles collapse: {}",
            indices.len()
        );
        assert_eq!(asset.point_count(), 20);
        let text = asset.to_ron().expect("ron");
        assert!(
            text.starts_with("CollisionAsset(") && !text.contains('\r'),
            "{text}"
        );
        assert_eq!(
            CollisionAsset::from_ron(&text, "c.ron").expect("parse"),
            asset
        );
        let error =
            CollisionAsset::from_ron("CollisionAsset(shape: [])", "c.ron").expect_err("typo");
        assert_eq!(error.found.as_deref(), Some("`shape`"));
    }
}
