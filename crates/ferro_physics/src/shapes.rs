//! Collision shapes as plain data, their content checks and their rapier counterparts.

use ferro_core::math::Vec3;
use rapier3d::geometry::SharedShape;
use rapier3d::geometry::{Ball, Capsule, Cuboid, Ray as RapierRay, RayCast, RayIntersection};
use rapier3d::math::Pose as RapierPose;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::InvalidValue;

/// The simple shapes shared by hitboxes and scene queries. Capsules stand along local +Y.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum PrimitiveShape {
    /// A sphere centered on the local origin.
    Sphere {
        /// Radius in meters.
        radius: f32,
    },
    /// A box centered on the local origin.
    Box {
        /// Half size along each local axis, in meters.
        #[schemars(with = "[f32; 3]")]
        half_extents: Vec3,
    },
    /// A capsule along local Y: a segment from `-half_height` to `+half_height` swept by a
    /// sphere of `radius` (total height `2 * (half_height + radius)`).
    Capsule {
        /// Half length of the inner segment in meters (0 makes a sphere).
        half_height: f32,
        /// Radius in meters.
        radius: f32,
    },
}

impl PrimitiveShape {
    /// Checks that every size is finite and positive (`half_height` may be 0).
    pub fn check(&self) -> Result<(), InvalidValue> {
        match *self {
            Self::Sphere { radius } => positive("radius", radius),
            Self::Box { half_extents } => positive_vec("half_extents", half_extents),
            Self::Capsule {
                half_height,
                radius,
            } => {
                non_negative("half_height", half_height)?;
                positive("radius", radius)
            }
        }
    }

    /// The rapier shape (sizes must already be valid).
    pub(crate) fn to_shared(self) -> SharedShape {
        match self {
            Self::Sphere { radius } => SharedShape::ball(radius),
            Self::Box { half_extents } => {
                SharedShape::cuboid(half_extents.x, half_extents.y, half_extents.z)
            }
            Self::Capsule {
                half_height,
                radius,
            } => SharedShape::capsule_y(half_height, radius),
        }
    }

    /// Casts a world-space ray against this shape placed at `pose`; `None` if it misses within
    /// `max_distance`. A ray starting inside hits at distance 0 (solid shapes).
    pub(crate) fn cast_ray(
        &self,
        pose: &RapierPose,
        ray: &RapierRay,
        max_distance: f32,
    ) -> Option<RayIntersection> {
        match *self {
            Self::Sphere { radius } => {
                Ball::new(radius).cast_ray_and_get_normal(pose, ray, max_distance, true)
            }
            Self::Box { half_extents } => {
                Cuboid::new(half_extents).cast_ray_and_get_normal(pose, ray, max_distance, true)
            }
            Self::Capsule {
                half_height,
                radius,
            } => Capsule::new_y(half_height, radius).cast_ray_and_get_normal(
                pose,
                ray,
                max_distance,
                true,
            ),
        }
    }
}

/// The shape of a movement collider. Capsules stand along local +Y; convex hulls and triangle
/// meshes are given in the collider's local frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum ColliderShape {
    /// A box centered on the local origin.
    Box {
        /// Half size along each local axis, in meters.
        #[schemars(with = "[f32; 3]")]
        half_extents: Vec3,
    },
    /// A sphere centered on the local origin.
    Sphere {
        /// Radius in meters.
        radius: f32,
    },
    /// A capsule along local Y (see [`PrimitiveShape::Capsule`]).
    Capsule {
        /// Half length of the inner segment in meters (0 makes a sphere).
        half_height: f32,
        /// Radius in meters.
        radius: f32,
    },
    /// The convex hull of a point cloud (at least 4 points, not all on one plane).
    ConvexHull {
        /// Points in meters, local frame.
        #[schemars(with = "Vec<[f32; 3]>")]
        points: Vec<Vec3>,
    },
    /// A triangle mesh, typically level geometry (hollow: only the surface collides).
    TriMesh {
        /// Vertex positions in meters, local frame.
        #[schemars(with = "Vec<[f32; 3]>")]
        vertices: Vec<Vec3>,
        /// Triangles as indices into `vertices`.
        indices: Vec<[u32; 3]>,
    },
}

impl From<PrimitiveShape> for ColliderShape {
    fn from(shape: PrimitiveShape) -> Self {
        match shape {
            PrimitiveShape::Sphere { radius } => Self::Sphere { radius },
            PrimitiveShape::Box { half_extents } => Self::Box { half_extents },
            PrimitiveShape::Capsule {
                half_height,
                radius,
            } => Self::Capsule {
                half_height,
                radius,
            },
        }
    }
}

