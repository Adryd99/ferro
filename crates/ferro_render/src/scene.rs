//! Per-frame input of the renderer: camera, lights and instances as plain data (ADR-0020).

use ferro_core::Transform;
use ferro_core::math::{Mat3, Mat4, Quat, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::error::RenderError;
use crate::handle::{MaterialHandle, MeshHandle};

/// Perspective camera: looks along -Z of its transform with +Y up; the scale is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    /// Position and orientation in world space.
    pub transform: Transform,
    /// Vertical field of view in degrees (between 0 and 180, exclusive).
    pub fov_y_degrees: f32,
    /// Distance of the near plane in meters (> 0).
    pub near: f32,
    /// Distance of the far plane in meters (> near).
    pub far: f32,
}

impl Default for Camera {
    /// At the origin looking along -Z, 70° vertical field of view, 5 cm to 1 km.
    fn default() -> Self {
        Self {
            transform: Transform::IDENTITY,
            fov_y_degrees: 70.0,
            near: 0.05,
            far: 1000.0,
        }
    }
}

impl Camera {
    /// A default camera at `eye` looking at `target` (+Y up). If `target` is straight above or
    /// below `eye`, the camera looks along -Z.
    pub fn look_at(eye: Vec3, target: Vec3) -> Self {
        let forward = (target - eye).normalize_or(Vec3::NEG_Z);
        let rotation = match forward.cross(Vec3::Y).try_normalize() {
            // Camera basis: +X right, +Y up, -Z forward.
            Some(right) => {
                let up = right.cross(forward);
                Quat::from_mat3(&Mat3::from_cols(right, up, -forward)).normalize()
            }
            None => Quat::from_rotation_arc(Vec3::NEG_Z, forward),
        };
        Self {
            transform: Transform {
                translation: eye,
                rotation,
                scale: Vec3::ONE,
            },
            ..Self::default()
        }
    }

    /// World-to-view matrix (the inverse of the camera's rotation and translation).
    pub fn view_matrix(&self) -> Mat4 {
        let rotation = self.transform.rotation.normalize();
        Mat4::from_quat(rotation.conjugate()) * Mat4::from_translation(-self.transform.translation)
    }

    /// View-to-clip matrix for `aspect` = width / height, with reverse-Z depth (ADR-0021):
    /// the near plane maps to depth 1 and the far plane to depth 0 (right-handed view space,
    /// `[0, 1]` clip depth as in WebGPU).
    pub fn projection_matrix(&self, aspect: f32) -> Mat4 {
        let focal = 1.0 / (self.fov_y_degrees.to_radians() * 0.5).tan();
        let range = self.far - self.near;
        Mat4::from_cols(
            Vec4::new(focal / aspect, 0.0, 0.0, 0.0),
            Vec4::new(0.0, focal, 0.0, 0.0),
            Vec4::new(0.0, 0.0, self.near / range, -1.0),
            Vec4::new(0.0, 0.0, self.far * self.near / range, 0.0),
        )
    }

    /// World-to-clip matrix.
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection_matrix(aspect) * self.view_matrix()
    }

    /// Fails with the offending field if the camera cannot produce a valid projection.
    pub fn validate(&self) -> Result<(), RenderError> {
        let fov = self.fov_y_degrees;
        if !(fov.is_finite() && fov > 0.0 && fov < 180.0) {
            return Err(invalid(
                "camera.fov_y_degrees",
                "degrees between 0 and 180",
                fov,
            ));
        }
        if !(self.near.is_finite() && self.near > 0.0) {
            return Err(invalid("camera.near", "a distance > 0", self.near));
        }
        if !(self.far.is_finite() && self.far > self.near) {
            return Err(invalid(
                "camera.far",
                format!("a finite distance > near ({})", self.near),
                self.far,
            ));
        }
        let t = &self.transform;
        if !(t.translation.is_finite() && t.rotation.is_finite() && t.rotation.length() > 1e-6) {
            return Err(invalid(
                "camera.transform",
                "a finite position and a non-zero rotation",
                format!("{:?} {:?}", t.translation, t.rotation),
            ));
        }
        Ok(())
    }
}

fn invalid(
    field: impl Into<String>,
    expected: impl Into<String>,
    found: impl std::fmt::Display,
) -> RenderError {
    RenderError::InvalidScene {
        field: field.into(),
        expected: expected.into(),
        found: found.to_string(),
    }
}

/// The directional sun light.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sun {
    /// Direction in which sunlight travels (from the sun towards the scene); need not be unit.
    pub direction: Vec3,
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`.
    pub intensity: f32,
}

impl Default for Sun {
    /// The sun of the design §5 example scene.
    fn default() -> Self {
        Self {
            direction: Vec3::new(-0.4, -1.0, -0.3),
            color: [1.0, 0.96, 0.9],
            intensity: 6.0,
        }
    }
}

impl Sun {
    /// Unit vector from a surface towards the sun.
    pub fn to_sun(&self) -> Vec3 {
        (-self.direction).normalize_or(Vec3::Y)
    }
}

/// Uniform ambient light, the same radiance from every direction (ADR-0025): a placeholder
/// until image-based lighting (M4).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ambient {
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`.
    pub intensity: f32,
}

