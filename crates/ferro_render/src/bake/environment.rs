//! The radiance of the environment along a direction (ADR-0102, ADR-0190): the procedural sky
//! gradient of `shaders/procedural_sky.wgsl`, or an equirectangular map read like the GPU reads
//! it (`equirect_bilinear` of `shaders/environment_bake.wgsl`), rotated and scaled like
//! `environment_direction` and `frame.environment.x`.

use std::f32::consts::{PI, TAU};

use ferro_core::math::Vec3;

use super::scene::{BakeEnvironment, EquirectImage};

/// Largest radiance of the renderer's `Rgba16Float` source cube (ADR-0102).
const MAX_HALF: f32 = 65_504.0;

/// An environment ready for lookups.
#[derive(Debug, Clone, Copy)]
pub(super) enum Environment<'a> {
    /// The sky gradient, colors already multiplied by the sky's intensity.
    Sky {
        zenith: Vec3,
        horizon: Vec3,
        ground: Vec3,
    },
    /// An HDR map with its intensity and the cosine and sine of its rotation.
    Map {
        image: &'a EquirectImage,
        intensity: f32,
        cos: f32,
        sin: f32,
    },
}

impl<'a> Environment<'a> {
    /// The lookup form of `environment`.
    pub(super) fn new(environment: &'a BakeEnvironment) -> Self {
        match environment {
            BakeEnvironment::Sky(sky) => {
                let [zenith, horizon, ground] = sky.radiances().map(Vec3::from);
                Self::Sky {
                    zenith,
                    horizon,
                    ground,
                }
            }
            BakeEnvironment::Map {
                image,
                intensity,
                rotation_degrees,
            } => {
                let (sin, cos) = libm::sincosf(rotation_degrees.to_radians());
                Self::Map {
                    image,
                    intensity: *intensity,
                    cos,
                    sin,
                }
            }
        }
    }

    /// Linear radiance arriving from the unit world `direction`.
    pub(super) fn radiance(&self, direction: Vec3) -> Vec3 {
        match *self {
            Self::Sky {
                zenith,
                horizon,
                ground,
            } => sky_gradient(direction, zenith, horizon, ground),
            Self::Map {
                image,
                intensity,
                cos,
                sin,
            } => {
                // The map direction seen along the world direction (rotation about +Y).
                let d = direction;
                let rotated = Vec3::new(cos * d.x - sin * d.z, d.y, sin * d.x + cos * d.z);
                bilinear(image, rotated) * intensity
            }
        }
    }
}

/// `x` between 0 and 1 with zero slope at both ends (WGSL `smoothstep`).
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `procedural_sky` of `shaders/procedural_sky.wgsl`: from the horizon to the zenith above the
/// horizon (quickly near it, like a clear sky), to the ground color within about 6 degrees below.
fn sky_gradient(direction: Vec3, zenith: Vec3, horizon: Vec3, ground: Vec3) -> Vec3 {
    if direction.y < 0.0 {
        horizon.lerp(ground, smoothstep(0.0, 0.1, -direction.y))
    } else {
        let from_zenith = 1.0 - direction.y.clamp(0.0, 1.0);
        horizon.lerp(zenith, 1.0 - from_zenith * from_zenith * from_zenith)
    }
}

/// The texel coordinates (u, v) in [0, 1] of the unit `direction` (ADR-0102 mapping).
fn equirect_uv(direction: Vec3) -> (f32, f32) {
    let u = 0.5 + libm::atan2f(direction.x, -direction.z) / TAU;
    let v = libm::acosf(direction.y.clamp(-1.0, 1.0)) / PI;
    (u, v)
}

