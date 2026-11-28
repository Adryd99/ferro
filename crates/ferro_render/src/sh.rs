//! Real spherical harmonics up to band 2 (nine coefficients per color channel): the encoding of
//! the light probes and of the environment's irradiance (ADR-0102).
//!
//! The basis order is Y00, Y1-1 (y), Y10 (z), Y11 (x), Y2-2 (xy), Y2-1 (yz), Y20 (3z² - 1),
//! Y21 (xz), Y22 (x² - y²) with the standard real normalization constants, in world space
//! (+Y up). Coefficients of *radiance* `L` are `c = ∫ L(ω) Y(ω) dω`; the renderer convolves
//! them with the clamped cosine to get the diffuse light of a surface.

use ferro_core::math::Vec3;

/// SH L2 coefficients of an RGB function: nine linear RGB triples.
pub type ShCoefficients = [[f32; 3]; 9];

/// The nine basis functions at the unit direction `d`.
pub fn basis(d: Vec3) -> [f32; 9] {
    let (x, y, z) = (d.x, d.y, d.z);
    [
        0.282_095,
        0.488_603 * y,
        0.488_603 * z,
        0.488_603 * x,
        1.092_548 * x * y,
        1.092_548 * y * z,
        0.315_392 * (3.0 * z * z - 1.0),
        1.092_548 * x * z,
        0.546_274 * (x * x - y * y),
    ]
}

/// The coefficients of a radiance that is the same from every direction.
pub fn uniform(radiance: [f32; 3]) -> ShCoefficients {
    // ∫ L Y00 dω = L * 0.282095 * 4π.
    let scale = 0.282_095 * 4.0 * std::f32::consts::PI;
    let mut coefficients = [[0.0; 3]; 9];
    coefficients[0] = radiance.map(|c| c * scale);
    coefficients
}

/// Projects the radiance `radiance(direction)` onto the basis by quadrature over the texel
/// centers of a cube map with `resolution` texels per face edge (solid-angle weights normalized
/// to 4π, like the GPU projection): deterministic, exact for a uniform radiance.
pub fn project(radiance: impl Fn(Vec3) -> [f32; 3], resolution: u32) -> ShCoefficients {
    let n = resolution.max(1);
    let mut sums = [[0.0f64; 3]; 9];
    let mut total_weight = 0.0f64;
    for face in 0..6 {
        for row in 0..n {
            for column in 0..n {
                let s = (column as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                let t = (row as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                let direction = cube_direction(face, s, t);
                let weight = f64::from(texel_solid_angle(s, t));
                let value = radiance(direction.normalize());
                for (sum, y) in sums.iter_mut().zip(basis(direction.normalize())) {
                    for (channel, v) in sum.iter_mut().zip(value) {
                        *channel += f64::from(v) * f64::from(y) * weight;
                    }
                }
                total_weight += weight;
            }
        }
    }
    let normalization = 4.0 * std::f64::consts::PI / total_weight;
    sums.map(|sum| sum.map(|channel| (channel * normalization) as f32))
}

/// Factor of each coefficient that turns radiance into the diffuse radiance of a white
/// Lambertian surface: the clamped-cosine convolution `A_l` divided by π (1, 2/3, 1/4).
const COSINE_LOBE: [f32; 9] = [
    1.0,
    2.0 / 3.0,
    2.0 / 3.0,
    2.0 / 3.0,
    0.25,
    0.25,
    0.25,
    0.25,
    0.25,
];

/// Radiance coefficients convolved for diffuse lighting: evaluating them at a normal gives
/// irradiance / π there.
pub fn convolve(coefficients: &ShCoefficients) -> ShCoefficients {
    let mut out = *coefficients;
    for (rgb, factor) in out.iter_mut().zip(COSINE_LOBE) {
        *rgb = rgb.map(|c| c * factor);
    }
    out
}

/// The value of `coefficients` at the unit direction `d`.
pub fn evaluate(coefficients: &ShCoefficients, d: Vec3) -> [f32; 3] {
    let mut out = [0.0; 3];
    for (rgb, y) in coefficients.iter().zip(basis(d)) {
        for (channel, c) in out.iter_mut().zip(rgb) {
            *channel += c * y;
        }
    }
    out
}

/// Direction through the point (s, t) in [-1, 1]² of cube face `face` (+X, -X, +Y, -Y, +Z, -Z;
/// t grows down the face), as WebGPU and Vulkan lay out cube maps. Not normalized.
fn cube_direction(face: u32, s: f32, t: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1.0, -t, -s),
        1 => Vec3::new(-1.0, -t, s),
        2 => Vec3::new(s, 1.0, t),
        3 => Vec3::new(s, -1.0, -t),
        4 => Vec3::new(s, -t, 1.0),
        _ => Vec3::new(-s, -t, -1.0),
    }
}

