//! Cascaded shadow maps of the sun (ADR-0029): practical splits, the stable bounding sphere of
//! each frustum slice, texel snapping in a fixed light space and the orthographic reverse-Z
//! matrices. Pure functions of the camera, the sun and the casters, tested without a GPU.

use ferro_core::math::{Mat4, Vec3, Vec4};

use crate::culling::Sphere;
use crate::scene::Camera;
use crate::settings::ShadowSettings;

/// Granularity of the cascade radius (1/16 m): rounding up keeps the texel size identical
/// between frames despite float noise.
const RADIUS_STEP: f32 = 16.0;
/// Texels around the sphere inside each cascade map: room for the snapping (under one texel)
/// and the PCF kernel, so a slice is always sampled from its own cascade.
const MARGIN_TEXELS: f32 = 8.0;

/// The fixed orientation of light space: looks along the sun's direction with +Y (or +Z for a
/// sun near the zenith) up, origin at the world origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LightBasis {
    pub right: Vec3,
    pub up: Vec3,
    /// Direction the light travels: distances along it grow away from the sun.
    pub forward: Vec3,
}

impl LightBasis {
    /// The basis of a sun travelling along `direction` (need not be unit).
    pub(crate) fn new(direction: Vec3) -> Self {
        let forward = direction.normalize_or(Vec3::NEG_Y);
        let reference = if forward.y.abs() > 0.99 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        let right = forward.cross(reference).normalize();
        let up = right.cross(forward);
        Self { right, up, forward }
    }

    /// `point` in light space: x right, y up, z the distance along the light.
    pub(crate) fn project(&self, point: Vec3) -> Vec3 {
        Vec3::new(
            self.right.dot(point),
            self.up.dot(point),
            self.forward.dot(point),
        )
    }
}

/// One cascade: what the shadow pass renders and the forward pass samples.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Cascade {
    /// World to the cascade's clip space: x and y in [-1, 1], depth 1 towards the sun and 0
    /// at the back of the sphere (reverse-Z, ADR-0021).
    pub view_proj: Mat4,
    /// Size of one shadow-map texel in meters.
    pub texel: f32,
    /// Depth covered by the projection, in meters along the light.
    pub depth_range: f32,
    /// Bounding sphere of the camera slice.
    pub sphere: Sphere,
    /// Center of the sphere in light space after snapping (x, y) and its distance (z).
    pub center: Vec3,
    /// Camera distances of the slice this cascade was built for.
    pub split: (f32, f32),
    /// Indices of the casters (in the order given) that can shadow this cascade.
    pub casters: Vec<usize>,
}

impl Cascade {
    /// Depth bias of `texels` shadow-map texels in the cascade's depth units.
    pub(crate) fn depth_bias(&self, texels: f32) -> f32 {
        texels * self.texel / self.depth_range
    }

    /// Whether `point` projects inside the cascade's map and depth range.
    #[cfg(test)]
    pub(crate) fn contains(&self, point: Vec3) -> bool {
        let clip = self.view_proj * point.extend(1.0);
        clip.x.abs() <= 1.0 + 1e-4
            && clip.y.abs() <= 1.0 + 1e-4
            && (-1e-4..=1.0 + 1e-4).contains(&clip.z)
    }
}

/// Camera distance where cascade `i` of `count` starts (cascade `i - 1` ends), from `near` at
/// `i = 0` to `far` at `i = count`: the "practical" blend of logarithmic and uniform splits
/// (ADR-0029).
fn split_distance(near: f32, far: f32, count: u32, lambda: f32, i: u32) -> f32 {
    let count = count.max(1);
    // The ends are exact: near and far themselves.
    if i == 0 {
        return near;
    }
    if i >= count {
        return far;
    }
    let t = i as f32 / count as f32;
    let logarithmic = near * (far / near).powf(t);
    let uniform = near + (far - near) * t;
    lambda * logarithmic + (1.0 - lambda) * uniform
}

/// Camera distances where the cascades start and end (`count + 1` values from `near` to
/// `far`): see [`split_distance`].
#[cfg(test)]
pub(crate) fn split_distances(near: f32, far: f32, count: u32, lambda: f32) -> Vec<f32> {
    (0..=count.max(1))
        .map(|i| split_distance(near, far, count, lambda, i))
        .collect()
}

