//! The radiance of the environment along a direction (ADR-0102, ADR-0190): the procedural sky
//! gradient of `shaders/procedural_sky.wgsl`, or an equirectangular map clamped like the
//! renderer's source cube and reduced to a copy of at most 64 x 32 texels, read bilinearly like
//! `equirect_bilinear` of `shaders/environment_bake.wgsl`, rotated and scaled like
//! `environment_direction` and `frame.environment.x`.

use std::f32::consts::{PI, TAU};

use ferro_core::math::Vec3;

use super::scene::{BakeEnvironment, EquirectImage};

/// Largest radiance of the renderer's `Rgba16Float` source cube (ADR-0102).
const MAX_HALF: f32 = 65_504.0;
/// Height of the copy of an HDR map that the bake reads (ADR-0190), which is twice as wide: a
/// map taller than this becomes exactly 64 x 32 texels of about 5.6 degrees whatever its size,
/// smaller maps are read as they are. A small bright spot such as a sun disc spreads over a few
/// of the strata of a probe instead of being a rare, very bright sample that makes neighbouring
/// probes differ; the SH L2 of the probes lose less than 1% of band 2 to the blur.
const MAP_HEIGHT: u32 = 32;

/// An environment ready for lookups.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Environment {
    /// The sky gradient, colors already multiplied by the sky's intensity.
    Sky {
        zenith: Vec3,
        horizon: Vec3,
        ground: Vec3,
    },
    /// The filtered copy of an HDR map with its intensity and the cosine and sine of its
    /// rotation.
    Map {
        image: EquirectImage,
        intensity: f32,
        cos: f32,
        sin: f32,
    },
}

