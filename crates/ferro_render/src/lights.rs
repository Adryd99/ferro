//! Local lights of the clustered Forward+ shading (ADR-0100): point and spot lights as plain
//! data, their validation, bounding spheres and GPU form.

use bytemuck::{Pod, Zeroable};
use ferro_core::math::{Mat4, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::culling::Sphere;
use crate::error::RenderError;

/// Most local lights a scene may hold: the clustered light budget (ADR-0100).
pub const MAX_LIGHTS: usize = 1024;
/// Closest distance used in the inverse-square falloff (1 cm), so a light inside a surface
/// stays finite.
const MIN_DISTANCE: f32 = 0.01;
/// Largest spot cone half-angle, in degrees (exclusive).
const MAX_SPOT_ANGLE: f32 = 90.0;

/// A light radiating equally in every direction up to `range` (ADR-0100). Its irradiance on a
/// surface facing it at distance `d` is `color × intensity / d²`, faded to zero at `range`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PointLight {
    /// Position in world space, in meters.
    #[schemars(with = "[f32; 3]")]
    pub position: Vec3,
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`: the irradiance at 1 m, in the units of the sun (ADR-0025).
    pub intensity: f32,
    /// Distance in meters where the light fades to zero (> 0).
    pub range: f32,
}

impl Default for PointLight {
    /// A white light of intensity 10 reaching 10 m.
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            color: [1.0; 3],
            intensity: 10.0,
            range: 10.0,
        }
    }
}

/// A point light restricted to a cone: full between the axis and `inner_angle_degrees`,
/// fading to zero at `outer_angle_degrees` (half-angles of the cone, ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SpotLight {
    /// Position of the apex in world space, in meters.
    #[schemars(with = "[f32; 3]")]
    pub position: Vec3,
    /// Direction the cone points to (need not be unit).
    #[schemars(with = "[f32; 3]")]
    pub direction: Vec3,
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`: the irradiance at 1 m on the axis, in the units of the sun.
    pub intensity: f32,
    /// Distance in meters where the light fades to zero (> 0).
    pub range: f32,
    /// Half-angle of the fully lit cone, in degrees (0 to `outer_angle_degrees`).
    pub inner_angle_degrees: f32,
    /// Half-angle where the light reaches zero, in degrees (above 0, below 90).
    pub outer_angle_degrees: f32,
}

impl Default for SpotLight {
    /// A white spot pointing down, intensity 10, 10 m, cone of 25° to 35°.
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            direction: Vec3::NEG_Y,
            color: [1.0; 3],
            intensity: 10.0,
            range: 10.0,
            inner_angle_degrees: 25.0,
            outer_angle_degrees: 35.0,
        }
    }
}

/// A local light of the scene (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum Light {
    /// Omnidirectional light.
    Point(PointLight),
    /// Cone light.
    Spot(SpotLight),
}

impl From<PointLight> for Light {
    fn from(light: PointLight) -> Self {
        Self::Point(light)
    }
}

impl From<SpotLight> for Light {
    fn from(light: SpotLight) -> Self {
        Self::Spot(light)
    }
}

fn invalid(field: String, expected: &str, found: impl std::fmt::Display) -> RenderError {
    RenderError::InvalidScene {
        field,
        expected: expected.to_owned(),
        found: found.to_string(),
    }
}

/// Fails unless every channel is finite and not negative; `field` names the color and is
/// called only on failure.
fn check_color(field: impl FnOnce() -> String, color: [f32; 3]) -> Result<(), RenderError> {
    match color.iter().position(|c| !(c.is_finite() && *c >= 0.0)) {
        None => Ok(()),
        Some(channel) => Err(invalid(
            format!("{}[{channel}]", field()),
            "a finite value >= 0",
            color[channel],
        )),
    }
}