/// Distance along the view axis of the center and the radius of the smallest sphere around the
/// slice of a symmetric frustum between `near` and `far`, where `k` is the tangent of the angle
/// between the axis and a corner ray. Depends only on the slice, never on the camera's
/// orientation: the key to stable cascades.
pub(crate) fn slice_sphere(near: f32, far: f32, k: f32) -> (f32, f32) {
    let k2 = k * k;
    if k2 >= (far - near) / (far + near) {
        // The far corners alone decide: center on the far plane.
        (far, far * k)
    } else {
        let center = 0.5 * (far + near) * (1.0 + k2);
        let radius = 0.5
            * ((far - near).powi(2)
                + 2.0 * (far * far + near * near) * k2
                + (far + near).powi(2) * k2 * k2)
                .sqrt();
        (center, radius)
    }
}

/// The cascades of `camera` (rendering at `aspect` = width / height) for a sun travelling along
/// `sun_direction`, with `casters` the world bounding spheres of the shadow casters. Empty when
/// shadows are off or the shadow distance does not reach past the near plane.
#[cfg(test)]
pub(crate) fn build(
    camera: &Camera,
    aspect: f32,
    sun_direction: Vec3,
    settings: &ShadowSettings,
    casters: &[Sphere],
) -> Vec<Cascade> {
    let mut cascades = Vec::new();
    let mut projected = Vec::new();
    let view = CascadeView {
        camera,
        aspect,
        sun_direction,
        settings,
    };
    build_into(&mut cascades, &mut projected, &view, casters);
    cascades
}

/// What the cascades of a frame are built for: the camera rendering at `aspect` (width /
/// height), the direction the sun travels and the shadow settings.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CascadeView<'a> {
    pub camera: &'a Camera,
    pub aspect: f32,
    pub sun_direction: Vec3,
    pub settings: &'a ShadowSettings,
}

/// [`build`] into `cascades`, replacing what it held; `projected` is working space. The lists
/// (the casters of every cascade included) keep their capacity from frame to frame.
pub(crate) fn build_into(
    cascades: &mut Vec<Cascade>,
    projected: &mut Vec<Vec3>,
    view: &CascadeView<'_>,
    casters: &[Sphere],
) {
    let CascadeView {
        camera,
        aspect,
        sun_direction,
        settings,
    } = *view;
    let count = settings.active_cascades();
    let far = settings.distance.min(camera.far);
    if count == 0 || far <= camera.near {
        cascades.clear();
        return;
    }
    let split = |i| split_distance(camera.near, far, count, settings.split_lambda, i);
    let tan_half = (camera.fov_y_degrees.to_radians() * 0.5).tan();
    let k = tan_half * (1.0 + aspect * aspect).sqrt();
    let eye = camera.transform.translation;
    let view_axis = camera.transform.rotation.normalize() * Vec3::NEG_Z;
    let basis = LightBasis::new(sun_direction);
    let resolution = settings.resolution as f32;
    projected.clear();
    projected.extend(casters.iter().map(|s| basis.project(s.center)));

    cascades.truncate(count as usize);
    cascades.resize_with(count as usize, Cascade::default);
    for (i, cascade) in (0..count).zip(cascades.iter_mut()) {
        let (start, end) = (split(i), split(i + 1));
        let (distance, radius) = slice_sphere(start, end, k);
        let radius = (radius * RADIUS_STEP).ceil() / RADIUS_STEP;
        let sphere = Sphere {
            center: eye + view_axis * distance,
            radius,
        };
        let texel = 2.0 * radius / (resolution - 2.0 * MARGIN_TEXELS);
        let half = radius + MARGIN_TEXELS * texel;
        let light = basis.project(sphere.center);
        let snap = |v: f32| (v / texel).floor() * texel;
        let center = Vec3::new(snap(light.x), snap(light.y), light.z);
        let back = center.z + radius;
        let mut front = center.z - radius;
        cascade.casters.clear();
        for (index, (caster, p)) in casters.iter().zip(projected.iter()).enumerate() {
            let reach = half + caster.radius;
            let overlaps = (p.x - center.x).abs() <= reach
                && (p.y - center.y).abs() <= reach
                && p.z - caster.radius <= back;
            if overlaps {
                front = front.min(p.z - caster.radius);
                cascade.casters.push(index);
            }
        }
        let depth_range = back - front;
        cascade.view_proj = projection(&basis, center, half, back, depth_range);
        cascade.texel = texel;
        cascade.depth_range = depth_range;
        cascade.sphere = sphere;
        cascade.center = center;
        cascade.split = (start, end);
    }
}