/// The image along the unit `direction`, bilinear between texel centers: wraps around in u,
/// clamps at the poles, never negative nor above the half-float range.
fn bilinear(image: &EquirectImage, direction: Vec3) -> Vec3 {
    let (u, v) = equirect_uv(direction);
    let (width, height) = (image.width as i32, image.height as i32);
    let x = u * image.width as f32 - 0.5;
    let y = v * image.height as f32 - 0.5;
    let (base_x, base_y) = (x.floor(), y.floor());
    let (fx, fy) = (x - base_x, y - base_y);
    let x0 = ((base_x as i32 % width) + width) % width;
    let x1 = (x0 + 1) % width;
    let y0 = (base_y as i32).clamp(0, height - 1);
    let y1 = (base_y as i32 + 1).clamp(0, height - 1);
    let texel = |x: i32, y: i32| Vec3::from(image.texels[(y * width + x) as usize]);
    let top = texel(x0, y0).lerp(texel(x1, y0), fx);
    let bottom = texel(x0, y1).lerp(texel(x1, y1), fx);
    top.lerp(bottom, fy).clamp(Vec3::ZERO, Vec3::splat(MAX_HALF))
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{Environment, equirect_uv};
    use crate::bake::scene::{BakeEnvironment, EquirectImage};
    use crate::procedural;
    use crate::scene::Sky;

    fn near(a: Vec3, b: Vec3, tolerance: f32) -> bool {
        a.abs_diff_eq(b, tolerance)
    }

    #[test]
    fn the_sky_gradient_is_the_renderer_s() {
        let sky = Sky {
            intensity: 2.0,
            ..Sky::default()
        };
        let environment = BakeEnvironment::Sky(sky);
        let lookup = Environment::new(&environment);
        let [zenith, horizon, ground] = sky.radiances().map(Vec3::from);
        assert!(near(lookup.radiance(Vec3::Y), zenith, 1e-6));
        assert!(near(lookup.radiance(Vec3::X), horizon, 1e-6));
        assert!(near(lookup.radiance(Vec3::NEG_Y), ground, 1e-6));
        // 0.1 below the horizon the ground color is reached; halfway there it is half mixed.
        let below = lookup.radiance(Vec3::new(1.0, -0.1, 0.0).normalize());
        assert!(near(below, ground, 1e-2), "{below}");
        let halfway = lookup.radiance(Vec3::new(0.0, -0.05, 1.0));
        assert!(near(halfway, horizon.lerp(ground, 0.5), 1e-5), "{halfway}");
        // Above the horizon: mix(horizon, zenith, 1 - (1 - y)^3).
        let up = lookup.radiance(Vec3::new(0.0, 0.5, 0.0));
        assert!(near(up, horizon.lerp(zenith, 0.875), 1e-5), "{up}");
    }

    /// A map whose texel looking along `d` holds `d` itself (with the mapping of ADR-0102).
    fn compass(width: u32) -> EquirectImage {
        EquirectImage::from_texture(&procedural::equirect(width, |d| {
            [d.x + 1.0, d.y + 1.0, d.z + 1.0]
        }))
        .expect("valid map")
    }

    #[test]
    fn maps_follow_the_equirect_mapping_and_rotate_about_y() {
        let image = compass(256);
        let map = BakeEnvironment::Map {
            image: image.clone(),
            intensity: 1.0,
            rotation_degrees: 0.0,
        };
        let lookup = Environment::new(&map);
        for d in [
            Vec3::X,
            Vec3::NEG_Z,
            Vec3::Z,
            Vec3::new(0.3, 0.8, -0.52).normalize(),
            Vec3::new(-0.6, -0.2, 0.77).normalize(),
        ] {
            let value = lookup.radiance(d) - Vec3::ONE;
            assert!(near(value, d, 0.03), "{d}: {value}");
        }
        let (u, v) = equirect_uv(Vec3::NEG_Z);
        assert!(
            (u - 0.5).abs() < 1e-6 && (v - 0.5).abs() < 1e-6,
            "the center looks along -Z: {u}, {v}"
        );
        // Rotated by 90 degrees (counterclockwise seen from above) and doubled: the world +X
        // looks at the map's +Z, like `environment_direction` in the shaders.
        let rotated = BakeEnvironment::Map {
            image,
            intensity: 2.0,
            rotation_degrees: 90.0,
        };
        let lookup = Environment::new(&rotated);
        let value = lookup.radiance(Vec3::X) * 0.5 - Vec3::ONE;
        assert!(near(value, Vec3::Z, 0.03), "{value}");
        let value = lookup.radiance(Vec3::Z) * 0.5 - Vec3::ONE;
        assert!(near(value, Vec3::NEG_X, 0.03), "{value}");
    }

    #[test]
    fn map_lookups_wrap_clamp_and_stay_finite() {
        let mut image = EquirectImage::from_texture(&procedural::equirect(16, |_| [1.0; 3]))
            .expect("valid map");
        image.texels[0] = [1.0e9, -5.0, 1.0];
        let map = BakeEnvironment::Map {
            image,
            intensity: 1.0,
            rotation_degrees: 0.0,
        };
        let lookup = Environment::new(&map);
        // Straight up reads the top row (clamped), across the seam of u = 0 and 1.
        let top = lookup.radiance(Vec3::Y);
        assert!(top.x <= 65_504.0 && top.y >= 0.0, "{top}");
        for d in [Vec3::new(0.0, 0.0, 1.0), Vec3::new(-1e-7, 0.0, 1.0), Vec3::NEG_Y] {
            assert!(lookup.radiance(d).is_finite(), "{d}");
        }
    }
}
