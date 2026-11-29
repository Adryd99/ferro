//! Rays and the watertight ray-triangle test of Woop, Benthin and Wald, "Watertight
//! Ray/Triangle Intersection" (JCGT 2013), used by the BVH (ADR-0190).
//!
//! The triangle is moved into a frame where the ray goes along +Z from the origin; the 2D edge
//! functions of shared edges are then exact negations of each other, so no ray slips between
//! two triangles. Edge functions that come out exactly zero are recomputed in `f64`.

use ferro_core::math::Vec3;

/// A ray with the precomputed shear of the watertight test.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
    /// `1 / direction` per axis for the box tests: `+∞` on a zero component of either sign, so
    /// that a ray lying in the plane of a slab is never cut by it (see [`box_entry`]).
    pub inv_direction: Vec3,
    /// Axes of the shear: `kz` is the largest component of the direction.
    kx: usize,
    ky: usize,
    kz: usize,
    /// Shear constants.
    sx: f32,
    sy: f32,
    sz: f32,
}

/// Where a ray meets a triangle: the distance along the direction and the barycentric weights
/// of the three vertices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TriangleHit {
    pub t: f32,
    pub barycentrics: [f32; 3],
}

impl Ray {
    /// A ray from `origin` along the non-zero `direction` (need not be unit: distances are in
    /// units of its length).
    pub(super) fn new(origin: Vec3, direction: Vec3) -> Self {
        let abs = direction.abs();
        let kz = if abs.x >= abs.y && abs.x >= abs.z {
            0
        } else if abs.y >= abs.z {
            1
        } else {
            2
        };
        let mut kx = (kz + 1) % 3;
        let mut ky = (kx + 1) % 3;
        // Keep the winding of the triangles in the sheared frame.
        if direction[kz] < 0.0 {
            std::mem::swap(&mut kx, &mut ky);
        }
        let dz = direction[kz];
        Self {
            origin,
            direction,
            // -0.0 + 0.0 is +0.0 and every other value stays as it is: 1 / -0.0 would be -∞,
            // and a ray along -0.0 on the plane of a slab would then miss the box.
            inv_direction: Vec3::ONE / (direction + Vec3::ZERO),
            kx,
            ky,
            kz,
            sx: direction[kx] / dz,
            sy: direction[ky] / dz,
            sz: 1.0 / dz,
        }
    }

    /// The intersection with triangle `vertices` at a distance in `(0, t_max)`, either face.
    pub(super) fn intersect(&self, vertices: &[Vec3; 3], t_max: f32) -> Option<TriangleHit> {
        let (kx, ky, kz) = (self.kx, self.ky, self.kz);
        let [a, b, c] = vertices.map(|v| v - self.origin);
        let ax = a[kx] - self.sx * a[kz];
        let ay = a[ky] - self.sy * a[kz];
        let bx = b[kx] - self.sx * b[kz];
        let by = b[ky] - self.sy * b[kz];
        let cx = c[kx] - self.sx * c[kz];
        let cy = c[ky] - self.sy * c[kz];
        let mut u = cx * by - cy * bx;
        let mut v = ax * cy - ay * cx;
        let mut w = bx * ay - by * ax;
        if u == 0.0 || v == 0.0 || w == 0.0 {
            let edge = |px: f32, py: f32, qx: f32, qy: f32| {
                (f64::from(px) * f64::from(qy) - f64::from(py) * f64::from(qx)) as f32
            };
            u = edge(cx, cy, bx, by);
            v = edge(ax, ay, cx, cy);
            w = edge(bx, by, ax, ay);
        }
        if (u < 0.0 || v < 0.0 || w < 0.0) && (u > 0.0 || v > 0.0 || w > 0.0) {
            return None;
        }
        let determinant = u + v + w;
        if determinant == 0.0 {
            return None;
        }
        let az = self.sz * a[kz];
        let bz = self.sz * b[kz];
        let cz = self.sz * c[kz];
        let inverse = 1.0 / determinant;
        let t = (u * az + v * bz + w * cz) * inverse;
        (t > 0.0 && t < t_max).then_some(TriangleHit {
            t,
            barycentrics: [u * inverse, v * inverse, w * inverse],
        })
    }
}