impl Light {
    /// Checks every field; errors name it as `lights[<index>].<field>`. Field names are built
    /// only on failure: this runs for every light of every frame.
    pub fn validate(&self, index: usize) -> Result<(), RenderError> {
        let field = |name: &str| format!("lights[{index}].{name}");
        let (position, color, intensity, range) = match self {
            Self::Point(light) => (light.position, light.color, light.intensity, light.range),
            Self::Spot(light) => (light.position, light.color, light.intensity, light.range),
        };
        if !position.is_finite() {
            return Err(invalid(
                field("position"),
                "a finite position",
                format!("{position:?}"),
            ));
        }
        check_color(|| field("color"), color)?;
        if !(intensity.is_finite() && intensity >= 0.0) {
            return Err(invalid(
                field("intensity"),
                "a finite value >= 0",
                intensity,
            ));
        }
        if !(range.is_finite() && range > 0.0) {
            return Err(invalid(field("range"), "a finite distance > 0", range));
        }
        if let Self::Spot(spot) = self {
            if !(spot.direction.is_finite() && spot.direction.length() > 1e-6) {
                return Err(invalid(
                    field("direction"),
                    "a finite non-zero vector",
                    format!("{:?}", spot.direction),
                ));
            }
            let outer = spot.outer_angle_degrees;
            if !(outer > 0.0 && outer < MAX_SPOT_ANGLE) {
                return Err(invalid(
                    field("outer_angle_degrees"),
                    "degrees above 0 and below 90",
                    outer,
                ));
            }
            let inner = spot.inner_angle_degrees;
            if !(inner >= 0.0 && inner <= outer) {
                return Err(invalid(
                    field("inner_angle_degrees"),
                    "degrees between 0 and outer_angle_degrees",
                    inner,
                ));
            }
        }
        Ok(())
    }

    /// The smallest simple sphere containing everything the light reaches: center and range
    /// for a point light; for a spot, the bounding sphere of its cone (ADR-0100).
    pub(crate) fn bounds(&self) -> Sphere {
        match self {
            Self::Point(light) => Sphere {
                center: light.position,
                radius: light.range,
            },
            Self::Spot(spot) => {
                let cos_outer = spot.outer_angle_degrees.to_radians().cos();
                let direction = spot.direction.normalize_or(Vec3::NEG_Y);
                // The sphere through the apex and the rim of the cone's cap is smaller than
                // the range sphere for cones narrower than 60°.
                let radius = spot.range / (2.0 * cos_outer);
                if radius < spot.range {
                    Sphere {
                        center: spot.position + direction * radius,
                        radius,
                    }
                } else {
                    Sphere {
                        center: spot.position,
                        radius: spot.range,
                    }
                }
            }
        }
    }
}

/// GPU mirror of the WGSL `Light` struct (48 bytes): point lights are spots with a cone that
/// covers every direction, so the shader has a single code path.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuLight {
    /// xyz: world position; w: range.
    position_range: [f32; 4],
    /// rgb: color × intensity; w: `1 / (cos inner - cos outer)`.
    color_scale: [f32; 4],
    /// xyz: unit direction of the cone; w: cosine of the outer angle (-2 for point lights).
    direction_cos: [f32; 4],
}

/// Cosine used as the outer angle of point lights: below every real cosine, so the cone
/// factor is always 1.
const POINT_LIGHT_COS: f32 = -2.0;

