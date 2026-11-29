//! Light probe grids (ADR-0102): the data format that `ferro bake` writes (M10) and its GPU
//! form, sampled by the forward passes with trilinear blending.

use bytemuck::{Pod, Zeroable};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::sh::{self, ShCoefficients};

/// Most probes in a grid (9.4 MB of GPU coefficients).
pub const MAX_PROBES: usize = 65_536;

/// A regular grid of light probes, each the SH L2 projection of the radiance arriving at its
/// position (ADR-0102): diffuse bounced light at almost no cost.
///
/// Probes sit on the vertices of the grid: probe `(0, 0, 0)` at `min`, the last one at `max`,
/// `counts[axis]` of them evenly spaced along each axis. An axis with a single probe has no
/// bounds. `coefficients` lists the probes with x fastest, then y, then z, in the basis order
/// of [`crate::sh`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProbeGrid {
    /// World position of the first probe, in meters.
    pub min: [f32; 3],
    /// World position of the last probe, in meters (`max[axis] > min[axis]` on every axis with
    /// more than one probe).
    pub max: [f32; 3],
    /// Probes along x, y and z, each at least 1.
    pub counts: [u32; 3],
    /// SH L2 coefficients of the incident radiance of every probe (linear RGB).
    pub coefficients: Vec<ShCoefficients>,
}

/// A field of a [`ProbeGrid`] outside its valid range.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("field `{field}`: expected {expected}, found {found}")]
pub struct ProbeGridError {
    /// Field path, e.g. `coefficients[12][4]`.
    pub field: String,
    /// What a valid value looks like.
    pub expected: String,
    /// What was found.
    pub found: String,
}

impl ProbeGridError {
    fn new(
        field: impl Into<String>,
        expected: impl Into<String>,
        found: impl Into<String>,
    ) -> Self {
        Self {
            field: field.into(),
            expected: expected.into(),
            found: found.into(),
        }
    }
}

/// Number of probes `counts` describe, exact: three `u32` never overflow a `u128`.
fn total_probes(counts: [u32; 3]) -> u128 {
    counts.iter().map(|&c| u128::from(c)).product()
}

impl ProbeGrid {
    /// A grid whose probes all see `coefficients`. Counts of more than [`MAX_PROBES`] probes
    /// give a grid without coefficients, which [`Self::validate`] rejects.
    pub fn filled(
        min: [f32; 3],
        max: [f32; 3],
        counts: [u32; 3],
        coefficients: ShCoefficients,
    ) -> Self {
        let count = usize::try_from(total_probes(counts))
            .ok()
            .filter(|&count| count <= MAX_PROBES)
            .unwrap_or(0);
        Self {
            min,
            max,
            counts,
            coefficients: vec![coefficients; count],
        }
    }

    /// Number of probes the counts describe, `usize::MAX` if they describe more.
    pub fn probe_count(&self) -> usize {
        usize::try_from(total_probes(self.counts)).unwrap_or(usize::MAX)
    }

    /// Index in `coefficients` of the probe at grid position `(x, y, z)`.
    pub fn index(&self, x: u32, y: u32, z: u32) -> usize {
        let [cx, cy, _] = self.counts.map(|c| c as usize);
        (z as usize * cy + y as usize) * cx + x as usize
    }

    /// Fails with the offending field if the grid is malformed.
    pub fn validate(&self) -> Result<(), ProbeGridError> {
        for (axis, (&count, name)) in self.counts.iter().zip(["x", "y", "z"]).enumerate() {
            if count == 0 {
                return Err(ProbeGridError::new(
                    format!("counts[{axis}]"),
                    format!("at least one probe along {name}"),
                    "0",
                ));
            }
            let (min, max) = (self.min[axis], self.max[axis]);
            if !(min.is_finite() && max.is_finite()) {
                return Err(ProbeGridError::new(
                    format!("min[{axis}] / max[{axis}]"),
                    "finite positions",
                    format!("{min} / {max}"),
                ));
            }
            if count > 1 && max <= min {
                return Err(ProbeGridError::new(
                    format!("max[{axis}]"),
                    format!("a position above min[{axis}] = {min} ({count} probes along {name})"),
                    max.to_string(),
                ));
            }
        }
        let total = total_probes(self.counts);
        let expected = match usize::try_from(total) {
            Ok(expected) if expected <= MAX_PROBES => expected,
            _ => {
                return Err(ProbeGridError::new(
                    "counts",
                    format!("at most {MAX_PROBES} probes"),
                    format!("{total} probes ({:?})", self.counts),
                ));
            }
        };
        if self.coefficients.len() != expected {
            return Err(ProbeGridError::new(
                "coefficients",
                format!("{expected} probes ({:?})", self.counts),
                format!("{} probes", self.coefficients.len()),
            ));
        }
        for (probe, coefficients) in self.coefficients.iter().enumerate() {
            if let Some(index) = coefficients
                .iter()
                .position(|rgb| rgb.iter().any(|c| !c.is_finite()))
            {
                return Err(ProbeGridError::new(
                    format!("coefficients[{probe}][{index}]"),
                    "finite values",
                    format!("{:?}", coefficients[index]),
                ));
            }
        }
        Ok(())
    }