impl Environment {
    /// The lookup form of `environment`.
    pub(super) fn new(environment: &BakeEnvironment) -> Self {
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
                    image: filtered(image),
                    intensity: *intensity,
                    cos,
                    sin,
                }
            }
        }
    }

    /// Linear radiance arriving from the unit world `direction`.
    pub(super) fn radiance(&self, direction: Vec3) -> Vec3 {
        match self {
            Self::Sky {
                zenith,
                horizon,
                ground,
            } => sky_gradient(direction, *zenith, *horizon, *ground),
            Self::Map {
                image,
                intensity,
                cos,
                sin,
            } => {
                // The map direction seen along the world direction (rotation about +Y).
                let d = direction;
                let rotated = Vec3::new(cos * d.x - sin * d.z, d.y, sin * d.x + cos * d.z);
                bilinear(image, rotated) * *intensity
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

/// The copy of `image` the bake reads: every texel clamped to the range of the renderer's
/// half-float source cube (0 to 65 504); a map taller than [`MAP_HEIGHT`] is also reduced to
/// exactly `2 * MAP_HEIGHT` x `MAP_HEIGHT` texels by [`reduced`], so the copy holds the same
/// light as the map whatever its size.
fn filtered(image: &EquirectImage) -> EquirectImage {
    if image.height > MAP_HEIGHT {
        reduced(image, 2 * MAP_HEIGHT, MAP_HEIGHT)
    } else {
        EquirectImage {
            width: image.width,
            height: image.height,
            texels: image.texels.iter().map(|&texel| clamped(texel)).collect(),
        }
    }
}

/// `texel` clamped to the range of the renderer's half-float source cube (0 to 65 504).
fn clamped(texel: [f32; 3]) -> [f32; 3] {
    texel.map(|c| c.clamp(0.0, MAX_HALF))
}

/// `image` reduced to `width` x `height` texels (fewer than it has on both axes), every texel
/// [`clamped`] as it is read: every texel of the copy is the mean radiance over the solid angle
/// it covers. A separable box filter with fractional weights at the edges of every texel of the
/// copy: along a row by the length each map texel covers (all the texels of a row span the same
/// solid angle), across the rows by the solid angle each map row covers (`cos θ0 - cos θ1`
/// between its polar angles), so a bright spot keeps its light near the poles too. Sums in
/// `f64` in a fixed order; no full-size copy of the map is made.
fn reduced(image: &EquirectImage, width: u32, height: u32) -> EquirectImage {
    let columns: Vec<Vec<(usize, f64)>> = (0..width)
        .map(|x| taps(image.width, width, x, |start, end| end - start))
        .collect();
    let rows: Vec<Vec<(usize, f64)>> = (0..height)
        .map(|y| {
            taps(image.height, height, y, |start, end| {
                libm::cos(std::f64::consts::PI * start) - libm::cos(std::f64::consts::PI * end)
            })
        })
        .collect();
    let narrow_width = width as usize;
    let mut narrow = Vec::with_capacity(narrow_width * image.height as usize);
    for row in image.texels.chunks_exact(image.width as usize) {
        for column in &columns {
            narrow.push(weighted(
                column
                    .iter()
                    .map(|&(x, weight)| (clamped(row[x]).map(f64::from), weight)),
            ));
        }
    }
    let mut texels = Vec::with_capacity(narrow_width * height as usize);
    for row in &rows {
        for x in 0..narrow_width {
            let texel = weighted(
                row.iter()
                    .map(|&(y, weight)| (narrow[y * narrow_width + x], weight)),
            );
            texels.push(texel.map(|c| c as f32));
        }
    }
    EquirectImage {
        width,
        height,
        texels,
    }
}

/// `Σ weight * value` of the `(value, weight)` pairs, in their order.
fn weighted(terms: impl Iterator<Item = ([f64; 3], f64)>) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for (value, weight) in terms {
        for (total, channel) in sum.iter_mut().zip(value) {
            *total += weight * channel;
        }
    }
    sum
}

/// The texels of an axis of `source` texels inside texel `index` of the same axis cut into
/// `target` texels (`target < source`), each with the weight `measure(start, end)` of the part
/// it covers, normalized to add up to 1; `start` and `end` are fractions of the axis. Edges are
/// exact: in units of `1 / (source * target)` of the axis, source texel `j` spans
/// `[j * target, (j + 1) * target)` and target texel `index` spans
/// `[index * source, (index + 1) * source)`.
fn taps(
    source: u32,
    target: u32,
    index: u32,
    measure: impl Fn(f64, f64) -> f64,
) -> Vec<(usize, f64)> {
    let (source, target) = (u64::from(source), u64::from(target));
    let (start, end) = (u64::from(index) * source, u64::from(index + 1) * source);
    let units = (source * target) as f64;
    let mut taps: Vec<(usize, f64)> = (start / target..end.div_ceil(target))
        .filter_map(|j| {
            let (from, to) = (start.max(j * target), end.min((j + 1) * target));
            let weight = measure(from as f64 / units, to as f64 / units);
            (to > from && weight > 0.0).then_some((j as usize, weight))
        })
        .collect();
    let total: f64 = taps.iter().map(|&(_, weight)| weight).sum();
    for (_, weight) in &mut taps {
        *weight /= total;
    }
    taps
}

/// The texel coordinates (u, v) in [0, 1] of the unit `direction` (ADR-0102 mapping).
fn equirect_uv(direction: Vec3) -> (f32, f32) {
    let u = 0.5 + libm::atan2f(direction.x, -direction.z) / TAU;
    let v = libm::acosf(direction.y.clamp(-1.0, 1.0)) / PI;
    (u, v)
}

/// The image along the unit `direction`, bilinear between texel centers: wraps around in u,
/// clamps at the poles.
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
    top.lerp(bottom, fy)
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{Environment, equirect_uv, filtered, taps};
    use crate::bake::scene::{BakeEnvironment, EquirectImage};
    use crate::scene::Sky;
    use crate::{procedural, sh};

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
        // 512 x 256: read through its 64 x 32 copy.
        let image = compass(512);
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
        for d in [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(-1e-7, 0.0, 1.0),
            Vec3::NEG_Y,
        ] {
            assert!(lookup.radiance(d).is_finite(), "{d}");
        }
    }

    /// Radiance times the exact solid angle of the texels, summed over the image (channel 0).
    fn energy(image: &EquirectImage) -> f64 {
        let (width, height) = (image.width as usize, image.height as usize);
        let polar = |row: usize| row as f64 / height as f64 * std::f64::consts::PI;
        image
            .texels
            .iter()
            .enumerate()
            .map(|(index, texel)| {
                let row = index / width;
                let solid_angle = (polar(row).cos() - polar(row + 1).cos())
                    * (std::f64::consts::TAU / width as f64);
                f64::from(texel[0]) * solid_angle
            })
            .sum()
    }

    /// A uniform map `width` texels wide with a square of `size` texels 1000 times brighter
    /// whose top left texel is at `(x, y)`.
    fn sun_map(width: u32, (x, y): (usize, usize), size: usize) -> EquirectImage {
        let mut image =
            EquirectImage::from_texture(&procedural::equirect(width, |_| [1.0; 3])).expect("map");
        for row in y..y + size {
            for column in x..x + size {
                image.texels[row * width as usize + column] = [1000.0; 3];
            }
        }
        image
    }

    #[test]
    fn the_filtered_copy_keeps_what_the_probes_store() {
        // The probes keep SH L2 only: a map with strong band 1 and band 2 terms projects to the
        // same coefficients through its 64 x 32 copy, each within 1% of its exact value, for
        // power-of-two sizes and others alike.
        let radiance = |d: Vec3| {
            let value = 1.0 + 0.4 * d.y + 0.3 * (3.0 * d.z * d.z - 1.0) + 0.3 * d.x * d.y;
            [value, 0.5 * value, 0.25]
        };
        let exact = sh::project(radiance, 64);
        for width in [1024, 1000, 1536] {
            let image = EquirectImage::from_texture(&procedural::equirect(width, radiance))
                .expect("valid map");
            let lookup = Environment::new(&BakeEnvironment::Map {
                image,
                intensity: 1.0,
                rotation_degrees: 0.0,
            });
            let filtered = sh::project(|d| lookup.radiance(d).to_array(), 64);
            for (k, (found, expected)) in filtered.iter().zip(&exact).enumerate() {
                for channel in 0..3 {
                    let (found, expected) = (found[channel], expected[channel]);
                    let tolerance = 0.01 * expected.abs() + 1e-3 * exact[0][channel];
                    assert!(
                        (found - expected).abs() <= tolerance,
                        "{width}: coefficient {k}[{channel}]: {found} vs {expected}"
                    );
                }
            }
        }
    }

    #[test]
    fn large_maps_are_read_through_a_small_filtered_copy() {
        // A uniform sky with a sun of 3 x 3 texels a thousand times brighter.
        let image = sun_map(1024, (600, 100), 3);
        let small = filtered(&image);
        assert_eq!((small.width, small.height), (64, 32));
        // The light is kept, the sun is spread over a texel of 16 x 16.
        let ratio = energy(&small) / energy(&image);
        assert!((ratio - 1.0).abs() < 1e-5, "{ratio}");
        let peak = small.texels.iter().map(|t| t[0]).fold(0.0, f32::max);
        assert!((35.0..37.0).contains(&peak), "{peak}");
        assert!(small.texels.iter().all(|t| t[1] >= 1.0 - 1e-6));
        // Every map taller than 32 texels becomes 64 x 32 with the same light, whatever its
        // size, also with the sun next to a pole, where the rows of the map span very different
        // solid angles: 2000 x 1000 and 3000 x 1500 halve to odd heights, 1536 x 768 would
        // halve to 48 x 24 and 132 x 66 hardly shrinks.
        for (width, sun) in [
            (2000, (1203, 37)),
            (2000, (10, 0)),
            (3000, (2901, 1495)),
            (1536, (700, 3)),
            (132, (5, 64)),
        ] {
            let image = sun_map(width, sun, 2);
            let small = filtered(&image);
            assert_eq!((small.width, small.height), (64, 32), "{width}");
            let ratio = energy(&small) / energy(&image);
            assert!((ratio - 1.0).abs() < 1e-5, "{width} {sun:?}: {ratio}");
        }
        // Maps up to 32 texels high are read as they are, clamped to the half-float range.
        let mut tiny =
            EquirectImage::from_texture(&procedural::equirect(32, |_| [2.0; 3])).expect("map");
        tiny.texels[5] = [1.0e6, -1.0, 3.0];
        let kept = filtered(&tiny);
        assert_eq!((kept.width, kept.height), (32, 16));
        assert_eq!(kept.texels[5], [65_504.0, 0.0, 3.0]);
        assert_eq!(kept.texels[6], [2.0; 3]);
        // A uniform map stays exactly uniform.
        let odd = EquirectImage {
            width: 132,
            height: 66,
            texels: vec![[0.5; 3]; 132 * 66],
        };
        let reduced = filtered(&odd);
        assert_eq!((reduced.width, reduced.height), (64, 32));
        assert!(reduced.texels.iter().all(|t| *t == [0.5; 3]));
        // Texels out of the half-float range are clamped before they are averaged: texel 200
        // of a 128 x 64 map (row 1, column 72) falls in texel 36 of the copy's top row.
        let mut wild = EquirectImage {
            width: 128,
            height: 64,
            texels: vec![[1.0; 3]; 128 * 64],
        };
        wild.texels[200] = [1.0e9, -50.0, 1.0];
        let reduced = filtered(&wild);
        assert!(
            reduced
                .texels
                .iter()
                .flatten()
                .all(|c| (0.0..=65_504.0).contains(c))
        );
        let [red, green, _] = reduced.texels[36];
        assert!(red > 20_000.0 && green < 1.0, "{:?}", reduced.texels[36]);
    }

    #[test]
    fn reduction_taps_cover_their_texel_with_fractional_edges() {
        let length = |start: f64, end: f64| end - start;
        // 5 texels into 2: the middle one is shared.
        let first = taps(5, 2, 0, length);
        let second = taps(5, 2, 1, length);
        let expected_first = [(0, 0.4), (1, 0.4), (2, 0.2)];
        let expected_second = [(2, 0.2), (3, 0.4), (4, 0.4)];
        for (found, expected) in [(first, expected_first), (second, expected_second)] {
            assert_eq!(found.len(), 3);
            for ((j, w), (k, v)) in found.into_iter().zip(expected) {
                assert_eq!(j, k);
                assert!((w - v).abs() < 1e-12, "{w} vs {v}");
            }
        }
        // Exact halving reads two texels each.
        assert_eq!(taps(4, 2, 1, length), [(2, 0.5), (3, 0.5)]);
        // Rows weighted by solid angle: the polar row of a map is the smallest share of the
        // polar row of its copy, and the weights still add up to 1.
        let solid = |start: f64, end: f64| {
            (std::f64::consts::PI * start).cos() - (std::f64::consts::PI * end).cos()
        };
        for (source, target) in [(1000, 32), (768, 32), (66, 32), (1500, 32)] {
            for index in 0..target {
                let row = taps(source, target, index, solid);
                let total: f64 = row.iter().map(|&(_, w)| w).sum();
                assert!((total - 1.0).abs() < 1e-12, "{source}->{target}: {total}");
            }
            let polar = taps(source, target, 0, solid);
            assert!(polar[0].1 < polar[1].1, "{polar:?}");
        }
    }
}