impl GpuLight {
    pub(crate) fn new(light: &Light) -> Self {
        let scaled = |color: [f32; 3], intensity: f32| color.map(|c| c * intensity);
        match light {
            Light::Point(point) => {
                let [r, g, b] = scaled(point.color, point.intensity);
                let p = point.position;
                Self {
                    position_range: [p.x, p.y, p.z, point.range],
                    color_scale: [r, g, b, 1.0],
                    direction_cos: [0.0, 0.0, -1.0, POINT_LIGHT_COS],
                }
            }
            Light::Spot(spot) => {
                let [r, g, b] = scaled(spot.color, spot.intensity);
                let (p, d) = (spot.position, spot.direction.normalize_or(Vec3::NEG_Y));
                let cos_outer = spot.outer_angle_degrees.to_radians().cos();
                let cos_inner = spot.inner_angle_degrees.to_radians().cos();
                let scale = 1.0 / (cos_inner - cos_outer).max(1e-4);
                Self {
                    position_range: [p.x, p.y, p.z, spot.range],
                    color_scale: [r, g, b, scale],
                    direction_cos: [d.x, d.y, d.z, cos_outer],
                }
            }
        }
    }
}

#[cfg(test)]
impl GpuLight {
    /// Every field with its byte offset, in declaration order: the layout test compares them
    /// with the members of the WGSL `Light` struct (ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("position_range", offset_of!(Self, position_range)),
            ("color_scale", offset_of!(Self, color_scale)),
            ("direction_cos", offset_of!(Self, direction_cos)),
        ]
    }
}

/// Local lights of one frame as the GPU sees them: the lights in the view frustum, in scene
/// order, with their bounding spheres in view space for the cluster culling.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct FrameLights {
    pub lights: Vec<GpuLight>,
    /// xyz: center in view space; w: radius.
    pub view_bounds: Vec<[f32; 4]>,
}

impl FrameLights {
    /// The lights of `lights` that `visible` accepts (by their world bounding sphere), with
    /// bounds moved into view space by `view`.
    #[cfg(test)]
    pub(crate) fn new(lights: &[Light], view: &Mat4, visible: impl Fn(&Sphere) -> bool) -> Self {
        let mut frame = Self::default();
        frame.refill(lights, view, visible);
        frame
    }

    /// Replaces the content with [`Self::new`]'s, keeping the capacity of the lists.
    pub(crate) fn refill(
        &mut self,
        lights: &[Light],
        view: &Mat4,
        visible: impl Fn(&Sphere) -> bool,
    ) {
        self.lights.clear();
        self.view_bounds.clear();
        for light in lights {
            let bounds = light.bounds();
            if !visible(&bounds) {
                continue;
            }
            let center = view.transform_point3(bounds.center);
            self.lights.push(GpuLight::new(light));
            self.view_bounds
                .push([center.x, center.y, center.z, bounds.radius]);
        }
    }

    /// Number of lights sent to the GPU.
    pub(crate) fn count(&self) -> u32 {
        u32::try_from(self.lights.len()).unwrap_or(u32::MAX)
    }
}

impl Light {
    /// Irradiance (linear RGB) this light delivers to a surface at `point` facing it, with the
    /// falloff of ADR-0100: the CPU reference of `local_light` in `shaders/lighting.wgsl`.
    pub fn irradiance_at(&self, point: Vec3) -> [f32; 3] {
        let gpu = GpuLight::new(self);
        let [x, y, z, range] = gpu.position_range;
        let to_light = Vec3::new(x, y, z) - point;
        let distance = to_light.length().max(MIN_DISTANCE);
        let ratio = distance / range;
        let window = (1.0 - ratio.powi(4)).clamp(0.0, 1.0).powi(2);
        let [dx, dy, dz, cos_outer] = gpu.direction_cos;
        let cos_angle = (-to_light / distance).dot(Vec3::new(dx, dy, dz));
        let cone = ((cos_angle - cos_outer) * gpu.color_scale[3]).clamp(0.0, 1.0);
        let attenuation = window * cone * cone / (distance * distance);
        [0, 1, 2].map(|c| gpu.color_scale[c] * attenuation)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Vec3};

    use super::{FrameLights, GpuLight, Light, PointLight, SpotLight};
    use crate::error::RenderError;

    fn field(light: Light) -> String {
        match light.validate(3) {
            Err(RenderError::InvalidScene { field, .. }) => field,
            other => panic!("expected an invalid light, got {other:?}"),
        }
    }

