//! Cameras and light of the preview (ADR-0133): every view looks at the center of LOD0 from its
//! own direction, as close as its vertices allow, and the sun follows the camera.

use ferro_assets::pipeline::PreviewView;
use ferro_core::math::Vec3;
use ferro_render::{Camera, Sun};

/// Vertical field of view of every view, in degrees (little perspective distortion).
pub const FOV_Y_DEGREES: f32 = 30.0;
/// Fraction of the (square) image the model may fill.
const FILL: f32 = 0.9;
/// Irradiance of the sun.
const SUN_INTENSITY: f32 = 3.5;

/// The vertices of a model and the cameras that frame them.
#[derive(Debug, Clone, PartialEq)]
pub struct Framing {
    /// Center of the vertices' box: every camera looks at it.
    center: Vec3,
    points: Vec<Vec3>,
}

impl Framing {
    /// The framing of `points`, or `None` if there is no finite point.
    pub fn new(points: impl IntoIterator<Item = [f32; 3]>) -> Option<Self> {
        let points: Vec<Vec3> = points
            .into_iter()
            .map(Vec3::from_array)
            .filter(|point| point.is_finite())
            .collect();
        let first = *points.first()?;
        let (min, max) = points
            .iter()
            .fold((first, first), |(min, max), &p| (min.min(p), max.max(p)));
        Some(Self {
            center: (min + max) * 0.5,
            points,
        })
    }

    /// Unit vector from the model towards the camera of `view`: the front of a glTF model
    /// faces +Z, the side view looks at its right (+X), the three-quarter view (also the base
    /// of the wireframe and albedo views) comes from the front-right, 30 degrees above.
    pub fn direction(view: PreviewView) -> Vec3 {
        match view {
            PreviewView::Front => Vec3::Z,
            PreviewView::Side => Vec3::X,
            PreviewView::Back => Vec3::NEG_Z,
            PreviewView::ThreeQuarter | PreviewView::Wireframe | PreviewView::Albedo => {
                let (sin, cos) = 30_f32.to_radians().sin_cos();
                let across = cos * std::f32::consts::FRAC_1_SQRT_2;
                Vec3::new(across, sin, across)
            }
        }
    }

    /// The camera looking at the center from `direction`, at the smallest distance where every
    /// vertex fits in [`FILL`] of a square image, with near and far planes around the model.
    pub fn camera(&self, direction: Vec3) -> Camera {
        let center = self.center;
        let direction = direction.normalize_or(Vec3::Z);
        let mut camera = Camera::look_at(center + direction, center);
        let (right, up, forward) = (
            camera.transform.right(),
            camera.transform.up(),
            camera.transform.forward(),
        );
        let slope = (FOV_Y_DEGREES.to_radians() * 0.5).tan() * FILL;
        let mut distance: f32 = 0.0;
        let mut radius: f32 = 0.0;
        for &point in &self.points {
            let offset = point - center;
            radius = radius.max(offset.length());
            // At distance d the point is d + offset·forward in front of the camera and must
            // stay within the slope on both screen axes.
            let across = offset.dot(right).abs().max(offset.dot(up).abs());
            distance = distance.max(across / slope - offset.dot(forward));
        }
        // A flat model (a poster seen edge-on) still needs a camera outside it.
        let distance = distance.max(radius * 1.05).max(1e-3);
        camera.transform.translation = center - forward * distance;
        camera.fov_y_degrees = FOV_Y_DEGREES;
        camera.near = ((distance - radius) * 0.9).max(distance * 0.01);
        camera.far = (distance + radius) * 1.1 + 0.01;
        camera
    }
}