/// `1 + 2γ₃` with `γₙ = nε / (1 - nε)`: the margin that keeps the box tests conservative for
/// every rounding of the slab distances (PBRT, "Robust ray-bounds intersections").
const BOX_MARGIN: f32 = 1.0 + 2.0 * (3.0 * f32::EPSILON * 0.5) / (1.0 - 3.0 * f32::EPSILON * 0.5);

/// The distance where `ray` enters the box `min`..`max`, if it does before `t_max`. A ray
/// lying in the plane of a slab (0 × ∞ is NaN) is not limited by that slab, as in PBRT.
pub(super) fn box_entry(ray: &Ray, min: Vec3, max: Vec3, t_max: f32) -> Option<f32> {
    let (mut enter, mut exit) = (0.0f32, t_max);
    for axis in 0..3 {
        let mut near = (min[axis] - ray.origin[axis]) * ray.inv_direction[axis];
        let mut far = (max[axis] - ray.origin[axis]) * ray.inv_direction[axis];
        if near > far {
            std::mem::swap(&mut near, &mut far);
        }
        far *= BOX_MARGIN;
        // Comparisons with NaN are false: a NaN bound never narrows the interval.
        if near > enter {
            enter = near;
        }
        if far < exit {
            exit = far;
        }
        if enter > exit {
            return None;
        }
    }
    Some(enter)
}

