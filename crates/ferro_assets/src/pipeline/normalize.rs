//! Step 1 of a model import (ADR-0032): every mesh instance of the default scene merged into one
//! mesh in object space (one primitive per material), the pivot at the center of the base, and
//! a uniform scale to the requested height. glTF is already in meters with +Y up.

use std::collections::BTreeMap;

use ferro_core::math::{Mat4, Vec3};

use crate::mesh::MeshData;
use crate::model::{Mesh, Model, Primitive};

/// A model reduced to one mesh in engine object space.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalized {
    /// The merged mesh: primitives sorted by material (no material first).
    pub mesh: Mesh,
    /// Uniform scale applied after merging (1 when the source size is kept).
    pub scale: f32,
    /// Bounds `(min, max)` after normalization: `min.y` is 0, x and z are centered.
    pub bounds: ([f32; 3], [f32; 3]),
}

/// Why a model cannot be normalized.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum NormalizeError {
    /// No triangles to import.
    #[error("the model has no triangles")]
    Empty,
    /// A height was requested for a model with no vertical extent.
    #[error("the model is flat (height {0} m), so it cannot be scaled to a height")]
    Flat(f32),
    /// The requested height is not a positive number.
    #[error("the height must be a positive number of meters, found {0}")]
    BadHeight(f32),
}

/// Every mesh instance of the default scene with its node transform applied, merged into one
/// mesh with one primitive per material. A model whose nodes draw nothing contributes each of
/// its meshes once, untransformed.
pub fn merge_instances(model: &Model) -> Mesh {
    let mut instances: Vec<(usize, Mat4)> = model
        .instances()
        .into_iter()
        .map(|instance| (instance.mesh, instance.world))
        .collect();
    if instances.is_empty() {
        instances = (0..model.meshes.len())
            .map(|i| (i, Mat4::IDENTITY))
            .collect();
    }
    let mut buckets: BTreeMap<Option<usize>, MeshData> = BTreeMap::new();
    for (mesh, world) in instances {
        let Some(mesh) = model.meshes.get(mesh) else {
            continue;
        };
        for primitive in &mesh.primitives {
            if primitive.data.indices.is_empty() {
                continue;
            }
            let mut data = primitive.data.clone();
            if world != Mat4::IDENTITY {
                data.transform(world);
            }
            append(buckets.entry(primitive.material).or_default(), &data);
        }
    }
    Mesh {
        name: None,
        primitives: buckets
            .into_iter()
            .map(|(material, data)| Primitive { data, material })
            .collect(),
    }
}

/// Merges the model (see [`merge_instances`]), puts the pivot at the center of the base and
/// scales it uniformly to `height` meters if given.
pub fn normalize(model: &Model, height: Option<f32>) -> Result<Normalized, NormalizeError> {
    if let Some(height) = height
        && !(height.is_finite() && height > 0.0)
    {
        return Err(NormalizeError::BadHeight(height));
    }
    let mut mesh = merge_instances(model);
    let (min, max) = mesh.bounds().ok_or(NormalizeError::Empty)?;
    if mesh.triangle_count() == 0 {
        return Err(NormalizeError::Empty);
    }
    let extent = max[1] - min[1];
    let diagonal = Vec3::from(max).distance(Vec3::from(min));
    let scale = match height {
        Some(height) if extent > 1e-6 * diagonal => height / extent,
        Some(_) => return Err(NormalizeError::Flat(extent)),
        None => 1.0,
    };
    let pivot = Vec3::new((min[0] + max[0]) * 0.5, min[1], (min[2] + max[2]) * 0.5);
    let matrix = Mat4::from_scale(Vec3::splat(scale)) * Mat4::from_translation(-pivot);
    for primitive in &mut mesh.primitives {
        primitive.data.transform(matrix);
        // Pin the base exactly at 0 despite rounding.
        for position in &mut primitive.data.positions {
            if position[1] < 0.0 {
                position[1] = 0.0;
            }
        }
    }
    let bounds = mesh.bounds().ok_or(NormalizeError::Empty)?;
    Ok(Normalized {
        mesh,
        scale,
        bounds,
    })
}