    #[test]
    fn invalid_lights_name_the_field() {
        assert!(Light::from(PointLight::default()).validate(0).is_ok());
        assert!(Light::from(SpotLight::default()).validate(0).is_ok());
        let point = PointLight::default();
        assert_eq!(
            field(Light::Point(PointLight {
                range: 0.0,
                ..point
            })),
            "lights[3].range"
        );
        assert_eq!(
            field(Light::Point(PointLight {
                color: [1.0, f32::NAN, 0.0],
                ..point
            })),
            "lights[3].color[1]"
        );
        assert_eq!(
            field(Light::Point(PointLight {
                intensity: -1.0,
                ..point
            })),
            "lights[3].intensity"
        );
        let spot = SpotLight::default();
        assert_eq!(
            field(Light::Spot(SpotLight {
                direction: Vec3::ZERO,
                ..spot
            })),
            "lights[3].direction"
        );
        assert_eq!(
            field(Light::Spot(SpotLight {
                outer_angle_degrees: 90.0,
                ..spot
            })),
            "lights[3].outer_angle_degrees"
        );
        assert_eq!(
            field(Light::Spot(SpotLight {
                inner_angle_degrees: 40.0,
                ..spot
            })),
            "lights[3].inner_angle_degrees"
        );
    }

    #[test]
    fn falloff_follows_the_inverse_square_and_ends_at_the_range() {
        let light = Light::Point(PointLight {
            position: Vec3::new(0.0, 2.0, 0.0),
            color: [1.0, 0.5, 0.25],
            intensity: 8.0,
            range: 10.0,
        });
        let at = |y: f32| light.irradiance_at(Vec3::new(0.0, y, 0.0));
        // 1 m away: almost the full intensity (the window is 0.9998 there).
        let near = at(1.0);
        assert!((near[0] - 8.0).abs() < 0.01, "{near:?}");
        assert!((near[1] - 4.0).abs() < 0.01 && (near[2] - 2.0).abs() < 0.01);
        // Twice as far: a quarter, up to the window.
        let ratio = at(0.0)[0] / near[0];
        assert!((ratio - 0.25).abs() < 0.01, "{ratio}");
        // At and beyond the range: nothing.
        assert_eq!(at(-8.0), [0.0; 3]);
        assert_eq!(at(-20.0), [0.0; 3]);
        // Inside the light: finite.
        assert!(at(2.0).iter().all(|c| c.is_finite()));
    }

    #[test]
    fn spots_light_their_cone_only() {
        let spot = Light::Spot(SpotLight {
            position: Vec3::new(0.0, 4.0, 0.0),
            direction: Vec3::new(0.0, -2.0, 0.0),
            intensity: 16.0,
            range: 10.0,
            inner_angle_degrees: 20.0,
            outer_angle_degrees: 30.0,
            ..SpotLight::default()
        });
        let below = spot.irradiance_at(Vec3::ZERO)[0];
        let window = (1.0 - 0.4_f32.powi(4)).powi(2);
        assert!(
            (below - window).abs() < 1e-4,
            "on the axis: 16 / 4² times the window at 4 of 10 m = {below}"
        );
        let at_angle = |degrees: f32| {
            let offset = 4.0 * degrees.to_radians().tan();
            spot.irradiance_at(Vec3::new(offset, 0.0, 0.0))[0]
        };
        assert!(at_angle(15.0) > 0.8, "inside the inner cone");
        let edge = at_angle(25.0);
        assert!(edge > 0.0 && edge < at_angle(15.0), "fading: {edge}");
        assert_eq!(at_angle(35.0), 0.0, "outside the cone");
    }

