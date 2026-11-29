//! The direct lights of a bake (ADR-0190): the sun and the local lights with the falloff of
//! ADR-0100, computed as `local_lights` in `shaders/lighting.wgsl` does, with `libm` cosines so
//! that every platform gets the same bits.

use ferro_core::math::Vec3;

use crate::lights::Light;
use crate::scene::Sun;

/// Closest distance of the inverse-square falloff (1 cm), as in the renderer.
const MIN_DISTANCE: f32 = 0.01;
/// Outer cone cosine of point lights: below every real cosine, so the cone factor is 1.
const POINT_LIGHT_COS: f32 = -2.0;

/// The sun as the bake uses it: the unit direction towards it and its irradiance on a surface
/// facing it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SunLight {
    pub to_sun: Vec3,
    pub irradiance: Vec3,
}

impl SunLight {
    /// The sun, or `None` when it gives no light.
    pub(super) fn new(sun: &Sun) -> Option<Self> {
        let irradiance = Vec3::from(sun.color) * sun.intensity;
        (irradiance != Vec3::ZERO).then(|| Self {
            to_sun: sun.to_sun(),
            irradiance,
        })
    }
}

/// A point or spot light in the form of the GPU's `Light` (ADR-0100): a spot whose cone covers
/// every direction for point lights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LocalLight {
    pub position: Vec3,
    /// Color times intensity: the irradiance at 1 m.
    radiance: Vec3,
    range: f32,
    /// Unit direction of the cone.
    direction: Vec3,
    cos_outer: f32,
    /// `1 / (cos inner - cos outer)`, at most 10 000.
    cone_scale: f32,
}

impl LocalLight {
    /// The light, or `None` when it gives no light.
    pub(super) fn new(light: &Light) -> Option<Self> {
        let prepared = match light {
            Light::Point(point) => Self {
                position: point.position,
                radiance: Vec3::from(point.color) * point.intensity,
                range: point.range,
                direction: Vec3::NEG_Z,
                cos_outer: POINT_LIGHT_COS,
                cone_scale: 1.0,
            },
            Light::Spot(spot) => {
                let cos_outer = libm::cosf(spot.outer_angle_degrees.to_radians());
                let cos_inner = libm::cosf(spot.inner_angle_degrees.to_radians());
                Self {
                    position: spot.position,
                    radiance: Vec3::from(spot.color) * spot.intensity,
                    range: spot.range,
                    direction: spot.direction.normalize_or(Vec3::NEG_Y),
                    cos_outer,
                    cone_scale: 1.0 / (cos_inner - cos_outer).max(1e-4),
                }
            }
        };
        (prepared.radiance != Vec3::ZERO).then_some(prepared)
    }

    /// Irradiance the light delivers at `point` to a surface facing it (ADR-0100): inverse
    /// square of `max(d, 1 cm)`, Karis' window ending at the range, the squared cone factor.
    pub(super) fn irradiance(&self, point: Vec3) -> Vec3 {
        let to_light = self.position - point;
        let distance = to_light.length().max(MIN_DISTANCE);
        let l = to_light / distance;
        let ratio = distance / self.range;
        let ratio2 = ratio * ratio;
        let window = (1.0 - ratio2 * ratio2).clamp(0.0, 1.0);
        let cone = (((-l).dot(self.direction) - self.cos_outer) * self.cone_scale).clamp(0.0, 1.0);
        let attenuation = window * window * cone * cone / (distance * distance);
        self.radiance * attenuation
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{LocalLight, SunLight};
    use crate::lights::{Light, PointLight, SpotLight};
    use crate::scene::Sun;

    #[test]
    fn local_lights_fall_off_as_the_renderer_s() {
        let lights = [
            Light::Point(PointLight {
                position: Vec3::new(0.0, 2.0, 0.0),
                color: [1.0, 0.5, 0.25],
                intensity: 8.0,
                range: 10.0,
            }),
            Light::Spot(SpotLight {
                position: Vec3::new(0.0, 4.0, 0.0),
                direction: Vec3::new(0.2, -2.0, 0.0),
                intensity: 16.0,
                range: 10.0,
                inner_angle_degrees: 20.0,
                outer_angle_degrees: 30.0,
                ..SpotLight::default()
            }),
        ];
        for light in lights {
            let prepared = LocalLight::new(&light).expect("a light");
            for point in [
                Vec3::ZERO,
                Vec3::new(1.0, 0.0, 0.5),
                Vec3::new(2.5, 1.0, -1.0),
                Vec3::new(0.0, -7.9, 0.0),
                Vec3::new(0.0, 2.0, 0.0),
            ] {
                let expected = Vec3::from(light.irradiance_at(point));
                let found = prepared.irradiance(point);
                assert!(
                    found.abs_diff_eq(expected, 1e-4 * expected.max_element().max(1.0)),
                    "{light:?} at {point}: {found} vs {expected}"
                );
            }
        }
        let dark = Light::Point(PointLight {
            intensity: 0.0,
            ..PointLight::default()
        });
        assert_eq!(LocalLight::new(&dark), None);
    }

    #[test]
    fn the_sun_shines_from_where_its_light_comes() {
        let sun = SunLight::new(&Sun::default()).expect("a sun");
        assert!(sun.to_sun.y > 0.0 && (sun.to_sun.length() - 1.0).abs() < 1e-6);
        assert!(sun.irradiance.abs_diff_eq(Vec3::new(6.0, 5.76, 5.4), 1e-5));
        let off = Sun {
            intensity: 0.0,
            ..Sun::default()
        };
        assert_eq!(SunLight::new(&off), None);
    }
}