impl ColliderShape {
    /// The name of the variant, as in RON, JSON and reflection paths
    /// (`Collider.shape.Sphere.radius`).
    pub(crate) fn variant(&self) -> &'static str {
        match self {
            Self::Box { .. } => "Box",
            Self::Sphere { .. } => "Sphere",
            Self::Capsule { .. } => "Capsule",
            Self::ConvexHull { .. } => "ConvexHull",
            Self::TriMesh { .. } => "TriMesh",
        }
    }

    /// Checks sizes, point counts and mesh indices; field paths are relative to the shape.
    pub fn check(&self) -> Result<(), InvalidValue> {
        match self {
            Self::Box { half_extents } => positive_vec("half_extents", *half_extents),
            Self::Sphere { radius } => positive("radius", *radius),
            Self::Capsule {
                half_height,
                radius,
            } => {
                non_negative("half_height", *half_height)?;
                positive("radius", *radius)
            }
            Self::ConvexHull { points } => {
                finite_points("points", points)?;
                if points.len() < 4 {
                    return Err(InvalidValue::new(
                        "points",
                        "at least 4 points, not all on one plane",
                        format!("{} points", points.len()),
                    ));
                }
                Ok(())
            }
            Self::TriMesh { vertices, indices } => {
                finite_points("vertices", vertices)?;
                if indices.is_empty() {
                    return Err(InvalidValue::new(
                        "indices",
                        "at least one triangle",
                        "no triangles",
                    ));
                }
                let count = vertices.len();
                for (triangle, corners) in indices.iter().enumerate() {
                    if let Some(bad) = corners
                        .iter()
                        .find(|&&i| !usize::try_from(i).is_ok_and(|i| i < count))
                    {
                        return Err(InvalidValue::new(
                            format!("indices[{triangle}]"),
                            format!("vertex indices below {count}"),
                            bad.to_string(),
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    /// The largest single piece of the shape: the field to name (relative to the shape) and
    /// its size in meters along the local axis where it is widest. A triangle mesh is measured
    /// triangle by triangle, since shape casts meet one triangle at a time.
    pub fn largest_piece(&self) -> (String, f32) {
        let widest = |points: &mut dyn Iterator<Item = Vec3>| {
            let (min, max) = points.fold(
                (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                |(min, max), p| (min.min(p), max.max(p)),
            );
            (max - min).max_element().max(0.0)
        };
        match self {
            Self::Box { half_extents } => {
                ("half_extents".to_owned(), 2.0 * half_extents.max_element())
            }
            Self::Sphere { radius } => ("radius".to_owned(), 2.0 * radius),
            Self::Capsule {
                half_height,
                radius,
            } => ("half_height".to_owned(), 2.0 * (half_height + radius)),
            Self::ConvexHull { points } => {
                ("points".to_owned(), widest(&mut points.iter().copied()))
            }
            Self::TriMesh { vertices, indices } => indices
                .iter()
                .enumerate()
                .map(|(index, triangle)| {
                    let mut corners = triangle
                        .iter()
                        .filter_map(|&i| vertices.get(usize::try_from(i).ok()?).copied());
                    (format!("indices[{index}]"), widest(&mut corners))
                })
                .fold(("indices".to_owned(), 0.0), |best, piece| {
                    if piece.1 > best.1 { piece } else { best }
                }),
        }
    }

    /// Builds the rapier shape after [`Self::check`]; the convex hull can still be degenerate.
    pub(crate) fn to_shared(&self) -> Result<SharedShape, InvalidValue> {
        self.check()?;
        match self {
            Self::Box { half_extents } => Ok(SharedShape::cuboid(
                half_extents.x,
                half_extents.y,
                half_extents.z,
            )),
            Self::Sphere { radius } => Ok(SharedShape::ball(*radius)),
            Self::Capsule {
                half_height,
                radius,
            } => Ok(SharedShape::capsule_y(*half_height, *radius)),
            Self::ConvexHull { points } => SharedShape::convex_hull(points)
                // A flat hull (all points on one plane) has two faces and no volume.
                .filter(|hull| {
                    hull.as_convex_polyhedron()
                        .is_some_and(|p| p.faces().len() >= 4)
                })
                .ok_or_else(|| {
                    InvalidValue::new(
                        "points",
                        "at least 4 points, not all on one plane",
                        format!("{} points without volume", points.len()),
                    )
                }),
            Self::TriMesh { vertices, indices } => {
                SharedShape::trimesh(vertices.clone(), indices.clone()).map_err(|err| {
                    InvalidValue::new("indices", "a valid triangle mesh", err.to_string())
                })
            }
        }
    }
}

fn positive(field: &str, value: f32) -> Result<(), InvalidValue> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(InvalidValue::new(
            field,
            "a finite value > 0",
            value.to_string(),
        ))
    }
}

fn non_negative(field: &str, value: f32) -> Result<(), InvalidValue> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(InvalidValue::new(
            field,
            "a finite value >= 0",
            value.to_string(),
        ))
    }
}

fn positive_vec(field: &str, value: Vec3) -> Result<(), InvalidValue> {
    if value.is_finite() && value.min_element() > 0.0 {
        Ok(())
    } else {
        Err(InvalidValue::new(
            field,
            "three finite values > 0",
            format!("{:?}", value.to_array()),
        ))
    }
}

fn finite_points(field: &str, points: &[Vec3]) -> Result<(), InvalidValue> {
    match points.iter().position(|p| !p.is_finite()) {
        Some(index) => Err(InvalidValue::new(
            format!("{field}[{index}]"),
            "finite coordinates",
            format!("{:?}", points[index].to_array()),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{ColliderShape, PrimitiveShape};

    fn cube_points() -> Vec<Vec3> {
        let mut points = Vec::new();
        for x in [-1.0, 1.0] {
            for y in [-1.0, 1.0] {
                for z in [-1.0, 1.0] {
                    points.push(Vec3::new(x, y, z));
                }
            }
        }
        points
    }

    #[test]
    fn valid_shapes_build() {
        let shapes = [
            ColliderShape::Box {
                half_extents: Vec3::new(1.0, 0.5, 2.0),
            },
            ColliderShape::Sphere { radius: 0.5 },
            ColliderShape::Capsule {
                half_height: 0.0,
                radius: 0.3,
            },
            ColliderShape::ConvexHull {
                points: cube_points(),
            },
            ColliderShape::TriMesh {
                vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Z],
                indices: vec![[0, 1, 2]],
            },
        ];
        for shape in &shapes {
            assert!(shape.to_shared().is_ok(), "{shape:?}");
            // The variant names the serialized form uses, which reflection paths go through.
            let json = serde_json::to_value(shape).expect("json");
            let keys: Vec<&String> = json.as_object().expect("tagged").keys().collect();
            assert_eq!(keys, [shape.variant()]);
        }
    }

    #[test]
    fn invalid_shapes_name_the_field() {
        let cases = [
            (ColliderShape::Sphere { radius: 0.0 }, "radius"),
            (
                ColliderShape::Box {
                    half_extents: Vec3::new(1.0, -1.0, 1.0),
                },
                "half_extents",
            ),
            (
                ColliderShape::Capsule {
                    half_height: -0.1,
                    radius: 0.3,
                },
                "half_height",
            ),
            (
                ColliderShape::ConvexHull {
                    points: vec![Vec3::ZERO, Vec3::X],
                },
                "points",
            ),
            (
                ColliderShape::ConvexHull {
                    points: vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::new(1.0, 1.0, 0.0)],
                },
                "points",
            ),
            (
                ColliderShape::TriMesh {
                    vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Z],
                    indices: vec![[0, 1, 2], [0, 1, 3]],
                },
                "indices[1]",
            ),
            (
                ColliderShape::TriMesh {
                    vertices: vec![Vec3::ZERO],
                    indices: vec![],
                },
                "indices",
            ),
            (
                ColliderShape::TriMesh {
                    vertices: vec![Vec3::ZERO, Vec3::new(f32::NAN, 0.0, 0.0)],
                    indices: vec![[0, 1, 0]],
                },
                "vertices[1]",
            ),
        ];
        for (shape, field) in cases {
            let err = shape.to_shared().expect_err("must be rejected");
            assert_eq!(err.field, field, "{shape:?}: {err}");
        }
    }

    #[test]
    fn primitive_checks_and_conversion() {
        let capsule = PrimitiveShape::Capsule {
            half_height: 0.5,
            radius: 0.2,
        };
        assert!(capsule.check().is_ok());
        assert_eq!(
            ColliderShape::from(capsule),
            ColliderShape::Capsule {
                half_height: 0.5,
                radius: 0.2
            }
        );
        assert_eq!(
            PrimitiveShape::Sphere { radius: f32::NAN }
                .check()
                .expect_err("nan")
                .field,
            "radius"
        );
    }

    #[test]
    fn ron_shapes() {
        let shape: ColliderShape =
            ferro_core::from_ron("Box(half_extents: (1.0, 0.5, 2.0))", "s.ron").expect("box");
        assert_eq!(
            shape,
            ColliderShape::Box {
                half_extents: Vec3::new(1.0, 0.5, 2.0)
            }
        );
        let mesh: ColliderShape = ferro_core::from_ron(
            "TriMesh(vertices: [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 0.0, 1.0)], indices: [(0, 1, 2)])",
            "s.ron",
        )
        .expect("mesh");
        assert!(matches!(mesh, ColliderShape::TriMesh { .. }));
        let err =
            ferro_core::from_ron::<ColliderShape>("Sphere(radius: 1.0, height: 2.0)", "s.ron")
                .expect_err("unknown field");
        assert_eq!(err.found.as_deref(), Some("`height`"));
    }
}
