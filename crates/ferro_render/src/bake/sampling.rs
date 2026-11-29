//! Directions of the bake (ADR-0190): stratified directions over the sphere for a probe's rays,
//! cosine-weighted directions for the bounces. Trigonometry through `libm` only.

use std::f32::consts::{PI, TAU};

use ferro_core::math::Vec3;

/// One stratum of the sphere: a band of equal area in y and a sector of it in φ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stratum {
    /// Band, counted from the top (y = 1).
    row: u32,
    /// Bands of the layout.
    rows: u32,
    /// Sector within the band.
    column: u32,
    /// Sectors of this band.
    columns: u32,
    /// Solid angle of the stratum: the weight of its sample (the weights add up to 4π).
    pub weight: f32,
}

impl Stratum {
    /// The unit direction at `(u, v)` in `[0, 1)²` inside the stratum.
    pub(super) fn direction(&self, u: f32, v: f32) -> Vec3 {
        let y = 1.0 - 2.0 * (self.row as f32 + u) / self.rows as f32;
        let phi = TAU * (self.column as f32 + v) / self.columns as f32;
        let radius = (1.0 - y * y).max(0.0).sqrt();
        let (sin, cos) = libm::sincosf(phi);
        Vec3::new(radius * cos, y, radius * sin)
    }
}

/// The strata of `samples` directions (at least 1): about √(samples/π) bands of equal area,
/// each split into sectors of φ so that the strata are roughly square, `samples` in total.
pub(super) fn strata(samples: u32) -> Vec<Stratum> {
    let samples = samples.max(1);
    let rows = (f64::from(samples) / std::f64::consts::PI)
        .sqrt()
        .round()
        .clamp(1.0, f64::from(samples)) as u32;
    let mut strata = Vec::with_capacity(samples as usize);
    for row in 0..rows {
        // Samples split as evenly as possible between the bands.
        let start = u64::from(row) * u64::from(samples) / u64::from(rows);
        let end = u64::from(row + 1) * u64::from(samples) / u64::from(rows);
        let columns = (end - start) as u32;
        let weight = 4.0 * PI / (rows as f32 * columns as f32);
        strata.extend((0..columns).map(|column| Stratum {
            row,
            rows,
            column,
            columns,
            weight,
        }));
    }
    strata
}

/// A direction around the unit `normal` with a cosine-weighted distribution, from `(u, v)` in
/// `[0, 1)²`; its pdf is `cos θ / π`.
pub(super) fn cosine_direction(normal: Vec3, u: f32, v: f32) -> Vec3 {
    let radius = u.sqrt();
    let (sin, cos) = libm::sincosf(TAU * v);
    let (tangent, bitangent) = basis(normal);
    let height = (1.0 - u).max(0.0).sqrt();
    tangent * (radius * cos) + bitangent * (radius * sin) + normal * height
}

/// Two unit vectors that make an orthonormal basis with the unit `n` (Duff et al., "Building
/// an Orthonormal Basis, Revisited", JCGT 2017).
fn basis(n: Vec3) -> (Vec3, Vec3) {
    let sign = 1.0f32.copysign(n.z);
    let a = -1.0 / (sign + n.z);
    let b = n.x * n.y * a;
    (
        Vec3::new(1.0 + sign * n.x * n.x * a, sign * b, -sign * n.x),
        Vec3::new(b, sign + n.y * n.y * a, -n.y),
    )
}

#[cfg(test)]
mod tests {
    use ferro_core::Rng;
    use ferro_core::math::Vec3;

    use super::{basis, cosine_direction, strata};

    #[test]
    fn strata_cover_the_sphere_once_with_any_count() {
        for samples in [1, 2, 3, 7, 16, 64, 100, 256, 1000, 1024] {
            let layout = strata(samples);
            assert_eq!(layout.len(), samples as usize);
            let total: f64 = layout.iter().map(|s| f64::from(s.weight)).sum();
            assert!(
                (total - 4.0 * std::f64::consts::PI).abs() < 1e-4,
                "{samples}: {total}"
            );
            // Corners of each stratum are unit directions inside its band.
            for stratum in &layout {
                for (u, v) in [(0.0, 0.0), (0.999, 0.999), (0.5, 0.25)] {
                    let d = stratum.direction(u, v);
                    assert!((d.length() - 1.0).abs() < 1e-5, "{d}");
                }
            }
        }
        let layout = strata(1024);
        let rows = layout.iter().map(|s| s.row).max().expect("strata") + 1;
        assert_eq!(rows, 18, "about sqrt(1024 / pi) bands");
        let columns: Vec<u32> = layout.iter().map(|s| s.columns).collect();
        assert!(columns.iter().all(|&c| c == 56 || c == 57), "{columns:?}");
    }

    #[test]
    fn stratified_directions_integrate_the_sphere_evenly() {
        // The mean of y and of y² over the sphere are 0 and 1/3.
        let mut rng = Rng::from_seed(1);
        let layout = strata(256);
        let (mut mean, mut square) = (0.0f64, 0.0f64);
        for stratum in &layout {
            let d = stratum.direction(rng.unit_f32(), rng.unit_f32());
            let w = f64::from(stratum.weight) / (4.0 * std::f64::consts::PI);
            mean += w * f64::from(d.y + d.x);
            square += w * f64::from(d.y * d.y);
        }
        assert!(mean.abs() < 0.02, "{mean}");
        assert!((square - 1.0 / 3.0).abs() < 0.02, "{square}");
    }

    #[test]
    fn cosine_directions_follow_the_cosine_lobe() {
        let mut rng = Rng::from_seed(2);
        for normal in [Vec3::Y, Vec3::NEG_Z, Vec3::new(0.48, -0.6, 0.64)] {
            let (t, b) = basis(normal);
            assert!(
                t.dot(normal).abs() < 1e-6 && b.dot(normal).abs() < 1e-6 && t.dot(b).abs() < 1e-6
            );
            let count = 20_000;
            let mut mean_cos = 0.0;
            for _ in 0..count {
                let d = cosine_direction(normal, rng.unit_f32(), rng.unit_f32());
                assert!((d.length() - 1.0).abs() < 1e-4);
                let cos = d.dot(normal);
                assert!(cos >= -1e-6, "below the surface: {cos}");
                mean_cos += cos / count as f32;
            }
            // E[cos θ] under the pdf cos θ / π is 2/3.
            assert!((mean_cos - 2.0 / 3.0).abs() < 0.01, "{normal}: {mean_cos}");
        }
    }
}
