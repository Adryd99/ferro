//! The box of a scene's light probe grid (ADR-0192): where `ferro bake` puts the probes that
//! `Environment.probes` names, written next to them in the scene's environment.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::limits::Checks;

/// Relative slack of a size over a multiple of the spacing that still counts as that multiple:
/// float noise in a written size does not add a layer of probes.
const SIZE_SLACK: f32 = 1e-4;

/// The box `ferro bake` fills with light probes (ADR-0192), in a scene's environment:
/// `probe_volume: ProbeVolume(min: (-10, -0.25, -10), max: (10, 3, 10))`. The probes sit on the
/// vertices of a regular grid whose first probe is at `min` and last one at `max`, at most
/// `spacing` meters apart along each axis. Keep them off the surfaces (ADR-0190): the lowest layer
/// just under the floor, the rows between the faces of the walls.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProbeVolume {
    /// World position of the first probe, the lowest corner of the grid, in meters.
    pub min: [f32; 3],
    /// World position of the last probe, the highest corner, in meters (at least `min` on every
    /// axis; equal on an axis that has a single probe).
    pub max: [f32; 3],
    /// Largest distance between two neighbouring probes along an axis, in meters (> 0, default 1).
    #[serde(default = "default_spacing")]
    pub spacing: f32,
}

fn default_spacing() -> f32 {
    1.0
}

impl ProbeVolume {
    /// Most probes in a grid: the limit of the renderer's `ProbeGrid` (ADR-0102; `ferro_app`
    /// checks that the two agree).
    pub const MAX_PROBES: u64 = 65_536;

    /// A volume from `min` to `max` with probes at most 1 m apart.
    pub fn new(min: [f32; 3], max: [f32; 3]) -> Self {
        Self {
            min,
            max,
            spacing: default_spacing(),
        }
    }

    /// Probes along x, y and z with at most `spacing` meters between neighbours: `⌈size /
    /// spacing⌉ + 1` per axis, where a size within 0.01 % of a multiple of the spacing counts as
    /// that multiple and an axis of size 0 has one probe. Absurd values saturate (and are more
    /// than [`ProbeVolume::MAX_PROBES`]).
    pub fn counts(&self, spacing: f32) -> [u32; 3] {
        std::array::from_fn(|axis| {
            let cells = ((self.max[axis] - self.min[axis]) / spacing * (1.0 - SIZE_SLACK)).ceil();
            // `as` saturates (a NaN gives 0): an invalid volume still gives counts.
            (cells.max(0.0) as u32).saturating_add(1)
        })
    }

    /// Probes of the grid with `spacing` ([`ProbeVolume::counts`]), exact for any counts.
    pub fn probe_count(&self, spacing: f32) -> u128 {
        self.counts(spacing)
            .iter()
            .map(|&count| u128::from(count))
            .product()
    }

    /// Records the fields outside their limits, named `probe_volume.<field>` (the volume's field
    /// in an `Environment`): finite corners, `max >= min`, a spacing > 0 and at most
    /// [`ProbeVolume::MAX_PROBES`] probes.
    pub(crate) fn check(&self, checks: &mut Checks) {
        let corners_valid = self.min.iter().all(|c| c.is_finite());
        checks.require(
            "probe_volume.min",
            corners_valid,
            "finite positions",
            format!("{:?}", self.min),
        );
        let ordered = self
            .max
            .iter()
            .zip(&self.min)
            .all(|(max, min)| max.is_finite() && max >= min);
        checks.require_related(
            "probe_volume.max",
            "probe_volume.min",
            ordered,
            "finite positions, each at least the one of `min`",
            format_args!("{:?} (`min` is {:?})", self.max, self.min),
        );
        let spacing_valid = self.spacing.is_finite() && self.spacing > 0.0;
        checks.require(
            "probe_volume.spacing",
            spacing_valid,
            "a finite distance > 0",
            self.spacing,
        );
        if corners_valid && ordered && spacing_valid {
            let probes = self.probe_count(self.spacing);
            let [x, y, z] = self.counts(self.spacing);
            checks.require(
                "probe_volume.spacing",
                probes <= u128::from(Self::MAX_PROBES),
                "a spacing that gives at most 65536 probes",
                format_args!("{} ({probes} probes, {x} x {y} x {z})", self.spacing),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::ProbeVolume;
    use crate::limits::Checks;

    fn fields(volume: &ProbeVolume) -> Vec<&'static str> {
        let mut checks = Checks::default();
        volume.check(&mut checks);
        checks.finish().iter().map(|issue| issue.field).collect()
    }

    #[test]
    fn volumes_parse_with_the_default_spacing() {
        let volume: ProbeVolume = RonSlice::document(
            "s.ron",
            "ProbeVolume(min: (-10, -0.25, -10), max: (10, 3, 10))",
        )
        .parse()
        .expect("valid");
        assert_eq!(
            volume,
            ProbeVolume::new([-10.0, -0.25, -10.0], [10.0, 3.0, 10.0])
        );
        assert_eq!(volume.spacing, 1.0);
        let err = RonSlice::document("s.ron", "(min: (0, 0, 0))")
            .parse::<ProbeVolume>()
            .expect_err("max is required");
        assert_eq!(err.field.as_deref(), Some("max"), "{err}");
        let err = RonSlice::document("s.ron", "(min: (0, 0, 0), max: (1, 1, 1), step: 1)")
            .parse::<ProbeVolume>()
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("step"), "{err}");
    }

    #[test]
    fn counts_cover_the_box_with_at_most_the_spacing_between_probes() {
        let volume = ProbeVolume::new([-19.5, -0.25, -19.5], [19.5, 3.5, 19.5]);
        assert_eq!(volume.counts(1.0), [40, 5, 40], "3.75 m need 4 cells");
        assert_eq!(volume.probe_count(1.0), 8000);
        assert_eq!(volume.counts(0.5), [79, 9, 79]);
        // A size a hair over a multiple of the spacing does not add a layer; a real excess does.
        let noisy = ProbeVolume::new([0.0; 3], [3.0001, 3.001, 0.0]);
        assert_eq!(
            noisy.counts(1.0),
            [4, 5, 1],
            "an axis of size 0 has one probe"
        );
        // Absurd values saturate instead of wrapping around.
        let huge = ProbeVolume::new([-1e30; 3], [1e30; 3]);
        assert_eq!(huge.counts(1e-3), [u32::MAX; 3]);
        assert!(huge.probe_count(1e-3) > u128::from(ProbeVolume::MAX_PROBES));
        assert_eq!(volume.counts(f32::NAN), [1; 3]);
    }

    #[test]
    fn out_of_range_fields_are_named() {
        let valid = ProbeVolume::new([-1.0, 0.0, -1.0], [1.0, 2.0, 1.0]);
        assert!(fields(&valid).is_empty());
        let flat = ProbeVolume::new([0.0; 3], [4.0, 0.0, 4.0]);
        assert!(fields(&flat).is_empty(), "a single layer is a valid grid");
        let mut broken = valid;
        broken.min[1] = f32::NAN;
        broken.max[2] = -2.0;
        broken.spacing = 0.0;
        assert_eq!(
            fields(&broken),
            [
                "probe_volume.min",
                "probe_volume.max",
                "probe_volume.spacing"
            ]
        );
        let dense = ProbeVolume {
            spacing: 0.05,
            ..valid
        };
        let mut checks = Checks::default();
        dense.check(&mut checks);
        let issues = checks.finish();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].field, "probe_volume.spacing");
        assert_eq!(issues[0].found, "0.05 (68921 probes, 41 x 41 x 41)");
    }
}