/// The orthographic reverse-Z matrix of a cascade: `(x - cx) / half`, `(y - cy) / half` and
/// depth `(back - z) / range` in light space.
fn projection(basis: &LightBasis, center: Vec3, half: f32, back: f32, range: f32) -> Mat4 {
    let row = |axis: Vec3, scale: f32, offset: f32| (axis * scale).extend(offset);
    let rows = [
        row(basis.right, 1.0 / half, -center.x / half),
        row(basis.up, 1.0 / half, -center.y / half),
        row(basis.forward, -1.0 / range, back / range),
        Vec4::W,
    ];
    Mat4::from_cols(rows[0], rows[1], rows[2], rows[3]).transpose()
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Quat, Vec3};

    use super::{LightBasis, build, slice_sphere, split_distances};
    use crate::culling::Sphere;
    use crate::scene::Camera;
    use crate::settings::ShadowSettings;

    const ASPECT: f32 = 16.0 / 9.0;

    fn camera(eye: Vec3, target: Vec3) -> Camera {
        Camera {
            fov_y_degrees: 70.0,
            near: 0.1,
            far: 500.0,
            ..Camera::look_at(eye, target)
        }
    }

    fn sun() -> Vec3 {
        Vec3::new(-0.4, -1.0, -0.3)
    }

    /// Points of the camera frustum between `near` and `far`: the corners of a few slices and
    /// points inside them.
    fn frustum_points(camera: &Camera, near: f32, far: f32) -> Vec<Vec3> {
        let tan = (camera.fov_y_degrees.to_radians() * 0.5).tan();
        let mut points = Vec::new();
        for i in 0..=8 {
            let d = near + (far - near) * i as f32 / 8.0;
            for (sx, sy) in [
                (-1.0, -1.0),
                (1.0, -1.0),
                (1.0, 1.0),
                (-1.0, 1.0),
                (0.3, -0.6),
                (0.0, 0.0),
            ] {
                let local = Vec3::new(sx * tan * ASPECT * d, sy * tan * d, -d);
                points.push(camera.transform.translation + camera.transform.rotation * local);
            }
        }
        points
    }

    #[test]
    fn splits_blend_uniform_and_logarithmic() {
        let uniform = split_distances(1.0, 9.0, 4, 0.0);
        assert_eq!(uniform, vec![1.0, 3.0, 5.0, 7.0, 9.0]);
        let log = split_distances(1.0, 16.0, 4, 1.0);
        for (value, expected) in log.iter().zip([1.0, 2.0, 4.0, 8.0, 16.0]) {
            assert!((value - expected).abs() < 1e-4, "{log:?}");
        }
        let practical = split_distances(0.1, 60.0, 4, 0.8);
        assert!(practical.windows(2).all(|w| w[1] > w[0]));
        assert_eq!((practical[0], practical[4]), (0.1, 60.0));
    }

    #[test]
    fn slice_spheres_contain_their_corners() {
        for (near, far, k) in [
            (0.1, 2.0, 0.9),
            (2.0, 10.0, 0.9),
            (10.0, 60.0, 0.2),
            (1.0, 1.5, 2.0),
        ] {
            let (center, radius) = slice_sphere(near, far, k);
            for (d, r) in [(near, near * k), (far, far * k)] {
                let distance = ((d - center).powi(2) + r * r).sqrt();
                assert!(
                    distance <= radius + 1e-4,
                    "({near}, {far}, {k}): {distance} > {radius}"
                );
            }
        }
    }

    #[test]
    fn cascades_cover_the_view_frustum() {
        let settings = ShadowSettings::default();
        for (eye, target) in [
            (Vec3::new(0.0, 1.7, 0.0), Vec3::new(0.0, 1.7, -10.0)),
            (Vec3::new(4.0, 1.7, -3.0), Vec3::new(-6.0, 0.5, 4.0)),
            (Vec3::new(0.0, 20.0, 0.0), Vec3::new(0.1, 0.0, 0.0)),
        ] {
            let camera = camera(eye, target);
            let cascades = build(&camera, ASPECT, sun(), &settings, &[]);
            assert_eq!(cascades.len(), 4);
            for cascade in &cascades {
                let (near, far) = cascade.split;
                for point in frustum_points(&camera, near, far) {
                    assert!(
                        cascade.contains(point),
                        "{point} outside its cascade {:?}",
                        cascade.split
                    );
                }
            }
            // Together they reach the shadow distance, and each is at least as coarse as the one
            // before.
            assert_eq!(cascades[3].split.1, settings.distance);
            assert!(cascades.windows(2).all(|w| w[1].texel >= w[0].texel));
        }
    }

    #[test]
    fn cascades_do_not_change_size_when_the_camera_turns() {
        let settings = ShadowSettings::default();
        let eye = Vec3::new(1.0, 1.7, 2.0);
        let base = build(
            &camera(eye, eye + Vec3::NEG_Z),
            ASPECT,
            sun(),
            &settings,
            &[],
        );
        for yaw in [10.0_f32, 45.0, 133.0, 270.0] {
            let mut turned = camera(eye, eye + Vec3::NEG_Z);
            turned.transform.rotation =
                Quat::from_rotation_y(yaw.to_radians()) * turned.transform.rotation;
            let cascades = build(&turned, ASPECT, sun(), &settings, &[]);
            for (a, b) in base.iter().zip(&cascades) {
                assert_eq!(a.sphere.radius, b.sphere.radius, "yaw {yaw}");
                assert_eq!(a.texel, b.texel);
            }
        }
    }

    #[test]
    fn cascade_centers_snap_to_whole_texels() {
        let settings = ShadowSettings::default();
        let mut previous: Option<Vec<super::Cascade>> = None;
        for step in 0..20 {
            let eye = Vec3::new(step as f32 * 0.013, 1.7, step as f32 * -0.021);
            let cascades = build(
                &camera(eye, eye + Vec3::new(0.3, -0.1, -1.0)),
                ASPECT,
                sun(),
                &settings,
                &[],
            );
            for cascade in &cascades {
                for v in [cascade.center.x, cascade.center.y] {
                    let texels = v / cascade.texel;
                    assert!((texels - texels.round()).abs() < 1e-3, "{texels} texels");
                }
            }
            if let Some(previous) = &previous {
                for (a, b) in previous.iter().zip(&cascades) {
                    // The map moves by whole texels: a world point keeps its sub-texel position.
                    let shift = (b.center - a.center) / a.texel;
                    assert!((shift.x - shift.x.round()).abs() < 1e-3);
                    assert!((shift.y - shift.y.round()).abs() < 1e-3);
                }
            }
            previous = Some(cascades);
        }
    }

    #[test]
    fn casters_between_the_sun_and_the_cascade_extend_its_depth() {
        let settings = ShadowSettings {
            cascades: 1,
            distance: 10.0,
            ..ShadowSettings::default()
        };
        let camera = camera(Vec3::new(0.0, 1.7, 0.0), Vec3::new(0.0, 1.0, -5.0));
        let alone = build(&camera, ASPECT, Vec3::NEG_Y, &settings, &[]);
        let sphere = alone[0].sphere;
        // A tall pillar far above the cascade, and something far to the side.
        let above = Sphere {
            center: sphere.center + Vec3::Y * 40.0,
            radius: 1.0,
        };
        let aside = Sphere {
            center: sphere.center + Vec3::X * 100.0,
            radius: 1.0,
        };
        let behind = Sphere {
            center: sphere.center - Vec3::Y * 50.0,
            radius: 1.0,
        };
        let with = build(
            &camera,
            ASPECT,
            Vec3::NEG_Y,
            &settings,
            &[above, aside, behind],
        );
        assert_eq!(
            with[0].casters,
            vec![0],
            "only the caster above can shadow it"
        );
        // Alone the depth spans the sphere (2R); with the pillar it reaches 41 m above the
        // center: R + 41.
        let radius = alone[0].depth_range / 2.0;
        assert!((with[0].depth_range - (radius + 41.0)).abs() < 1e-3);
        assert!(with[0].contains(above.center), "the caster is not clipped");
        assert!(with[0].depth_bias(1.0) > 0.0);
    }

    #[test]
    fn no_cascades_without_shadows_or_distance() {
        let camera = camera(Vec3::ZERO, Vec3::NEG_Z);
        assert!(build(&camera, ASPECT, sun(), &ShadowSettings::disabled(), &[]).is_empty());
        let short = ShadowSettings {
            distance: 0.05,
            ..ShadowSettings::default()
        };
        assert!(build(&camera, ASPECT, sun(), &short, &[]).is_empty());
    }

    #[test]
    fn light_basis_is_orthonormal_even_for_a_vertical_sun() {
        for direction in [sun(), Vec3::NEG_Y, Vec3::new(0.0, -1.0, 0.001), Vec3::X] {
            let basis = LightBasis::new(direction);
            for (a, b) in [
                (basis.right, basis.up),
                (basis.up, basis.forward),
                (basis.right, basis.forward),
            ] {
                assert!(a.dot(b).abs() < 1e-5);
            }
            assert!(
                (basis.right.cross(basis.up) + basis.forward).length() < 1e-5,
                "right-handed, looking along forward"
            );
            let p = basis.project(direction.normalize() * 3.0);
            assert!((p.z - 3.0).abs() < 1e-4);
        }
    }
}