/// Appends `data` to `target`, offsetting the indices. Tangents are kept only while every
/// appended part has them.
pub(crate) fn append(target: &mut MeshData, data: &MeshData) {
    let offset = u32::try_from(target.positions.len()).unwrap_or(u32::MAX);
    let keep_tangents = (target.positions.is_empty() || !target.tangents.is_empty())
        && data.tangents.len() == data.positions.len();
    target.positions.extend_from_slice(&data.positions);
    target.normals.extend_from_slice(&data.normals);
    target.uvs.extend_from_slice(&data.uvs);
    if keep_tangents {
        target.tangents.extend_from_slice(&data.tangents);
    } else {
        target.tangents.clear();
    }
    target
        .indices
        .extend(data.indices.iter().map(|&i| i.saturating_add(offset)));
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Quat, Vec3};

    use super::{NormalizeError, merge_instances, normalize};
    use crate::geometry::tests::quad;
    use crate::model::{Mesh, Model, Node, Primitive};

    fn two_instances() -> Model {
        let mut data = quad();
        data.generate_tangents().expect("tangents");
        Model {
            meshes: vec![Mesh {
                name: Some("quad".to_owned()),
                primitives: vec![
                    Primitive {
                        data: data.clone(),
                        material: Some(1),
                    },
                    Primitive {
                        data,
                        material: None,
                    },
                ],
            }],
            nodes: vec![
                Node {
                    mesh: Some(0),
                    transform: Transform::from_translation(Vec3::new(5.0, 2.0, 0.0)),
                    ..Node::default()
                },
                Node {
                    mesh: Some(0),
                    transform: Transform::from_rotation(Quat::from_rotation_x(
                        -std::f32::consts::FRAC_PI_2,
                    )),
                    ..Node::default()
                },
            ],
            scene: vec![0, 1],
            ..Model::default()
        }
    }

    #[test]
    fn instances_merge_into_one_primitive_per_material() {
        let merged = merge_instances(&two_instances());
        let materials: Vec<Option<usize>> = merged.primitives.iter().map(|p| p.material).collect();
        assert_eq!(materials, [None, Some(1)]);
        for primitive in &merged.primitives {
            assert_eq!(
                primitive.data.triangle_count(),
                4,
                "two instances of a quad"
            );
            assert_eq!(primitive.data.validate(), Ok(()));
            assert_eq!(primitive.data.tangents.len(), 8);
        }
        // The first instance is translated, the second lies flat (rotated about X).
        let positions = &merged.primitives[0].data.positions;
        assert_eq!(positions[0], [5.0, 3.0, 0.0]);
        assert!(positions[4][1].abs() < 1e-6 && (positions[4][2] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn pivot_goes_to_the_base_center_and_height_scales() {
        let model = two_instances();
        let kept = normalize(&model, None).expect("normalize");
        assert_eq!(kept.scale, 1.0);
        let (min, max) = kept.bounds;
        assert_eq!(min[1], 0.0);
        assert!((min[0] + max[0]).abs() < 1e-6 && (min[2] + max[2]).abs() < 1e-6);

        let tall = normalize(&model, Some(6.0)).expect("normalize");
        assert!((tall.bounds.1[1] - 6.0).abs() < 1e-5, "{:?}", tall.bounds);
        assert!((tall.scale - 2.0).abs() < 1e-6, "source height is 3");
        assert_eq!(
            normalize(&model, Some(-1.0)),
            Err(NormalizeError::BadHeight(-1.0))
        );
        assert_eq!(
            normalize(&Model::default(), None),
            Err(NormalizeError::Empty)
        );
    }

    #[test]
    fn flat_models_cannot_take_a_height() {
        let mut model = two_instances();
        model.nodes.truncate(1);
        model.scene = vec![0];
        // A single upright quad has height 1; laid flat it has none.
        model.nodes[0].transform =
            Transform::from_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2));
        assert!(matches!(
            normalize(&model, Some(1.0)),
            Err(NormalizeError::Flat(_))
        ));
        assert!(normalize(&model, None).is_ok());
    }

    #[test]
    fn meshes_without_nodes_are_used_once() {
        let mut model = two_instances();
        model.nodes.clear();
        model.scene.clear();
        let merged = merge_instances(&model);
        assert_eq!(merged.triangle_count(), 4);
    }
}
