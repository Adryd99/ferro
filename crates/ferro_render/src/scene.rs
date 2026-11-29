//! Per-frame input of the renderer: camera, lights, sky, environment, probes, instances,
//! particles and decals as plain data (ADR-0020, ADR-0102, ADR-0150, ADR-0153).

use ferro_core::Transform;
use ferro_core::math::{Mat3, Mat4, Quat, Vec3, Vec4};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::decals::{DecalAtlas, DecalDesc, DecalRing, MAX_DECALS};
use crate::error::RenderError;
use crate::handle::{EnvironmentHandle, MaterialHandle, MeshHandle, ProbeGridHandle};
use crate::lights::{Light, MAX_LIGHTS};
use crate::particles::ParticleInstance;

/// Perspective camera: looks along -Z of its transform with +Y up; the scale is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    /// A default camera at `eye` looking at `target`, without roll (+Y up on screen).
    ///
    /// If `target` equals `eye` the camera looks along -Z. If `target` is straight above or
    /// below `eye` the camera looks at it with the roll of the shortest rotation from -Z: screen
    /// up is then -Z looking down and +Z looking up.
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
        if !t.translation.is_finite() {
            return Err(invalid(
                "camera.transform.translation",
                "a finite position",
                format!("{:?}", t.translation),
            ));
        }
        if !(t.rotation.is_finite() && t.rotation.length() > 1e-6) {
            return Err(invalid(
                "camera.transform.rotation",
                "a finite, non-zero quaternion",
                format!("{:?}", t.rotation),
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
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Sun {
    /// Direction in which sunlight travels (from the sun towards the scene); need not be unit.
    #[schemars(with = "[f32; 3]")]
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

fn one() -> f32 {
    1.0
}

/// An HDR environment around the scene (ADR-0102): the background drawn behind the geometry
/// and the image-based light (diffuse irradiance and prefiltered reflections), from a map
/// created with [`crate::Renderer::add_environment`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// The environment map.
    pub map: EnvironmentHandle,
    /// Multiplier of the map's radiance, for the background and the light (>= 0).
    #[serde(default = "one")]
    pub intensity: f32,
    /// Rotation of the map around +Y in degrees, counterclockwise seen from above.
    #[serde(default)]
    pub rotation_degrees: f32,
}

impl Environment {
    /// `map` as it is: intensity 1, no rotation.
    pub fn new(map: EnvironmentHandle) -> Self {
        Self {
            map,
            intensity: 1.0,
            rotation_degrees: 0.0,
        }
    }

    fn validate(&self) -> Result<(), RenderError> {
        check_non_negative("environment.intensity", self.intensity)?;
        if !self.rotation_degrees.is_finite() {
            return Err(invalid(
                "environment.rotation_degrees",
                "finite degrees",
                self.rotation_degrees,
            ));
        }
        Ok(())
    }
}

/// Procedural sky (ADR-0024): a gradient from the horizon to the zenith above the horizon, and
/// to the ground color just below it. Equal colors give a uniform background. Without an
/// [`Environment`] it is the background and, baked like an HDR map, the indirect light of the
/// scene (ADR-0102).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    /// A clear day: blue above, pale blue at the horizon, neutral gray-brown ground. Baked as
    /// the default environment it is also the fill light of the shadows (ADR-0102), so it stays
    /// moderately saturated.
    fn default() -> Self {
        Self {
            zenith: [0.18, 0.34, 0.72],
            horizon: [0.55, 0.68, 0.90],
            ground: [0.28, 0.26, 0.23],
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

/// Largest outline width of a [`Highlight`], in pixels.
const MAX_OUTLINE_PX: f32 = 16.0;

/// The "enemy highlight" of design §6, switched on per instance by the game (ADR-0101): a tint
/// of the shaded color and an outline around the silhouette, both of `color`. `Transparent`
/// materials take the tint only: they get no outline.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Highlight {
    /// Linear RGB radiance of the tint and the outline (HDR values allowed).
    pub color: [f32; 3],
    /// How far the shaded color moves towards `color`, 0 to 1 (0 = no tint).
    pub tint: f32,
    /// Width of the outline in pixels, 0 to 16 (0 = no outline; ignored on `Transparent`
    /// materials).
    pub outline_px: f32,
}

impl Default for Highlight {
    /// A 2-pixel red outline without tint.
    fn default() -> Self {
        Self {
            color: [1.0, 0.12, 0.08],
            tint: 0.0,
            outline_px: 2.0,
        }
    }
}

impl Highlight {
    /// Fails with the offending field of the highlight of instance `index`, e.g.
    /// `instances[2].highlight.tint`. Field names are built only on failure: this runs for
    /// every highlighted instance of every frame.
    fn validate(&self, index: usize) -> Result<(), RenderError> {
        let field = |name: &str| format!("instances[{index}].highlight.{name}");
        if let Some(channel) = invalid_channel(self.color) {
            return Err(invalid(
                format!("{}[{channel}]", field("color")),
                NON_NEGATIVE,
                self.color[channel],
            ));
        }
        if !(0.0..=1.0).contains(&self.tint) {
            return Err(invalid(field("tint"), "a value between 0 and 1", self.tint));
        }
        if !(0.0..=MAX_OUTLINE_PX).contains(&self.outline_px) {
            return Err(invalid(
                field("outline_px"),
                format!("pixels between 0 and {MAX_OUTLINE_PX}"),
                self.outline_px,
            ));
        }
        Ok(())
    }
}

/// One mesh drawn with one material at one place.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderInstance {
    /// Mesh to draw.
    pub mesh: MeshHandle,
    /// Material to draw it with.
    pub material: MaterialHandle,
    /// Local-to-world matrix (e.g. `Transform::matrix()` of the entity), 16 values column by
    /// column.
    #[schemars(with = "[f32; 16]")]
    pub transform: Mat4,
    /// Optional tint and outline (none by default: no cartoon outline, design §6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<Highlight>,
}

impl RenderInstance {
    /// `mesh` drawn with `material` at `transform`, without highlight.
    pub fn new(mesh: MeshHandle, material: MaterialHandle, transform: Mat4) -> Self {
        Self {
            mesh,
            material,
            transform,
            highlight: None,
        }
    }
}

/// Everything the renderer draws in one frame, rebuilt by the extract step (design §4).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RenderScene {
    /// Point of view.
    pub camera: Camera,
    /// Directional light.
    pub sun: Sun,
    /// Procedural sky: background and indirect light when there is no `environment`.
    pub sky: Sky,
    /// HDR environment (background and image-based light); none uses the procedural sky.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<Environment>,
    /// Light probe grid for the diffuse indirect light (none by default, ADR-0102).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probes: Option<ProbeGridHandle>,
    /// Point and spot lights, at most [`MAX_LIGHTS`] (ADR-0100).
    pub lights: Vec<Light>,
    /// Meshes to draw.
    pub instances: Vec<RenderInstance>,
    /// Time of the frame in seconds, from an origin of the caller's choice (usually
    /// `(tick + alpha) / tick_rate`): the particles are a function of it (ADR-0150).
    pub time: f64,
    /// Particle effects running in the frame (ADR-0150).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub particles: Vec<ParticleInstance>,
    /// The atlas the decals sample (ADR-0153); none draws them in plain white, colored by
    /// their `color`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decal_atlas: Option<DecalAtlas>,
    /// Static decals of the scene (dirt, cracks, signage), at most [`MAX_DECALS`], drawn in
    /// this order before the bullet holes (ADR-0153).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decals: Vec<DecalDesc>,
    /// The ring of bullet holes, drawn from the oldest (ADR-0153).
    #[serde(skip_serializing_if = "crate::decals::is_default_ring")]
    pub bullet_holes: DecalRing,
}

/// What [`check_non_negative`] and [`check_color`] accept.
const NON_NEGATIVE: &str = "a finite value >= 0";

fn is_non_negative(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}

/// Fails with `field` unless `value` is finite and not negative.
fn check_non_negative(field: &str, value: f32) -> Result<(), RenderError> {
    if is_non_negative(value) {
        Ok(())
    } else {
        Err(invalid(field, NON_NEGATIVE, value))
    }
}

/// The first channel of `color` that is not finite or negative.
fn invalid_channel(color: [f32; 3]) -> Option<usize> {
    color.iter().position(|&value| !is_non_negative(value))
}

/// Fails with the offending channel (`sky.ground[1]`) unless every channel of `color` is
/// finite and not negative.
fn check_color(field: &str, color: [f32; 3]) -> Result<(), RenderError> {
    match invalid_channel(color) {
        None => Ok(()),
        Some(channel) => Err(invalid(
            format!("{field}[{channel}]"),
            NON_NEGATIVE,
            color[channel],
        )),
    }
}

impl RenderScene {
    /// Checks camera, lights, sky, local lights, instances, particles and decals (handles are
    /// checked by the renderer); errors name the offending field.
    pub fn validate(&self) -> Result<(), RenderError> {
        self.camera.validate()?;
        if !(self.sun.direction.is_finite() && self.sun.direction.length() > 1e-6) {
            return Err(invalid(
                "sun.direction",
                "a finite non-zero vector",
                format!("{:?}", self.sun.direction),
            ));
        }
        check_color("sun.color", self.sun.color)?;
        check_non_negative("sun.intensity", self.sun.intensity)?;
        check_color("sky.zenith", self.sky.zenith)?;
        check_color("sky.horizon", self.sky.horizon)?;
        check_color("sky.ground", self.sky.ground)?;
        check_non_negative("sky.intensity", self.sky.intensity)?;
        if let Some(environment) = &self.environment {
            environment.validate()?;
        }
        if self.lights.len() > MAX_LIGHTS {
            return Err(invalid(
                "lights",
                format!("at most {MAX_LIGHTS} local lights (the clustered light budget, ADR-0100)"),
                format!("{} lights", self.lights.len()),
            ));
        }
        for (index, light) in self.lights.iter().enumerate() {
            light.validate(index)?;
        }
        for (index, instance) in self.instances.iter().enumerate() {
            if !instance.transform.is_finite() {
                return Err(invalid(
                    format!("instances[{index}].transform"),
                    "a finite matrix",
                    format!("{:?}", instance.transform.to_cols_array()),
                ));
            }
            if let Some(highlight) = &instance.highlight {
                highlight.validate(index)?;
            }
        }
        if !self.time.is_finite() {
            return Err(invalid("time", "a finite time in seconds", self.time));
        }
        for (index, particles) in self.particles.iter().enumerate() {
            particles.validate(index)?;
        }
        if self.decals.len() > MAX_DECALS {
            return Err(invalid(
                "decals",
                format!("at most {MAX_DECALS} static decals (ADR-0153)"),
                format!("{} decals", self.decals.len()),
            ));
        }
        for (index, decal) in self.decals.iter().enumerate() {
            decal.validate(&|| format!("decals[{index}]"))?;
        }
        self.bullet_holes.validate()
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Mat4, Quat, Vec3, Vec4};

    use super::{Camera, Environment, Highlight, RenderInstance, RenderScene, Sky, Sun};
    use crate::error::RenderError;
    use crate::handle::{EnvironmentHandle, MaterialHandle, MeshHandle, ProbeGridHandle};
    use crate::lights::{Light, MAX_LIGHTS, PointLight};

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
        assert!(down.transform.up().abs_diff_eq(Vec3::NEG_Z, 1e-5));
        let view_origin = down
            .view_matrix()
            .transform_point3(Vec3::new(0.0, 5.0, 0.0));
        assert!(view_origin.abs_diff_eq(Vec3::ZERO, 1e-5));
        let up = Camera::look_at(Vec3::ZERO, Vec3::new(0.0, 2.0, 0.0));
        assert!(up.transform.forward().abs_diff_eq(Vec3::Y, 1e-5));
        assert!(up.transform.up().abs_diff_eq(Vec3::Z, 1e-5));
        // Without a direction the camera keeps the default orientation.
        let same = Camera::look_at(Vec3::ONE, Vec3::ONE);
        assert!(same.transform.forward().abs_diff_eq(Vec3::NEG_Z, 1e-5));
        assert!(same.transform.up().abs_diff_eq(Vec3::Y, 1e-5));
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
        assert_eq!(field(broken), "camera.transform.translation");
        broken.transform = Transform::from_rotation(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0));
        assert_eq!(field(broken), "camera.transform.rotation");
    }

    fn invalid_field(scene: &RenderScene) -> String {
        match scene.validate() {
            Err(RenderError::InvalidScene { field, .. }) => field,
            other => panic!("expected an invalid scene, got {other:?}"),
        }
    }

    #[test]
    fn scene_validation_names_the_offending_field() {
        let base = RenderScene::default();
        assert!(base.validate().is_ok());
        let mut scene = base.clone();
        scene.sun.direction = Vec3::ZERO;
        assert_eq!(invalid_field(&scene), "sun.direction");
        let mut scene = base.clone();
        scene.sun.intensity = -1.0;
        assert_eq!(invalid_field(&scene), "sun.intensity");
        let mut scene = base.clone();
        scene.sun.color[2] = f32::NAN;
        assert_eq!(invalid_field(&scene), "sun.color[2]");
        let mut scene = base.clone();
        let mut environment = Environment::new(EnvironmentHandle::new(0));
        environment.intensity = -0.5;
        scene.environment = Some(environment);
        assert_eq!(invalid_field(&scene), "environment.intensity");
        environment.intensity = 2.0;
        environment.rotation_degrees = f32::NAN;
        scene.environment = Some(environment);
        assert_eq!(invalid_field(&scene), "environment.rotation_degrees");
        let mut scene = base.clone();
        scene.sky.ground = [0.1, -0.2, 0.1];
        assert_eq!(invalid_field(&scene), "sky.ground[1]");
        let mut scene = base.clone();
        scene.sky.intensity = f32::NAN;
        assert_eq!(invalid_field(&scene), "sky.intensity");
        let mut scene = base;
        scene.instances.push(RenderInstance::new(
            MeshHandle::new(0),
            MaterialHandle::new(0),
            Mat4::from_scale(Vec3::splat(f32::INFINITY)),
        ));
        assert_eq!(invalid_field(&scene), "instances[0].transform");
        match scene.validate() {
            Err(err) => assert!(
                err.to_string()
                    .starts_with("render scene: field `instances[0].transform`: expected"),
                "{err}"
            ),
            Ok(()) => panic!("an infinite transform is invalid"),
        }
        assert!(
            Sun::default().to_sun().y > 0.0,
            "the default sun shines from above"
        );
    }

    #[test]
    fn light_errors_report_the_bad_value() {
        let mut scene = RenderScene::default();
        scene.sky.horizon[0] = -3.0;
        match scene.validate() {
            Err(RenderError::InvalidScene {
                field,
                expected,
                found,
            }) => {
                assert_eq!(field, "sky.horizon[0]");
                assert_eq!(expected, "a finite value >= 0");
                assert_eq!(found, "-3");
            }
            other => panic!("expected an invalid scene, got {other:?}"),
        }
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
        let mut scene = RenderScene::default();
        scene.lights.push(Light::Point(PointLight::default()));
        let mut enemy =
            RenderInstance::new(MeshHandle::new(1), MaterialHandle::new(2), Mat4::IDENTITY);
        enemy.highlight = Some(Highlight {
            tint: 0.3,
            ..Highlight::default()
        });
        scene.instances = vec![
            RenderInstance::new(MeshHandle::new(0), MaterialHandle::new(0), Mat4::IDENTITY),
            enemy,
        ];
        let json = serde_json::to_string(&scene).expect("json");
        assert_eq!(
            json.matches("highlight").count(),
            1,
            "absent highlights are omitted"
        );
        assert!(!json.contains("environment") && !json.contains("probes"));
        let back: RenderScene = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, scene);
        scene.environment = Some(Environment {
            rotation_degrees: 90.0,
            ..Environment::new(EnvironmentHandle::new(1))
        });
        scene.probes = Some(ProbeGridHandle::new(0));
        let json = serde_json::to_string(&scene).expect("json");
        let back: RenderScene = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, scene);
        // Scenes written before the sky and the lights existed still parse, with defaults.
        let old: RenderScene = serde_json::from_str(r#"{"instances":[]}"#).expect("parse");
        assert_eq!(old.sky, Sky::default());
        assert!(old.lights.is_empty() && old.environment.is_none() && old.probes.is_none());
        let partial: Environment = serde_json::from_str(r#"{"map":2}"#).expect("defaults");
        assert_eq!(partial, Environment::new(EnvironmentHandle::new(2)));
        let schema = serde_json::to_string(&schemars::schema_for!(RenderScene)).expect("schema");
        assert!(schema.contains("outline_px") && schema.contains("outer_angle_degrees"));
        assert!(schema.contains("rotation_degrees"));
    }

    #[test]
    fn decals_are_validated_with_their_place_in_the_scene() {
        use crate::decals::{DecalDesc, DecalRing, MAX_DECALS};
        let mut scene = RenderScene {
            decals: vec![DecalDesc::default(); MAX_DECALS],
            ..RenderScene::default()
        };
        assert!(scene.validate().is_ok(), "the budget itself is allowed");
        scene.decals.push(DecalDesc::default());
        let err = scene.validate().expect_err("over budget");
        assert_eq!(
            err.to_string(),
            "render scene: field `decals`: expected at most 1024 static decals (ADR-0153), found \
             1025 decals"
        );
        scene.decals = vec![
            DecalDesc::default(),
            DecalDesc {
                rect: [0.0, 0.0, 0.0, 1.0],
                ..DecalDesc::default()
            },
        ];
        assert_eq!(invalid_field(&scene), "decals[1].rect");
        scene.decals.clear();
        let mut holes = DecalRing::new(4);
        holes.push(DecalDesc {
            color: [1.0, f32::NAN, 0.0],
            ..DecalDesc::default()
        });
        scene.bullet_holes = holes;
        assert_eq!(invalid_field(&scene), "bullet_holes.decals[0].color[1]");
        // A scene without decals keeps them out of its JSON, and gets the defaults back.
        let json = serde_json::to_string(&RenderScene::default()).expect("json");
        assert!(
            !json.contains("decal") && !json.contains("bullet_holes"),
            "{json}"
        );
        let back: RenderScene = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.bullet_holes.capacity(), 256);
    }

    #[test]
    fn lights_and_highlights_are_validated() {
        let mut scene = RenderScene {
            lights: vec![Light::Point(PointLight::default()); MAX_LIGHTS],
            ..RenderScene::default()
        };
        assert!(scene.validate().is_ok(), "the budget itself is allowed");
        scene.lights.push(Light::Point(PointLight::default()));
        let err = scene.validate().expect_err("over budget");
        assert_eq!(
            err.to_string(),
            "render scene: field `lights`: expected at most 1024 local lights (the clustered \
             light budget, ADR-0100), found 1025 lights"
        );
        scene.lights = vec![Light::Point(PointLight {
            range: -1.0,
            ..PointLight::default()
        })];
        assert_eq!(invalid_field(&scene), "lights[0].range");
        scene.lights.clear();
        let mut instance =
            RenderInstance::new(MeshHandle::new(0), MaterialHandle::new(0), Mat4::IDENTITY);
        instance.highlight = Some(Highlight {
            outline_px: 20.0,
            ..Highlight::default()
        });
        scene.instances.push(instance);
        assert_eq!(invalid_field(&scene), "instances[0].highlight.outline_px");
        scene.instances[0].highlight = Some(Highlight {
            tint: 1.5,
            ..Highlight::default()
        });
        assert_eq!(invalid_field(&scene), "instances[0].highlight.tint");
        scene.instances[0].highlight = Some(Highlight {
            color: [0.0, -1.0, 0.0],
            ..Highlight::default()
        });
        assert_eq!(invalid_field(&scene), "instances[0].highlight.color[1]");
    }
}
