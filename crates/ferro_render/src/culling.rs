//! Bounding spheres and the view frustum: CPU culling of instances, lights and shadow casters
//! (design §6, ADR-0101).

use ferro_core::math::{Mat4, Vec3, Vec4};

/// A sphere in world (or view) space.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Sphere {
    pub center: Vec3,
    pub radius: f32,
}

impl Sphere {
    /// The sphere around the bounding box of `points`, reaching the farthest point; `None`
    /// without points.
    pub(crate) fn around(points: &[[f32; 3]]) -> Option<Self> {
        let first = Vec3::from(*points.first()?);
        let (min, max) = points
            .iter()
            .map(|&p| Vec3::from(p))
            .fold((first, first), |(min, max), p| (min.min(p), max.max(p)));
        let center = (min + max) * 0.5;
        let radius = points
            .iter()
            .map(|&p| Vec3::from(p).distance_squared(center))
            .fold(0.0_f32, f32::max)
            .sqrt();
        Some(Self { center, radius })
    }

    /// This sphere after `transform`: the center moves with the matrix and the radius grows by
    /// [`max_stretch`] of its 3x3 part, so the result contains the transformed sphere for any
    /// matrix, sheared ones included.
    pub(crate) fn transformed(&self, transform: &Mat4) -> Self {
        Self {
            center: transform.transform_point3(self.center),
            radius: self.radius * max_stretch(transform),
        }
    }
}

/// An upper bound of how much the 3x3 part `M` of `transform` can lengthen a vector: its
/// largest singular value, the square root of the largest eigenvalue of the Gram matrix
/// `MᵀM` (entries `cᵢ·cⱼ` of the columns `cᵢ`).
///
/// That eigenvalue is at most the largest absolute row sum of the Gram matrix (Gershgorin) and
/// at most its trace (the eigenvalues are not negative); the smaller of the two is used. With
/// orthogonal columns (any translation × rotation × scale) the row sums are the squared column
/// lengths and the bound is exact: the longest axis. A shear, such as a non-uniform parent
/// scale times a rotated child, stretches some vectors more than its longest column, at most
/// √3 times.
fn max_stretch(transform: &Mat4) -> f32 {
    let columns = [transform.x_axis, transform.y_axis, transform.z_axis].map(|c| c.truncate());
    let gram = columns.map(|a| columns.map(|b| a.dot(b)));
    let row_sums = gram.map(|row| row.iter().map(|g| g.abs()).sum::<f32>());
    let gershgorin = row_sums.into_iter().fold(0.0_f32, f32::max);
    let trace = gram[0][0] + gram[1][1] + gram[2][2];
    gershgorin.min(trace).sqrt()
}

/// The six planes of a view frustum, pointing inwards (`dot(n, p) + d >= 0` inside).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frustum {
    planes: [Vec4; 6],
}