    /// The GPU description of the grid (bounds, spacing, fade distance).
    pub(crate) fn uniform(&self) -> ProbeGridUniform {
        let mut inv_spacing = [0.0; 4];
        let mut fade = f32::INFINITY;
        for axis in 0..3 {
            let count = self.counts[axis];
            if count > 1 {
                let spacing = (self.max[axis] - self.min[axis]) / (count - 1) as f32;
                inv_spacing[axis] = 1.0 / spacing;
                fade = fade.min(0.5 * spacing);
            }
        }
        let [x0, y0, z0] = self.min;
        let [x1, y1, z1] = self.max;
        let [cx, cy, cz] = self.counts;
        ProbeGridUniform {
            min: [x0, y0, z0, 1.0],
            max: [x1, y1, z1, if fade.is_finite() { fade } else { 1.0 }],
            inv_spacing,
            counts: [cx, cy, cz, 0],
        }
    }

    /// Coefficients convolved for diffuse light, nine `vec4` per probe (the storage buffer).
    pub(crate) fn gpu_coefficients(&self) -> Vec<[f32; 4]> {
        self.coefficients
            .iter()
            .flat_map(sh::convolve)
            .map(|[r, g, b]| [r, g, b, 0.0])
            .collect()
    }
}

/// GPU mirror of the WGSL `ProbeGridInfo` struct (64 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct ProbeGridUniform {
    /// xyz: first probe; w: 1 when a grid is bound.
    min: [f32; 4],
    /// xyz: last probe; w: distance over which the probes fade out outside the box.
    max: [f32; 4],
    /// xyz: probes per meter along each axis, 0 on single-probe axes.
    inv_spacing: [f32; 4],
    /// xyz: probes per axis.
    counts: [u32; 4],
}

impl ProbeGridUniform {
    /// No grid: every lookup falls back to the environment.
    pub(crate) fn none() -> Self {
        Self {
            min: [0.0; 4],
            max: [0.0, 0.0, 0.0, 1.0],
            inv_spacing: [0.0; 4],
            counts: [1, 1, 1, 0],
        }
    }
}

#[cfg(test)]
impl ProbeGridUniform {
    /// Every field with its byte offset (layout test, ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("min", offset_of!(Self, min)),
            ("max", offset_of!(Self, max)),
            ("inv_spacing", offset_of!(Self, inv_spacing)),
            ("counts", offset_of!(Self, counts)),
        ]
    }
}

/// A probe grid on the GPU: its description and its coefficients.
#[derive(Debug)]
pub(crate) struct GpuProbeGrid {
    pub uniform: wgpu::Buffer,
    pub coefficients: wgpu::Buffer,
}

