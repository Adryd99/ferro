//! What a bake computes (ADR-0190): the probe grid, the samples and bounces of every probe, the
//! seed and the worker threads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::error::BakeError;
use crate::probes::ProbeGrid;
use crate::sh::ShCoefficients;

/// Most directions traced from one probe.
pub const MAX_SAMPLES: u32 = 65_536;
/// Most reflections along one path.
pub const MAX_BOUNCES: u32 = 16;
/// Most worker threads.
pub const MAX_THREADS: u32 = 256;

/// The grid and the quality of a bake. The result depends on everything but `threads`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BakeSettings {
    /// World position of the first probe, in meters (as [`ProbeGrid::min`]).
    pub min: [f32; 3],
    /// World position of the last probe, in meters (as [`ProbeGrid::max`]).
    pub max: [f32; 3],
    /// Probes along x, y and z, each at least 1, at most 65 536 in all.
    pub counts: [u32; 3],
    /// Stratified directions traced from every probe, 1 to 65 536.
    pub samples_per_probe: u32,
    /// Diffuse reflections along a path, 0 to 16 (0: only the environment and the emitters the
    /// probe sees).
    pub bounces: u32,
    /// Seed of every probe's random numbers.
    pub seed: u64,
    /// Worker threads, 0 for every available core, at most 256. Does not change the result.
    pub threads: u32,
}

impl Default for BakeSettings {
    /// One probe at the origin, 1024 samples, 3 bounces, seed 0, every core.
    fn default() -> Self {
        Self::new([0.0; 3], [0.0; 3], [1; 3])
    }
}

impl BakeSettings {
    /// A grid of `counts` probes from `min` to `max` with the default quality: 1024 samples per
    /// probe, 3 bounces, seed 0, every core.
    pub fn new(min: [f32; 3], max: [f32; 3], counts: [u32; 3]) -> Self {
        Self {
            min,
            max,
            counts,
            samples_per_probe: 1024,
            bounces: 3,
            seed: 0,
            threads: 0,
        }
    }

    /// Fails with the offending field if the grid is malformed (the rules of
    /// [`ProbeGrid::validate`]) or a value is out of range.
    pub fn validate(&self) -> Result<(), BakeError> {
        self.empty_grid()
            .validate()
            .map_err(|err| BakeError::settings(err.field, err.expected, err.found))?;
        let ranges = [
            ("samples_per_probe", self.samples_per_probe, 1, MAX_SAMPLES),
            ("bounces", self.bounces, 0, MAX_BOUNCES),
            ("threads", self.threads, 0, MAX_THREADS),
        ];
        for (field, value, low, high) in ranges {
            if !(low..=high).contains(&value) {
                return Err(BakeError::settings(
                    field,
                    format!("a value between {low} and {high}"),
                    value,
                ));
            }
        }
        Ok(())
    }

    /// The grid of these settings with every probe black.
    pub(super) fn empty_grid(&self) -> ProbeGrid {
        ProbeGrid::filled(self.min, self.max, self.counts, ShCoefficients::default())
    }

    /// Worker threads to use: `threads`, or every available core for 0, never more than
    /// `probes`.
    pub(super) fn worker_threads(&self, probes: usize) -> usize {
        let wanted = match self.threads {
            0 => std::thread::available_parallelism().map_or(1, |n| n.get()),
            n => n as usize,
        };
        wanted.clamp(1, probes.max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::BakeSettings;

    #[test]
    fn settings_are_validated_with_the_field() {
        let settings = BakeSettings::new([0.0; 3], [4.0, 2.0, 4.0], [5, 3, 5]);
        assert_eq!(settings.validate(), Ok(()));
        assert_eq!(BakeSettings::default().validate(), Ok(()));
        let field = |settings: BakeSettings| {
            settings
                .validate()
                .expect_err("invalid")
                .field()
                .map(str::to_owned)
        };
        let mut bad = settings;
        bad.counts[2] = 0;
        assert_eq!(field(bad).as_deref(), Some("counts[2]"));
        let mut bad = settings;
        bad.max[0] = -1.0;
        assert_eq!(field(bad).as_deref(), Some("max[0]"));
        let mut bad = settings;
        bad.counts = [256, 256, 2];
        assert_eq!(field(bad).as_deref(), Some("counts"));
        for (bad, name) in [
            (
                BakeSettings {
                    samples_per_probe: 0,
                    ..settings
                },
                "samples_per_probe",
            ),
            (
                BakeSettings {
                    bounces: 17,
                    ..settings
                },
                "bounces",
            ),
            (
                BakeSettings {
                    threads: 1000,
                    ..settings
                },
                "threads",
            ),
        ] {
            assert_eq!(field(bad).as_deref(), Some(name));
        }
        let err = BakeSettings {
            bounces: 40,
            ..settings
        }
        .validate()
        .expect_err("too many bounces");
        assert_eq!(
            err.to_string(),
            "bake settings: field `bounces`: expected a value between 0 and 16, found 40"
        );
    }

    #[test]
    fn threads_never_exceed_the_probes() {
        let settings = BakeSettings {
            threads: 8,
            ..BakeSettings::default()
        };
        assert_eq!(settings.worker_threads(3), 3);
        assert_eq!(settings.worker_threads(100), 8);
        let automatic = BakeSettings::default();
        assert!(automatic.worker_threads(1000) >= 1);
    }

    #[test]
    fn settings_round_trip_through_ron() {
        let settings = BakeSettings {
            seed: 42,
            ..BakeSettings::new([-1.0, 0.5, -1.0], [1.0, 2.5, 1.0], [3, 2, 3])
        };
        let text = ferro_core::to_ron(&settings).expect("ron");
        let back: BakeSettings = ferro_core::from_ron(&text, "bake.ron").expect("parse");
        assert_eq!(back, settings);
        assert!(text.contains("min: (-1.0, 0.5, -1.0)"), "{text}");
    }
}
