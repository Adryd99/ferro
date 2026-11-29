//! The HDR sky of the style reference scene (ADR-0106): the gradient of the default procedural
//! sky with a moderate sun disc and a soft halo, as an equirectangular image for
//! [`crate::Renderer::add_environment`].

use ferro_assets::TextureData;
use ferro_core::math::Vec3;

use crate::procedural;
use crate::scene::{Sky, Sun};

/// Angular radius of the sun disc, in degrees.
pub const SUN_DISC_DEGREES: f32 = 1.2;
/// Radiance of the sun disc (moderate: it barely adds to the analytic sun, ADR-0102).
pub const SUN_DISC_RADIANCE: f32 = 40.0;
/// Peak radiance and angular width (degrees) of the halo around the sun.
const HALO: (f32, f32) = (1.2, 7.0);
/// Warm tint of the disc and the halo.
const SUN_TINT: [f32; 3] = [1.0, 0.9, 0.75];

/// `x` between 0 and 1 with zero slope at both ends.
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// The procedural sky gradient along the unit `direction`, as `shaders/procedural_sky.wgsl`
/// computes it (ADR-0024).
pub(super) fn gradient(sky: &Sky, direction: Vec3) -> [f32; 3] {
    let [zenith, horizon, ground] = sky.radiances();
    if direction.y < 0.0 {
        mix(horizon, ground, smoothstep(0.0, 0.1, -direction.y))
    } else {
        let from_zenith = 1.0 - direction.y.clamp(0.0, 1.0);
        mix(
            horizon,
            zenith,
            1.0 - from_zenith * from_zenith * from_zenith,
        )
    }
}

/// The gradient of the reference sky: a clear blue day whose lower half stands for the warm
/// light bounced by a sunlit floor.
pub fn colors() -> Sky {
    Sky {
        zenith: [0.20, 0.36, 0.72],
        horizon: [0.60, 0.70, 0.86],
        ground: [0.36, 0.32, 0.27],
        intensity: 1.0,
    }
}

/// Radiance of the reference sky along the unit `direction` for `sun`: the gradient of
/// [`colors`], plus the halo and the disc around the direction towards the sun.
pub fn radiance(sun: &Sun, direction: Vec3) -> [f32; 3] {
    let base = gradient(&colors(), direction);
    let cos = direction.dot(sun.to_sun()).clamp(-1.0, 1.0);
    let degrees = cos.acos().to_degrees();
    let (halo_peak, halo_width) = HALO;
    let halo = halo_peak * (-(degrees / halo_width).powi(2)).exp();
    // A disc with an edge half a degree wide (anti-aliased in the cube map).
    let disc = SUN_DISC_RADIANCE
        * (1.0 - smoothstep(SUN_DISC_DEGREES - 0.25, SUN_DISC_DEGREES + 0.25, degrees));
    [0, 1, 2].map(|i| base[i] + (halo + disc) * SUN_TINT[i])
}

/// The reference sky for `sun` as an equirectangular `Rgba32Float` image `width` texels wide
/// (ADR-0102 mapping).
pub fn image(sun: &Sun, width: u32) -> TextureData {
    procedural::equirect(width, |direction| radiance(sun, direction))
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{SUN_DISC_RADIANCE, colors, gradient, image, radiance};
    use crate::scene::{Sky, Sun};

    #[test]
    fn the_gradient_matches_the_procedural_sky() {
        let sky = Sky::default();
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        assert!(near(gradient(&sky, Vec3::Y), sky.zenith));
        assert!(near(gradient(&sky, Vec3::NEG_Y), sky.ground));
        assert_eq!(gradient(&sky, Vec3::X), sky.horizon);
        let low = gradient(&sky, Vec3::new(1.0, 0.1, 0.0).normalize());
        assert!(low[2] > sky.horizon[2] - 0.2 && low[0] < sky.horizon[0]);
    }

    #[test]
    fn the_sun_disc_sits_in_the_direction_of_the_sun() {
        let sun = Sun::default();
        let at_sun = radiance(&sun, sun.to_sun());
        assert!(at_sun[0] > SUN_DISC_RADIANCE, "{at_sun:?}");
        let beside = Vec3::new(sun.to_sun().x + 0.2, sun.to_sun().y, sun.to_sun().z).normalize();
        let off = radiance(&sun, beside);
        assert!(
            off[0] < 2.0,
            "11 degrees away only the halo is left: {off:?}"
        );
        let opposite = radiance(&sun, -sun.to_sun());
        let plain = gradient(&colors(), -sun.to_sun());
        assert!(
            (opposite[0] - plain[0]).abs() < 1e-4,
            "{opposite:?} vs {plain:?}"
        );
    }

    #[test]
    fn the_image_is_an_equirect_hdr_map() {
        let sky = image(&Sun::default(), 64);
        assert_eq!((sky.width, sky.height), (64, 32));
        assert_eq!(sky.validate(), Ok(()));
    }
}