/// The origin of a ray leaving a surface at `point` on the side of the unit normal `normal`:
/// moved by 256 ulp per coordinate along the normal (1/65 536 of it near the origin), which no
/// rounding of the hit point undoes (Wächter and Binder, "A Fast and Robust Method for Avoiding
/// Self-Intersection", Ray Tracing Gems, 2019).
pub(super) fn offset_origin(point: Vec3, normal: Vec3) -> Vec3 {
    const ORIGIN: f32 = 1.0 / 32.0;
    const FLOAT_SCALE: f32 = 1.0 / 65_536.0;
    const INT_SCALE: f32 = 256.0;
    let offset = |p: f32, n: f32| {
        if p.abs() < ORIGIN {
            p + FLOAT_SCALE * n
        } else {
            let ulps = (INT_SCALE * n) as i32;
            let bits = p.to_bits() as i32;
            let moved = if p < 0.0 {
                bits.wrapping_sub(ulps)
            } else {
                bits.wrapping_add(ulps)
            };
            f32::from_bits(moved as u32)
        }
    };
    Vec3::new(
        offset(point.x, normal.x),
        offset(point.y, normal.y),
        offset(point.z, normal.z),
    )
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{Ray, box_entry, offset_origin};

    const TRIANGLE: [Vec3; 3] = [
        Vec3::new(-1.0, -1.0, 0.0),
        Vec3::new(1.0, -1.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
    ];

    #[test]
    fn rays_hit_triangles_with_distance_and_barycentrics() {
        let ray = Ray::new(Vec3::new(0.0, 0.0, 2.0), Vec3::NEG_Z);
        let hit = ray.intersect(&TRIANGLE, f32::INFINITY).expect("a hit");
        assert_eq!(hit.t, 2.0);
        let [a, b, c] = hit.barycentrics;
        assert!((a + b + c - 1.0).abs() < 1e-6);
        let point = TRIANGLE[0] * a + TRIANGLE[1] * b + TRIANGLE[2] * c;
        assert!(point.abs_diff_eq(Vec3::ZERO, 1e-6), "{point}");
        // Both faces, any direction length, nothing beyond t_max or behind the origin.
        let back = Ray::new(Vec3::new(0.0, 0.0, -3.0), Vec3::new(0.0, 0.0, 2.0));
        assert_eq!(back.intersect(&TRIANGLE, 10.0).map(|h| h.t), Some(1.5));
        assert!(ray.intersect(&TRIANGLE, 1.5).is_none());
        let away = Ray::new(Vec3::new(0.0, 0.0, 2.0), Vec3::Z);
        assert!(away.intersect(&TRIANGLE, f32::INFINITY).is_none());
        let beside = Ray::new(Vec3::new(1.5, 0.0, 2.0), Vec3::NEG_Z);
        assert!(beside.intersect(&TRIANGLE, f32::INFINITY).is_none());
        let parallel = Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X);
        assert!(parallel.intersect(&TRIANGLE, f32::INFINITY).is_none());
    }

    #[test]
    fn rays_through_a_shared_edge_never_slip_through() {
        // Two triangles sharing the diagonal of a slanted quad; rays aimed exactly at points of
        // the diagonal (and next to it) always hit at least one of them.
        let quad = [
            Vec3::new(-1.0, -0.7, 0.3),
            Vec3::new(1.3, -1.0, -0.2),
            Vec3::new(0.9, 1.1, 0.4),
            Vec3::new(-1.2, 0.8, -0.1),
        ];
        let first = [quad[0], quad[1], quad[2]];
        let second = [quad[0], quad[2], quad[3]];
        let origin = Vec3::new(0.11, 0.07, 3.0);
        let mut misses = 0;
        for i in 0..=2000 {
            let s = i as f32 / 2000.0;
            let target = quad[0].lerp(quad[2], s);
            let ray = Ray::new(origin, target - origin);
            let hit = ray.intersect(&first, f32::INFINITY).is_some()
                || ray.intersect(&second, f32::INFINITY).is_some();
            if !hit && s > 0.0 && s < 1.0 {
                misses += 1;
            }
        }
        assert_eq!(misses, 0, "rays slipped between the triangles");
    }

    #[test]
    fn boxes_are_entered_conservatively() {
        let (min, max) = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let ray = Ray::new(Vec3::new(0.0, 0.0, -5.0), Vec3::Z);
        assert_eq!(box_entry(&ray, min, max, f32::INFINITY), Some(4.0));
        assert_eq!(box_entry(&ray, min, max, 3.0), None, "beyond t_max");
        let inside = Ray::new(Vec3::ZERO, Vec3::new(0.3, -0.2, 0.9));
        assert_eq!(box_entry(&inside, min, max, f32::INFINITY), Some(0.0));
        let behind = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::Z);
        assert_eq!(box_entry(&behind, min, max, f32::INFINITY), None);
        // A flat box (a planar triangle's bounds) is still hit, also by axis-aligned rays.
        let flat = Ray::new(Vec3::new(0.5, 3.0, 0.5), Vec3::NEG_Y);
        let entry = box_entry(
            &flat,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
            10.0,
        );
        assert_eq!(entry, Some(3.0));
        // A ray in the plane of a face, not moving across it (0 × ∞ is NaN), still enters,
        // also when the component it does not move along is -0.0 (as for a direction negated
        // from one with a zero component, or a direction at a pole of the strata).
        for origin in [
            Vec3::new(-1.0, 3.0, 0.0),
            Vec3::new(1.0, 3.0, 1.0),
            Vec3::new(1.0, 3.0, -1.0),
        ] {
            for direction in [
                Vec3::NEG_Y,
                Vec3::new(-0.0, -1.0, 0.0),
                Vec3::new(0.0, -1.0, -0.0),
                Vec3::new(-0.0, -1.0, -0.0),
            ] {
                let grazing = Ray::new(origin, direction);
                assert_eq!(
                    box_entry(&grazing, min, max, f32::INFINITY),
                    Some(2.0),
                    "{origin} along {direction:?}"
                );
            }
        }
        // Outside a slab a zero component of either sign still misses the box.
        for direction in [Vec3::NEG_Y, Vec3::new(-0.0, -1.0, -0.0)] {
            let beside = Ray::new(Vec3::new(1.5, 3.0, 0.0), direction);
            assert_eq!(box_entry(&beside, min, max, f32::INFINITY), None);
        }
    }

    #[test]
    fn offset_origins_leave_the_surface_on_the_normal_side() {
        for point in [
            Vec3::new(10.0, 0.0, -3.0),
            Vec3::new(-250.0, 1.0e-3, 0.0),
            Vec3::new(0.01, -0.02, 0.0),
        ] {
            let moved = offset_origin(point, Vec3::Y);
            assert!(moved.y > point.y, "{point} -> {moved}");
            assert_eq!((moved.x, moved.z), (point.x, point.z));
            let down = offset_origin(point, Vec3::NEG_Y);
            assert!(down.y < point.y);
        }
        let far = offset_origin(Vec3::new(100.0, 0.0, 0.0), Vec3::X);
        assert!(far.x > 100.0 && far.x - 100.0 < 0.01, "{far}");
    }
}