/// A white sun that follows `camera`: from the upper left, behind the viewer, so every view is
/// lit the same way, with enough side light to show the shape.
pub fn sun(camera: &Camera) -> Sun {
    let transform = &camera.transform;
    let to_sun = -transform.forward() * 0.55 + transform.up() * 0.65 - transform.right() * 0.55;
    Sun {
        direction: -to_sun.normalize_or(Vec3::Y),
        color: [1.0; 3],
        intensity: SUN_INTENSITY,
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::pipeline::PreviewView;
    use ferro_core::math::Vec3;

    use super::{FILL, Framing, sun};

    fn project(camera: &ferro_render::Camera, point: Vec3) -> Vec3 {
        let clip = camera.view_projection(1.0) * point.extend(1.0);
        clip.truncate() / clip.w
    }

    /// The corners of a box.
    fn corners(min: [f32; 3], max: [f32; 3]) -> Vec<[f32; 3]> {
        (0..8)
            .map(|i| {
                [
                    if i & 1 == 0 { min[0] } else { max[0] },
                    if i & 2 == 0 { min[1] } else { max[1] },
                    if i & 4 == 0 { min[2] } else { max[2] },
                ]
            })
            .collect()
    }

    #[test]
    fn every_vertex_fits_and_one_touches_the_frame() {
        // A tall box with its pivot at the base, as the pipeline writes models.
        let points = corners([-0.3, 0.0, -0.2], [0.3, 1.8, 0.2]);
        let framing = Framing::new(points.clone()).expect("points");
        for view in PreviewView::ALL {
            let camera = framing.camera(Framing::direction(view));
            let mut widest: f32 = 0.0;
            for &point in &points {
                let ndc = project(&camera, Vec3::from_array(point));
                assert!(
                    ndc.x.abs() <= FILL + 1e-4 && ndc.y.abs() <= FILL + 1e-4,
                    "{view:?}"
                );
                assert!(
                    ndc.z > 0.0 && ndc.z < 1.0,
                    "between the planes: {view:?} {ndc}"
                );
                widest = widest.max(ndc.x.abs()).max(ndc.y.abs());
            }
            assert!(
                (widest - FILL).abs() < 1e-3,
                "{view:?}: as close as possible"
            );
            let center = project(&camera, Vec3::new(0.0, 0.9, 0.0));
            assert!(center.x.abs() < 1e-4 && center.y.abs() < 1e-4, "{view:?}");
        }
        assert_eq!(Framing::new([[f32::NAN; 3]]), None);
    }

    #[test]
    fn views_come_from_their_side_and_the_sun_from_behind_the_viewer() {
        let framing = Framing::new(corners([-0.5; 3], [0.5; 3])).expect("points");
        let front = framing.camera(Framing::direction(PreviewView::Front));
        assert!(front.transform.translation.z > 1.0, "the front faces +Z");
        assert!(front.transform.forward().abs_diff_eq(Vec3::NEG_Z, 1e-5));
        let side = framing.camera(Framing::direction(PreviewView::Side));
        assert!(side.transform.forward().abs_diff_eq(Vec3::NEG_X, 1e-5));
        let back = framing.camera(Framing::direction(PreviewView::Back));
        assert!(back.transform.forward().abs_diff_eq(Vec3::Z, 1e-5));
        let three = framing.camera(Framing::direction(PreviewView::ThreeQuarter));
        let eye = three.transform.translation;
        assert!(
            eye.x > 0.0 && eye.y > 0.0 && eye.z > 0.0,
            "front-right, above: {eye}"
        );
        for camera in [front, side, back, three] {
            let light = sun(&camera);
            let to_sun = -light.direction.normalize();
            assert!(
                to_sun.dot(camera.transform.forward()) < 0.0,
                "behind the viewer"
            );
            assert!(to_sun.dot(camera.transform.up()) > 0.0, "above");
            assert!(to_sun.dot(camera.transform.right()) < 0.0, "from the left");
            // The faces turned to the camera are lit.
            let facing = -camera.transform.forward();
            assert!(facing.dot(to_sun) > 0.5);
        }
    }

    #[test]
    fn flat_models_still_get_a_camera_outside_them() {
        let poster = Framing::new(corners([-0.5, 0.0, 0.0], [0.5, 1.5, 0.0])).expect("points");
        let side = poster.camera(Framing::direction(PreviewView::Side));
        assert!(side.transform.translation.x > 0.7, "{side:?}");
        assert!(side.near > 0.0 && side.far > side.near);
    }
}
