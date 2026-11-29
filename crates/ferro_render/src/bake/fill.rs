//! Probes inside geometry (ADR-0190): detected by the share of their rays that hit back faces,
//! then filled with the mean of their valid neighbours, pass after pass.

use crate::sh::ShCoefficients;

/// Share of a probe's primary rays that may hit back faces of single-sided materials before
/// the probe counts as inside geometry.
pub const BACKFACE_THRESHOLD: f64 = 0.25;

/// True if a probe whose `backfaces` of `samples` primary rays hit back faces is inside
/// geometry (strictly more than [`BACKFACE_THRESHOLD`] of them).
pub(super) fn is_inside(backfaces: u32, samples: u32) -> bool {
    f64::from(backfaces) > BACKFACE_THRESHOLD * f64::from(samples)
}

/// Replaces the coefficients of every probe that is not `valid` with the mean of its known
/// neighbours along the axes (x, then y, then z; minus before plus), where a neighbour is known
/// if it is valid or was filled by an earlier pass. Each pass reads only what was known when it
/// started, so the order of the probes within a pass does not matter. Returns false, changing
/// nothing, if no probe is valid.
pub(super) fn fill_invalid(
    coefficients: &mut [ShCoefficients],
    valid: &[bool],
    counts: [u32; 3],
) -> bool {
    if !valid.iter().any(|&v| v) {
        return false;
    }
    let [cx, cy, cz] = counts.map(|c| c as usize);
    let mut known = valid.to_vec();
    let mut filled = Vec::new();
    loop {
        filled.clear();
        for index in 0..coefficients.len() {
            if known[index] {
                continue;
            }
            let (x, y, z) = (index % cx, (index / cx) % cy, index / (cx * cy));
            let neighbours = [
                (x > 0).then(|| index - 1),
                (x + 1 < cx).then(|| index + 1),
                (y > 0).then(|| index - cx),
                (y + 1 < cy).then(|| index + cx),
                (z > 0).then(|| index - cx * cy),
                (z + 1 < cz).then(|| index + cx * cy),
            ];
            let mut sum = ShCoefficients::default();
            let mut count = 0u32;
            for neighbour in neighbours.into_iter().flatten().filter(|&n| known[n]) {
                for (total, rgb) in sum.iter_mut().zip(&coefficients[neighbour]) {
                    for (t, c) in total.iter_mut().zip(rgb) {
                        *t += c;
                    }
                }
                count += 1;
            }
            if count > 0 {
                let scale = 1.0 / count as f32;
                filled.push((index, sum.map(|rgb| rgb.map(|c| c * scale))));
            }
        }
        if filled.is_empty() {
            return true;
        }
        for &(index, mean) in &filled {
            coefficients[index] = mean;
            known[index] = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fill_invalid, is_inside};
    use crate::sh::{self, ShCoefficients};

    #[test]
    fn the_threshold_is_a_quarter_of_the_rays() {
        assert!(!is_inside(0, 256));
        assert!(!is_inside(64, 256), "exactly 25% is still outside");
        assert!(is_inside(65, 256));
        assert!(is_inside(128, 256), "under a single-sided floor");
        assert!(is_inside(1, 1));
    }

    #[test]
    fn invalid_probes_take_the_mean_of_their_valid_neighbours() {
        // A 5 x 1 x 1 row: probes 1, 2 and 3 inside a thick wall.
        let mut coefficients: Vec<ShCoefficients> =
            (0..5).map(|i| sh::uniform([i as f32, 1.0, 0.0])).collect();
        let valid = [true, false, false, false, true];
        assert!(fill_invalid(&mut coefficients, &valid, [5, 1, 1]));
        let first = sh::uniform([0.0, 1.0, 0.0]);
        let last = sh::uniform([4.0, 1.0, 0.0]);
        assert_eq!(
            coefficients[1], first,
            "one known neighbour in the first pass"
        );
        assert_eq!(coefficients[3], last);
        // The middle one waits for the second pass and takes the mean of the two filled ones.
        let mean: ShCoefficients =
            std::array::from_fn(|k| std::array::from_fn(|c| (first[k][c] + last[k][c]) * 0.5));
        assert_eq!(coefficients[2], mean);
        assert_eq!(coefficients[0], first, "valid probes are untouched");
    }

    #[test]
    fn grids_without_a_valid_probe_are_left_alone() {
        let mut coefficients = vec![sh::uniform([1.0; 3]); 8];
        let before = coefficients.clone();
        assert!(!fill_invalid(&mut coefficients, &[false; 8], [2, 2, 2]));
        assert_eq!(coefficients, before);
        // In 3D the neighbours along every axis count.
        let mut coefficients = vec![ShCoefficients::default(); 8];
        coefficients[7] = sh::uniform([2.0; 3]);
        let mut valid = [false; 8];
        valid[7] = true;
        assert!(fill_invalid(&mut coefficients, &valid, [2, 2, 2]));
        assert!(coefficients.iter().all(|c| *c == sh::uniform([2.0; 3])));
    }
}