impl Default for Ambient {
    /// A soft sky tint.
    fn default() -> Self {
        Self {
            color: [0.6, 0.7, 0.85],
            intensity: 0.5,
        }
    }
}

/// Procedural sky drawn behind the geometry (ADR-0024): a gradient from the horizon to the
/// zenith above the horizon, and to the ground color just below it. Equal colors give a
/// uniform background.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sky {
    /// Linear RGB radiance straight up.
    pub zenith: [f32; 3],
    /// Linear RGB radiance at the horizon.
    pub horizon: [f32; 3],
    /// Linear RGB radiance below the horizon.
    pub ground: [f32; 3],
    /// Multiplier of the three colors.
    pub intensity: f32,
}

impl Default for Sky {
    /// A clear day: deep blue above, light blue at the horizon, neutral gray-brown ground.
    fn default() -> Self {
        Self {
            zenith: [0.05, 0.20, 0.80],
            horizon: [0.42, 0.62, 1.00],
            ground: [0.24, 0.23, 0.21],
            intensity: 1.0,
        }
    }
}

impl Sky {
    /// A sky of one color everywhere (a plain background).
    pub fn uniform(color: [f32; 3]) -> Self {
        Self {
            zenith: color,
            horizon: color,
            ground: color,
            intensity: 1.0,
        }
    }

    /// The three colors multiplied by the intensity: zenith, horizon, ground.
    pub(crate) fn radiances(&self) -> [[f32; 3]; 3] {
        [self.zenith, self.horizon, self.ground].map(|c| c.map(|v| v * self.intensity))
    }
}

/// One mesh drawn with one material at one place.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RenderInstance {
    /// Mesh to draw.
    pub mesh: MeshHandle,
    /// Material to draw it with.
    pub material: MaterialHandle,
    /// Local-to-world matrix (e.g. `Transform::matrix()` of the entity).
    pub transform: Mat4,
}

/// Everything the renderer draws in one frame, rebuilt by the extract step (design §4).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RenderScene {
    /// Point of view.
    pub camera: Camera,
    /// Directional light.
    pub sun: Sun,
    /// Ambient light.
    pub ambient: Ambient,
    /// Background.
    pub sky: Sky,
    /// Meshes to draw.
    pub instances: Vec<RenderInstance>,
}

/// True if every channel and the intensity are finite and not negative.
fn valid_light(color: [f32; 3], intensity: f32) -> bool {
    color
        .iter()
        .chain([&intensity])
        .all(|v| v.is_finite() && *v >= 0.0)
}