impl Frustum {
    /// The frustum of a world-to-clip matrix with WebGPU clip space and reverse-Z depth
    /// (ADR-0021): `-w <= x, y <= w` and `0 <= z <= w` (near at `z = w`, far at `z = 0`).
    /// Works for perspective and orthographic projections.
    pub(crate) fn from_view_projection(m: &Mat4) -> Self {
        let [r0, r1, r2, r3] = [0, 1, 2, 3].map(|i| m.row(i));
        let planes = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r3 - r2, r2].map(|plane| {
            let length = plane.truncate().length();
            if length > 0.0 { plane / length } else { plane }
        });
        Self { planes }
    }

    /// False only if `sphere` is entirely outside one of the planes (conservative: a sphere
    /// near a corner may pass).
    pub(crate) fn intersects(&self, sphere: &Sphere) -> bool {
        self.planes
            .iter()
            .all(|plane| plane.truncate().dot(sphere.center) + plane.w >= -sphere.radius)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Quat, Vec3};

    use super::{Frustum, Sphere};
    use crate::scene::Camera;

    #[test]
    fn spheres_bound_their_points() {
        assert_eq!(Sphere::around(&[]), None);
        let cube = crate::procedural::cube(2.0);
        let sphere = Sphere::around(&cube.positions).expect("points");
        assert!(sphere.center.abs_diff_eq(Vec3::ZERO, 1e-6));
        assert!((sphere.radius - 3f32.sqrt()).abs() < 1e-5);
        let one = Sphere::around(&[[1.0, 2.0, 3.0]]).expect("one point");
        assert_eq!((one.center, one.radius), (Vec3::new(1.0, 2.0, 3.0), 0.0));
    }

    #[test]
    fn transformed_spheres_follow_translation_and_largest_scale() {
        let sphere = Sphere {
            center: Vec3::new(1.0, 0.0, 0.0),
            radius: 1.0,
        };
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 0.5, 3.0),
            Quat::from_rotation_y(90f32.to_radians()),
            Vec3::new(0.0, 5.0, 0.0),
        );
        let moved = sphere.transformed(&transform);
        assert!(
            moved.center.abs_diff_eq(Vec3::new(0.0, 5.0, -2.0), 1e-5),
            "{}",
            moved.center
        );
        assert!((moved.radius - 3.0).abs() < 1e-5);
        let mirrored = sphere.transformed(&Mat4::from_scale(Vec3::new(-2.0, 1.0, 1.0)));
        assert_eq!(mirrored.radius, 2.0);
        // Any rotation keeps the columns orthogonal: the radius stays the longest axis.
        let turned = sphere.transformed(&Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 0.5, 3.0),
            Quat::from_axis_angle(Vec3::new(0.3, -0.8, 0.5).normalize(), 1.1),
            Vec3::ZERO,
        ));
        assert!((turned.radius - 3.0).abs() < 1e-4, "{}", turned.radius);
    }

    #[test]
    fn sheared_transforms_keep_the_whole_mesh_in_the_sphere() {
        // A non-uniform parent scale times a rotated child (S·R), as a scene hierarchy builds
        // it: the columns are 57.7, 2 and 57.7 long, but the matrix stretches some directions
        // 80 times.
        let transform = Mat4::from_translation(Vec3::new(0.0, 0.0, -72.0))
            * Mat4::from_scale(Vec3::new(16.0, 2.0, 80.0))
            * Mat4::from_rotation_y(45f32.to_radians());
        let cube = crate::procedural::cube(1.0);
        let sphere = Sphere::around(&cube.positions)
            .expect("points")
            .transformed(&transform);
        let corners: Vec<Vec3> = cube
            .positions
            .iter()
            .map(|&p| transform.transform_point3(Vec3::from(p)))
            .collect();
        for corner in &corners {
            assert!(
                corner.distance(sphere.center) <= sphere.radius * (1.0 + 1e-5),
                "{corner} lies outside the sphere of radius {}",
                sphere.radius
            );
        }
        // The nearest corner is 15.4 m in front of a camera whose far plane is at 20 m: the
        // box is visible next to the far plane and must not be culled.
        let nearest = corners.iter().map(|c| c.z).fold(f32::MIN, f32::max);
        assert!((nearest + 15.43).abs() < 0.01, "{nearest}");
        let camera = Camera {
            near: 0.1,
            far: 20.0,
            ..Camera::look_at(Vec3::ZERO, Vec3::NEG_Z)
        };
        let frustum = Frustum::from_view_projection(&camera.view_projection(16.0 / 9.0));
        assert!(frustum.intersects(&sphere), "radius {}", sphere.radius);
    }

    #[test]
    fn frustum_keeps_what_the_camera_sees() {
        let camera = Camera {
            near: 0.1,
            far: 100.0,
            ..Camera::look_at(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO)
        };
        let frustum = Frustum::from_view_projection(&camera.view_projection(16.0 / 9.0));
        let at = |x: f32, y: f32, z: f32, radius: f32| Sphere {
            center: Vec3::new(x, y, z),
            radius,
        };
        assert!(frustum.intersects(&at(0.0, 0.0, 0.0, 0.5)), "in front");
        assert!(!frustum.intersects(&at(0.0, 0.0, 10.0, 1.0)), "behind");
        assert!(
            !frustum.intersects(&at(50.0, 0.0, 0.0, 1.0)),
            "far to the right"
        );
        assert!(frustum.intersects(&at(5.0, 0.0, 0.0, 3.0)), "partly inside");
        assert!(
            !frustum.intersects(&at(0.0, 0.0, -200.0, 10.0)),
            "beyond far"
        );
        assert!(frustum.intersects(&at(0.0, 0.0, -90.0, 1.0)), "before far");
        assert!(
            !frustum.intersects(&at(0.0, 0.0, 4.95, 0.01)),
            "before near"
        );
        assert!(!frustum.intersects(&at(0.0, 30.0, 0.0, 1.0)), "above");
    }

    #[test]
    fn orthographic_frustums_are_boxes() {
        // x, y in [-2, 2], depth from distance 1 (z = 1) to 9 (z = 0) along -Z.
        let projection = Mat4::from_cols_array(&[
            0.5, 0.0, 0.0, 0.0, //
            0.0, 0.5, 0.0, 0.0, //
            0.0, 0.0, 0.125, 0.0, //
            0.0, 0.0, 1.125, 1.0,
        ]);
        let frustum = Frustum::from_view_projection(&projection);
        let at = |z: f32| Sphere {
            center: Vec3::new(1.5, -1.5, z),
            radius: 0.1,
        };
        assert!(frustum.intersects(&at(-5.0)));
        assert!(!frustum.intersects(&at(-0.5)), "before near");
        assert!(!frustum.intersects(&at(-9.5)), "beyond far");
        assert!(!frustum.intersects(&Sphere {
            center: Vec3::new(2.5, 0.0, -5.0),
            radius: 0.1,
        }));
    }
}