    #[test]
    fn bounds_contain_the_lit_region() {
        let point = Light::Point(PointLight {
            position: Vec3::ONE,
            range: 3.0,
            ..PointLight::default()
        });
        let sphere = point.bounds();
        assert_eq!((sphere.center, sphere.radius), (Vec3::ONE, 3.0));
        for outer in [10.0_f32, 30.0, 59.0, 75.0, 89.0] {
            let spot = SpotLight {
                position: Vec3::new(1.0, 5.0, 0.0),
                direction: Vec3::new(0.0, -1.0, 0.0),
                range: 6.0,
                inner_angle_degrees: outer * 0.5,
                outer_angle_degrees: outer,
                ..SpotLight::default()
            };
            let sphere = Light::Spot(spot).bounds();
            assert!(
                sphere.radius <= spot.range + 1e-5,
                "never larger than the range"
            );
            // Apex, axis tip and points on the cap's rim are inside.
            let (sin, cos) = outer.to_radians().sin_cos();
            let rim = spot.position + Vec3::new(sin, -cos, 0.0) * spot.range;
            let tip = spot.position + Vec3::NEG_Y * spot.range;
            for point in [spot.position, tip, rim] {
                assert!(
                    point.distance(sphere.center) <= sphere.radius + 1e-4,
                    "outer {outer}: {point} outside {sphere:?}"
                );
            }
        }
    }

    #[test]
    fn gpu_lights_pack_points_as_full_cones() {
        assert_eq!(size_of::<GpuLight>(), 48);
        let point = GpuLight::new(&Light::Point(PointLight {
            position: Vec3::new(1.0, 2.0, 3.0),
            color: [1.0, 0.5, 0.0],
            intensity: 2.0,
            range: 7.0,
        }));
        assert_eq!(point.position_range, [1.0, 2.0, 3.0, 7.0]);
        assert_eq!(point.color_scale, [2.0, 1.0, 0.0, 1.0]);
        assert_eq!(point.direction_cos[3], -2.0);
        let spot = GpuLight::new(&Light::Spot(SpotLight {
            direction: Vec3::new(0.0, 0.0, -3.0),
            inner_angle_degrees: 30.0,
            outer_angle_degrees: 30.0,
            ..SpotLight::default()
        }));
        assert_eq!(spot.direction_cos[..3], [0.0, 0.0, -1.0]);
        assert!(spot.color_scale[3].is_finite() && spot.color_scale[3] > 0.0);
    }

    #[test]
    fn frame_lights_keep_visible_lights_in_scene_order() {
        let lights: Vec<Light> = [-5.0, 0.0, 5.0, 10.0]
            .into_iter()
            .map(|x| {
                Light::Point(PointLight {
                    position: Vec3::new(x, 0.0, 0.0),
                    range: 1.0,
                    ..PointLight::default()
                })
            })
            .collect();
        let view = Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0));
        let frame = FrameLights::new(&lights, &view, |sphere| sphere.center.x >= 0.0);
        assert_eq!(frame.count(), 3);
        assert_eq!(frame.lights[0].position_range[0], 0.0);
        assert_eq!(frame.lights[2].position_range[0], 10.0);
        assert_eq!(frame.view_bounds[1], [5.0, 0.0, -3.0, 1.0]);
    }

    #[test]
    fn lights_round_trip_through_ron_and_json() {
        let text = "[Point((position: (1, 2, 3), intensity: 4, range: 5)), \
                    Spot((direction: (0, -1, 0), outer_angle_degrees: 40))]";
        let lights: Vec<Light> = ferro_core::from_ron(text, "scenes/test.ron").expect("ron");
        assert_eq!(lights.len(), 2);
        let Light::Spot(spot) = lights[1] else {
            panic!("a spot");
        };
        assert_eq!((spot.outer_angle_degrees, spot.range), (40.0, 10.0));
        let json = serde_json::to_string(&lights).expect("json");
        let back: Vec<Light> = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, lights);
        let err = ferro_core::from_ron::<Vec<Light>>("[Point((rnge: 2))]", "scenes/test.ron")
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("PointLight.rnge"));
    }
}