impl GpuProbeGrid {
    /// Uploads `uniform` and `coefficients` (nine `vec4` per probe, at least one probe).
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        uniform: &ProbeGridUniform,
        coefficients: &[[f32; 4]],
    ) -> Self {
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size_of::<ProbeGridUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform_buffer, 0, bytemuck::bytes_of(uniform));
        let bytes: &[u8] = bytemuck::cast_slice(coefficients);
        let size = (bytes.len() as u64).max(9 * 16);
        let coefficient_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !bytes.is_empty() {
            queue.write_buffer(&coefficient_buffer, 0, bytes);
        }
        Self {
            uniform: uniform_buffer,
            coefficients: coefficient_buffer,
        }
    }

    /// The grid bound when a scene has none.
    pub(crate) fn none(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::new(
            device,
            queue,
            "no light probes",
            &ProbeGridUniform::none(),
            &[[0.0; 4]; 9],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_PROBES, ProbeGrid};
    use crate::sh;

    fn grid() -> ProbeGrid {
        ProbeGrid::filled(
            [0.0, 0.0, 0.0],
            [4.0, 2.0, 1.0],
            [3, 2, 1],
            sh::uniform([1.0, 0.5, 0.25]),
        )
    }

    #[test]
    fn grids_are_validated_with_the_field() {
        assert_eq!(grid().validate(), Ok(()));
        assert_eq!(grid().probe_count(), 6);
        assert_eq!(grid().index(2, 1, 0), 5);
        let mut bad = grid();
        bad.counts[1] = 0;
        assert_eq!(bad.validate().map_err(|e| e.field), Err("counts[1]".into()));
        let mut bad = grid();
        bad.max[0] = 0.0;
        let err = bad.validate().expect_err("empty extent");
        assert_eq!(
            err.to_string(),
            "field `max[0]`: expected a position above min[0] = 0 (3 probes along x), found 0"
        );
        let mut bad = grid();
        bad.coefficients.pop();
        assert_eq!(
            bad.validate().map_err(|e| e.field),
            Err("coefficients".into())
        );
        let mut bad = grid();
        bad.coefficients[4][2][1] = f32::NAN;
        assert_eq!(
            bad.validate().map_err(|e| e.field),
            Err("coefficients[4][2]".into())
        );
        let huge = ProbeGrid {
            counts: [256, 256, 2],
            coefficients: Vec::new(),
            ..grid()
        };
        assert!(huge.validate().is_err() && 256 * 256 * 2 > MAX_PROBES);
        // A single probe along z: no bounds on that axis, any z extent is fine.
        assert_eq!(grid().max[2], 1.0);
    }

    #[test]
    fn counts_whose_product_overflows_are_errors_not_panics() {
        // 2^31 · 2^31 · 4 = 2^64: a usize product overflows (a panic in debug builds) or wraps
        // to 0 probes and would accept the empty coefficient list (release builds).
        for counts in [
            [1 << 31, 1 << 31, 4],
            [u32::MAX; 3],
            [1 << 22, 1 << 22, 1 << 20],
        ] {
            let broken = ProbeGrid {
                min: [0.0; 3],
                max: [1.0; 3],
                counts,
                coefficients: Vec::new(),
            };
            let err = broken.validate().expect_err("too many probes");
            assert_eq!(err.field, "counts", "{counts:?}");
            let total: u128 = counts.iter().map(|&c| u128::from(c)).product();
            assert!(err.found.starts_with(&total.to_string()), "{err}");
            assert_eq!(broken.probe_count(), usize::MAX);
            let filled = ProbeGrid::filled([0.0; 3], [1.0; 3], counts, sh::uniform([1.0; 3]));
            assert!(filled.coefficients.is_empty(), "nothing allocated");
            assert_eq!(filled.validate().map_err(|e| e.field), Err("counts".into()));
        }
        let err = ProbeGrid {
            counts: [1 << 31, 1 << 31, 4],
            coefficients: Vec::new(),
            ..grid()
        }
        .validate()
        .expect_err("too many probes");
        assert_eq!(
            err.to_string(),
            "field `counts`: expected at most 65536 probes, found 18446744073709551616 probes \
             ([2147483648, 2147483648, 4])"
        );
    }

    #[test]
    fn the_uniform_describes_spacing_and_fade() {
        let uniform = grid().uniform();
        assert_eq!(uniform.min, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(uniform.inv_spacing, [0.5, 0.5, 0.0, 0.0]);
        assert_eq!(uniform.max[3], 1.0, "half of the 2 m spacing");
        assert_eq!(uniform.counts, [3, 2, 1, 0]);
        let coefficients = grid().gpu_coefficients();
        assert_eq!(coefficients.len(), 6 * 9);
        let expected = sh::convolve(&sh::uniform([1.0, 0.5, 0.25]))[0];
        assert_eq!(coefficients[0][..3], expected);
    }

    #[test]
    fn grids_round_trip_through_ron_and_reject_unknown_fields() {
        let text = ferro_core::to_ron(&grid()).expect("ron");
        let back: ProbeGrid = ferro_core::from_ron(&text, "baked/a.probes").expect("parse");
        assert_eq!(back, grid());
        let err =
            ferro_core::from_ron::<ProbeGrid>("(min: (0.0, 0.0, 0.0), maxx: (1.0, 1.0, 1.0))", "a")
                .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("ProbeGrid.maxx"));
        let schema = serde_json::to_string(&schemars::schema_for!(ProbeGrid)).expect("schema");
        assert!(schema.contains("coefficients") && schema.contains("counts"));
    }
}