/// Relative solid angle of a cube texel centered at (s, t): `1 / (1 + s² + t²)^(3/2)`.
fn texel_solid_angle(s: f32, t: f32) -> f32 {
    let r2 = 1.0 + s * s + t * t;
    1.0 / (r2 * r2.sqrt())
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{basis, convolve, cube_direction, evaluate, project, uniform};

    #[test]
    fn the_basis_is_orthonormal_under_the_quadrature() {
        for i in 0..9 {
            let coefficients = project(
                |d| {
                    let y = basis(d)[i];
                    [y, 0.0, 0.0]
                },
                24,
            );
            for (j, rgb) in coefficients.iter().enumerate() {
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!(
                    (rgb[0] - expected).abs() < 2e-3,
                    "<Y{i}, Y{j}> = {}",
                    rgb[0]
                );
            }
        }
    }

    #[test]
    fn a_uniform_radiance_lights_every_normal_equally() {
        let projected = project(|_| [0.5, 1.0, 2.0], 8);
        let exact = uniform([0.5, 1.0, 2.0]);
        for (a, b) in projected.iter().zip(exact) {
            for (x, y) in a.iter().zip(b) {
                assert!((x - y).abs() < 1e-4, "{a:?} vs {b:?}");
            }
        }
        let diffuse = convolve(&exact);
        for n in [Vec3::X, Vec3::NEG_Y, Vec3::new(0.6, 0.0, 0.8)] {
            let [r, g, b] = evaluate(&diffuse, n);
            assert!((r - 0.5).abs() < 1e-4 && (g - 1.0).abs() < 1e-4 && (b - 2.0).abs() < 1e-4);
        }
    }

    #[test]
    fn a_bright_upper_hemisphere_gives_one_plus_cos_over_two() {
        // E(θ)/π = L (1 + cos θ) / 2 for a hemisphere of radiance L: exact in L2 (ADR-0102).
        let sky = project(|d| if d.y > 0.0 { [1.0; 3] } else { [0.0; 3] }, 64);
        let diffuse = convolve(&sky);
        for (normal, expected) in [
            (Vec3::Y, 1.0),
            (Vec3::X, 0.5),
            (Vec3::NEG_Y, 0.0),
            (Vec3::new(0.0, 0.5, 0.75f32.sqrt()), 0.75),
        ] {
            let value = evaluate(&diffuse, normal)[0];
            assert!((value - expected).abs() < 0.02, "{normal}: {value}");
        }
    }

    #[test]
    fn cube_faces_follow_the_webgpu_layout() {
        // Face centers point along their axis, and t grows downwards on the side faces.
        let axes = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];
        for (face, axis) in axes.iter().enumerate() {
            assert_eq!(cube_direction(face as u32, 0.0, 0.0), *axis);
        }
        assert!(
            cube_direction(4, 0.0, 1.0).y < 0.0,
            "+Z: bottom row looks down"
        );
        assert!(
            cube_direction(4, 1.0, 0.0).x > 0.0,
            "+Z: right column looks along +X"
        );
        assert!(
            cube_direction(2, 0.0, 1.0).z > 0.0,
            "+Y: bottom row looks along +Z"
        );
    }
}