impl RenderScene {
    /// Checks camera, lights, sky and instance transforms (handles are checked by the
    /// renderer).
    pub fn validate(&self) -> Result<(), RenderError> {
        self.camera.validate()?;
        if !(self.sun.direction.is_finite() && self.sun.direction.length() > 1e-6) {
            return Err(invalid(
                "sun.direction",
                "a finite non-zero vector",
                format!("{:?}", self.sun.direction),
            ));
        }
        let lights = [
            ("sun", self.sun.color, self.sun.intensity),
            ("ambient", self.ambient.color, self.ambient.intensity),
            ("sky.zenith", self.sky.zenith, self.sky.intensity),
            ("sky.horizon", self.sky.horizon, self.sky.intensity),
            ("sky.ground", self.sky.ground, self.sky.intensity),
        ];
        for (field, color, intensity) in lights {
            if !valid_light(color, intensity) {
                return Err(invalid(
                    field,
                    "a finite color and intensity, all >= 0",
                    format!("{color:?} x {intensity}"),
                ));
            }
        }
        if let Some((index, instance)) = self
            .instances
            .iter()
            .enumerate()
            .find(|(_, instance)| !instance.transform.is_finite())
        {
            return Err(invalid(
                format!("instances[{index}].transform"),
                "a finite matrix",
                format!("{:?}", instance.transform.to_cols_array()),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Vec3, Vec4};

    use super::{Camera, RenderScene, Sky, Sun};
    use crate::error::RenderError;

    fn project(camera: &Camera, point: Vec3) -> Vec3 {
        let clip = camera.view_projection(16.0 / 9.0) * point.extend(1.0);
        clip.truncate() / clip.w
    }

    #[test]
    fn reverse_z_maps_near_to_one_and_far_to_zero() {
        let camera = Camera {
            near: 0.1,
            far: 100.0,
            ..Camera::default()
        };
        let near = project(&camera, Vec3::new(0.0, 0.0, -0.1));
        let far = project(&camera, Vec3::new(0.0, 0.0, -100.0));
        let middle = project(&camera, Vec3::new(0.0, 0.0, -10.0));
        assert!((near.z - 1.0).abs() < 1e-5, "{near}");
        assert!(far.z.abs() < 1e-5, "{far}");
        assert!(middle.z > far.z && middle.z < near.z);
        assert!(near.x.abs() < 1e-6 && near.y.abs() < 1e-6, "on the axis");
    }

    #[test]
    #[allow(deprecated)]
    fn projection_equals_glam_with_swapped_planes() {
        let camera = Camera {
            fov_y_degrees: 60.0,
            near: 0.2,
            far: 300.0,
            ..Camera::default()
        };
        let glam = ferro_core::math::Mat4::perspective_rh(60f32.to_radians(), 1.5, 300.0, 0.2);
        assert!(camera.projection_matrix(1.5).abs_diff_eq(glam, 1e-6));
    }

    #[test]
    fn camera_looks_along_negative_z_with_y_up() {
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO);
        let center = project(&camera, Vec3::ZERO);
        assert!(center.x.abs() < 1e-5 && center.y.abs() < 1e-5);
        let up = project(&camera, Vec3::new(0.0, 1.0, 0.0));
        assert!(up.y > 0.1, "+Y is up on screen: {up}");
        let right = project(&camera, Vec3::new(1.0, 0.0, 0.0));
        assert!(right.x > 0.1, "+X is right on screen: {right}");
        let behind = camera.view_projection(1.0) * Vec4::new(0.0, 0.0, 10.0, 1.0);
        assert!(behind.w < 0.0, "points behind the camera have w < 0");
    }

    #[test]
    fn look_at_matches_the_transform_conventions() {
        let eye = Vec3::new(3.0, 2.0, 1.0);
        let camera = Camera::look_at(eye, Vec3::new(0.0, 1.0, -2.0));
        let forward = camera.transform.forward();
        let expected = (Vec3::new(0.0, 1.0, -2.0) - eye).normalize();
        assert!(
            forward.abs_diff_eq(expected, 1e-5),
            "{forward} vs {expected}"
        );
        assert!(camera.transform.right().y.abs() < 1e-5, "no roll");
        let down = Camera::look_at(Vec3::new(0.0, 5.0, 0.0), Vec3::ZERO);
        assert!(down.transform.forward().abs_diff_eq(Vec3::NEG_Y, 1e-5));
        let view_origin = down
            .view_matrix()
            .transform_point3(Vec3::new(0.0, 5.0, 0.0));
        assert!(view_origin.abs_diff_eq(Vec3::ZERO, 1e-5));
    }

    #[test]
    fn invalid_cameras_name_the_field() {
        let field = |camera: Camera| match camera.validate() {
            Err(RenderError::InvalidScene { field, .. }) => field,
            other => panic!("expected an invalid scene, got {other:?}"),
        };
        let base = Camera::default();
        assert!(base.validate().is_ok());
        assert_eq!(
            field(Camera {
                fov_y_degrees: 180.0,
                ..base
            }),
            "camera.fov_y_degrees"
        );
        assert_eq!(field(Camera { near: 0.0, ..base }), "camera.near");
        assert_eq!(field(Camera { far: 0.01, ..base }), "camera.far");
        let mut broken = base;
        broken.transform = Transform::from_translation(Vec3::new(f32::NAN, 0.0, 0.0));
        assert_eq!(field(broken), "camera.transform");
    }

    fn invalid_field(scene: &RenderScene) -> String {
        match scene.validate() {
            Err(RenderError::InvalidScene { field, .. }) => field,
            other => panic!("expected an invalid scene, got {other:?}"),
        }
    }

    #[test]
    fn scene_validation_finds_bad_lights_and_instances() {
        let base = RenderScene::default();
        assert!(base.validate().is_ok());
        let mut scene = base.clone();
        scene.sun.direction = Vec3::ZERO;
        assert_eq!(invalid_field(&scene), "sun.direction");
        let mut scene = base.clone();
        scene.sun.intensity = -1.0;
        assert_eq!(invalid_field(&scene), "sun");
        let mut scene = base.clone();
        scene.ambient.color[1] = f32::INFINITY;
        assert_eq!(invalid_field(&scene), "ambient");
        let mut scene = base.clone();
        scene.sky.ground = [0.1, -0.2, 0.1];
        assert_eq!(invalid_field(&scene), "sky.ground");
        let mut scene = base;
        scene.sky.intensity = f32::NAN;
        assert_eq!(invalid_field(&scene), "sky.zenith");
        assert!(
            Sun::default().to_sun().y > 0.0,
            "the default sun shines from above"
        );
    }

    #[test]
    fn sky_radiances_include_the_intensity() {
        let sky = Sky {
            intensity: 2.0,
            ..Sky::uniform([0.25, 0.5, 1.0])
        };
        assert_eq!(sky.radiances(), [[0.5, 1.0, 2.0]; 3]);
        let default = Sky::default();
        assert!(
            default.zenith[2] > default.zenith[0],
            "the zenith is blue: {:?}",
            default.zenith
        );
        assert!(default.horizon.iter().sum::<f32>() > default.zenith.iter().sum::<f32>());
    }

    #[test]
    fn scene_round_trips_through_json() {
        let scene = RenderScene::default();
        let json = serde_json::to_string(&scene).expect("json");
        let back: RenderScene = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, scene);
        // Scenes written before the sky existed still parse, with the default sky.
        let old: RenderScene = serde_json::from_str(r#"{"instances":[]}"#).expect("parse");
        assert_eq!(old.sky, Sky::default());
    }
}
