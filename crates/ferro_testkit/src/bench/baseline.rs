//! Comparison of a bench with a baseline (ADR-0203): two reports of the same setup, adapter and
//! build profile; the minimum of every time series (its cost without the noise, which only adds
//! time: a lower GPU clock, a busy CPU) against a relative tolerance and an absolute noise floor,
//! the frame counters for information.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::report::{BenchReport, BenchSetup, Series};

/// Default relative tolerance of the minimum of a series: 25 %.
pub const DEFAULT_TOLERANCE: f64 = 0.25;

/// Default noise floor: changes below 0.05 ms are noise.
pub const DEFAULT_NOISE_FLOOR_MS: f64 = 0.05;

/// Largest relative tolerance accepted (10 000 %).
pub const MAX_TOLERANCE: f64 = 100.0;

/// When the change of the minimum of a series is a regression.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tolerance {
    /// How much slower the minimum of a series may get, relative to the baseline (0.25 = 25 %).
    pub relative: f64,
    /// Changes smaller than this, in milliseconds, are noise.
    pub noise_floor_ms: f64,
}

impl Default for Tolerance {
    /// [`DEFAULT_TOLERANCE`] and [`DEFAULT_NOISE_FLOOR_MS`].
    fn default() -> Self {
        Self {
            relative: DEFAULT_TOLERANCE,
            noise_floor_ms: DEFAULT_NOISE_FLOOR_MS,
        }
    }
}

impl Tolerance {
    /// Fails with what is wrong when a value is not finite, negative, or the relative tolerance
    /// is above [`MAX_TOLERANCE`].
    pub fn validate(&self) -> Result<(), String> {
        if !(self.relative.is_finite() && (0.0..=MAX_TOLERANCE).contains(&self.relative)) {
            return Err(format!(
                "the relative tolerance must be between 0 and {MAX_TOLERANCE} (0.25 is 25 %), \
                 found {}",
                self.relative
            ));
        }
        if !(self.noise_floor_ms.is_finite() && self.noise_floor_ms >= 0.0) {
            return Err(format!(
                "the noise floor must be a number of milliseconds of 0 or more, found {}",
                self.noise_floor_ms
            ));
        }
        Ok(())
    }

    /// The status of a time that went from `baseline` to `current` milliseconds: regressed
    /// when it grew by more than the relative tolerance and by more than the noise floor,
    /// improved when the baseline would be such a regression of the new time.
    pub fn classify(&self, baseline: f64, current: f64) -> TimeStatus {
        let slower = |from: f64, to: f64| {
            to - from > self.noise_floor_ms && to > from * (1.0 + self.relative)
        };
        if slower(baseline, current) {
            TimeStatus::Regressed
        } else if slower(current, baseline) {
            TimeStatus::Improved
        } else {
            TimeStatus::Same
        }
    }
}

/// How a time series changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TimeStatus {
    /// Within the tolerance or the noise floor.
    Same,
    /// Slower beyond both: the bench fails.
    Regressed,
    /// Faster beyond both: a new baseline would keep the gain.
    Improved,
    /// Measured now, not in the baseline (a new system or pass).
    New,
    /// In the baseline, not measured now.
    Missing,
}

/// How a frame counter changed (counters never fail a bench).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CounterStatus {
    /// The same median.
    Same,
    /// Another median.
    Changed,
    /// Counted now, not in the baseline.
    New,
    /// In the baseline, not counted now.
    Missing,
}

/// The change of one time series.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimeChange {
    /// The series (`cpu.tick`, `cpu.system.physics_step`, `gpu.pass.opaque`, ...).
    pub series: String,
    /// Its minimum in the baseline, in milliseconds.
    pub baseline_ms: Option<f64>,
    /// Its minimum now, in milliseconds.
    pub current_ms: Option<f64>,
    /// `current / baseline - 1` (0.1 is 10 % slower), when both exist and the baseline is not 0.
    pub change: Option<f64>,
    /// What the change means.
    pub status: TimeStatus,
}

/// The change of one frame counter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CounterChange {
    /// The counter (`draw_calls`, ...).
    pub counter: String,
    /// Its median in the baseline.
    pub baseline: Option<u64>,
    /// Its median now.
    pub current: Option<u64>,
    /// What changed.
    pub status: CounterStatus,
}

/// A bench compared with its baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BaselineComparison {
    /// The tolerance of the comparison.
    pub tolerance: Tolerance,
    /// Series that regressed.
    pub regressed: usize,
    /// Series that improved.
    pub improved: usize,
    /// Every time series of the two reports: those measured now in report order, then those
    /// only in the baseline.
    pub times: Vec<TimeChange>,
    /// Every counter of the two reports, by name.
    pub counters: Vec<CounterChange>,
    /// Differences that do not prevent the comparison (driver, frames, version, ...).
    pub warnings: Vec<String>,
}

impl BaselineComparison {
    /// Whether no series regressed.
    pub fn passed(&self) -> bool {
        self.regressed == 0
    }

    /// The series with `status`, in order.
    pub fn with_status(&self, status: TimeStatus) -> impl Iterator<Item = &TimeChange> {
        self.times
            .iter()
            .filter(move |change| change.status == status)
    }
}

/// Why a bench cannot be compared with a baseline: it measured something else.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("the baseline was measured differently: {}", .differences.join("; "))]
pub struct Incompatible {
    /// Each difference (`size: 2560x1440 in the baseline, 960x540 now`).
    pub differences: Vec<String>,
}

/// `current` compared with `baseline`: the minimum of every time series against `tolerance`,
/// or an error when they measured different things (scene, camera, view, size, seed, input,
/// `--set`, adapter, build profile).
pub fn compare(
    baseline: &BenchReport,
    current: &BenchReport,
    tolerance: Tolerance,
) -> Result<BaselineComparison, Incompatible> {
    let differences = differences(&Identity::of(baseline), &Identity::of(current));
    if !differences.is_empty() {
        return Err(Incompatible { differences });
    }
    let times = time_changes(&baseline.series(), &current.series(), tolerance);
    let count = |status| times.iter().filter(|c| c.status == status).count();
    Ok(BaselineComparison {
        tolerance,
        regressed: count(TimeStatus::Regressed),
        improved: count(TimeStatus::Improved),
        counters: counter_changes(baseline, current),
        warnings: warnings(baseline, current),
        times,
    })
}

/// Collects `what: <baseline> in the baseline, <current> now` for the values that differ.
#[derive(Default)]
struct Differences(Vec<String>);

impl Differences {
    fn check(&mut self, what: &str, baseline: String, current: String) {
        if baseline != current {
            self.0
                .push(format!("{what}: {baseline} in the baseline, {current} now"));
        }
    }
}

/// `text` between backticks.
fn quoted(text: &str) -> String {
    format!("`{text}`")
}

/// An optional text, `none` when absent.
fn optional(text: Option<&str>) -> String {
    text.map_or_else(|| "none".to_owned(), quoted)
}

/// A list of texts, `none` when empty.
fn list(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_owned()
    } else {
        items
            .iter()
            .map(|item| quoted(item))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Checks, before measuring, that `baseline` can be compared with a bench of `setup` on the
/// adapter whose key is `adapter_key`, with a build of `profile`; the camera of `setup` is
/// checked only if `camera_known` (the default camera of a scene is known after the first
/// frame).
pub fn check_before(
    baseline: &BenchReport,
    setup: &BenchSetup,
    adapter_key: &str,
    profile: &str,
    camera_known: bool,
) -> Result<(), Incompatible> {
    let baseline = Identity {
        camera: camera_known,
        ..Identity::of(baseline)
    };
    let planned = Identity {
        setup,
        adapter: adapter_key,
        profile,
        camera: camera_known,
    };
    let differences = differences(&baseline, &planned);
    if differences.is_empty() {
        Ok(())
    } else {
        Err(Incompatible { differences })
    }
}

/// What must be equal for two benches to be compared.
struct Identity<'a> {
    setup: &'a BenchSetup,
    adapter: &'a str,
    profile: &'a str,
    /// Whether the camera is compared.
    camera: bool,
}

impl<'a> Identity<'a> {
    fn of(report: &'a BenchReport) -> Self {
        Self {
            setup: &report.setup,
            adapter: &report.adapter.key,
            profile: &report.build.profile,
            camera: true,
        }
    }
}

/// What makes two benches measure different things.
fn differences(baseline: &Identity<'_>, current: &Identity<'_>) -> Vec<String> {
    let (b, c) = (baseline.setup, current.setup);
    let mut out = Differences::default();
    out.check("scene", quoted(&b.scene), quoted(&c.scene));
    if baseline.camera && current.camera {
        out.check("camera", quoted(&b.camera), quoted(&c.camera));
    }
    out.check("view", quoted(&b.view), quoted(&c.view));
    out.check(
        "size",
        format!("{}x{}", b.width, b.height),
        format!("{}x{}", c.width, c.height),
    );
    out.check("seed", b.seed.to_string(), c.seed.to_string());
    out.check(
        "input",
        optional(b.input.as_deref()),
        optional(c.input.as_deref()),
    );
    out.check("--set", list(&b.set), list(&c.set));
    out.check("adapter", quoted(baseline.adapter), quoted(current.adapter));
    out.check(
        "build profile",
        baseline.profile.to_owned(),
        current.profile.to_owned(),
    );
    out.0
}

/// What differs between two comparable reports without preventing the comparison.
fn warnings(baseline: &BenchReport, current: &BenchReport) -> Vec<String> {
    let (b, c) = (&baseline.build, &current.build);
    let mut out = Differences::default();
    out.check("version", b.version.clone(), c.version.clone());
    out.check(
        "system",
        format!("{} {}", b.os, b.arch),
        format!("{} {}", c.os, c.arch),
    );
    out.check("features", list(&b.features), list(&c.features));
    let driver = |report: &BenchReport| {
        quoted(&format!(
            "{} {}",
            report.adapter.driver, report.adapter.driver_info
        ))
    };
    out.check("driver", driver(baseline), driver(current));
    out.check(
        "timestamp queries",
        baseline.adapter.timestamp_queries.to_string(),
        current.adapter.timestamp_queries.to_string(),
    );
    let (bs, cs) = (&baseline.setup, &current.setup);
    out.check("frames", bs.frames.to_string(), cs.frames.to_string());
    out.check("warmup", bs.warmup.to_string(), cs.warmup.to_string());
    out.check(
        "tick rate",
        bs.tick_rate.to_string(),
        cs.tick_rate.to_string(),
    );
    out.0
}

/// The minimum of the series called `name`, if it was measured.
fn minimum(series: &[Series<'_>], name: &str) -> Option<f64> {
    series
        .iter()
        .find(|series| series.full_name() == name)
        .and_then(|series| series.summary)
        .map(|summary| summary.min)
}

/// The change of the minimum of every measured series: those of `current` in order, then those
/// only in `baseline`.
fn time_changes(
    baseline: &[Series<'_>],
    current: &[Series<'_>],
    tolerance: Tolerance,
) -> Vec<TimeChange> {
    let measured = |series: &[Series<'_>]| -> Vec<String> {
        series
            .iter()
            .filter(|series| series.summary.is_some())
            .map(Series::full_name)
            .collect()
    };
    let mut names = measured(current);
    for name in measured(baseline) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let (before, now) = (minimum(baseline, &name), minimum(current, &name));
            let status = match (before, now) {
                (Some(before), Some(now)) => tolerance.classify(before, now),
                (None, _) => TimeStatus::New,
                (_, None) => TimeStatus::Missing,
            };
            let change = match (before, now) {
                (Some(before), Some(now)) if before > 0.0 => {
                    Some(((now / before - 1.0) * 1e4).round() / 1e4)
                }
                _ => None,
            };
            TimeChange {
                series: name,
                baseline_ms: before,
                current_ms: now,
                change,
                status,
            }
        })
        .collect()
}

/// The change of every counter of the two reports, by name.
fn counter_changes(baseline: &BenchReport, current: &BenchReport) -> Vec<CounterChange> {
    let mut names: Vec<&String> = baseline
        .counters
        .keys()
        .chain(current.counters.keys())
        .collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let before = baseline.counters.get(name).map(|range| range.median);
            let now = current.counters.get(name).map(|range| range.median);
            let status = match (before, now) {
                (Some(before), Some(now)) if before == now => CounterStatus::Same,
                (Some(_), Some(_)) => CounterStatus::Changed,
                (None, _) => CounterStatus::New,
                (_, None) => CounterStatus::Missing,
            };
            CounterChange {
                counter: name.clone(),
                baseline: before,
                current: now,
                status,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        CounterStatus, DEFAULT_NOISE_FLOOR_MS, DEFAULT_TOLERANCE, TimeStatus, Tolerance,
        check_before, compare,
    };
    use crate::bench::report::tests::report;
    use crate::bench::stats::{CounterRange, Summary};

    fn summary(median: f64) -> Summary {
        Summary::of(&[median]).expect("one value")
    }

    fn status(comparison: &super::BaselineComparison, series: &str) -> TimeStatus {
        comparison
            .times
            .iter()
            .find(|change| change.series == series)
            .unwrap_or_else(|| panic!("{series} in {:?}", comparison.times))
            .status
    }

    #[test]
    fn the_same_report_passes_with_every_series_the_same() {
        let report = report();
        let comparison = compare(&report, &report, Tolerance::default()).expect("comparable");
        assert!(comparison.passed());
        assert_eq!((comparison.regressed, comparison.improved), (0, 0));
        assert!(
            comparison
                .times
                .iter()
                .all(|change| change.status == TimeStatus::Same && change.change == Some(0.0))
        );
        assert_eq!(comparison.times.len(), report.series().len());
        assert!(comparison.warnings.is_empty(), "{:?}", comparison.warnings);
        assert!(
            comparison
                .counters
                .iter()
                .all(|change| change.status == CounterStatus::Same)
        );
        assert_eq!(
            (
                comparison.tolerance.relative,
                comparison.tolerance.noise_floor_ms
            ),
            (DEFAULT_TOLERANCE, DEFAULT_NOISE_FLOOR_MS)
        );
    }

    #[test]
    fn a_minimum_regresses_beyond_both_the_tolerance_and_the_noise_floor() {
        let baseline = report();
        let mut current = baseline.clone();
        // opaque 0.3 -> 0.6 ms at the minimum: +100 % and +0.3 ms.
        current.gpu.passes[0].ms = Some(summary(0.6));
        // tonemap 0.1 -> 0.12 ms: +20 %, within the tolerance.
        current.gpu.passes[1].ms = Some(summary(0.12));
        // physics_step 0.001 -> 0.002 ms: +100 %, below the noise floor.
        current.cpu.systems[0].ms = summary(0.002);
        // capture 5 -> 3 ms: the baseline is a regression of the new minimum.
        current.cpu.capture_ms = summary(3.0);
        let comparison = compare(&baseline, &current, Tolerance::default()).expect("comparable");
        assert!(!comparison.passed());
        assert_eq!((comparison.regressed, comparison.improved), (1, 1));
        assert_eq!(
            status(&comparison, "gpu.pass.opaque"),
            TimeStatus::Regressed
        );
        assert_eq!(status(&comparison, "gpu.pass.tonemap"), TimeStatus::Same);
        assert_eq!(
            status(&comparison, "cpu.system.physics_step"),
            TimeStatus::Same
        );
        assert_eq!(status(&comparison, "cpu.capture"), TimeStatus::Improved);
        let opaque = comparison
            .with_status(TimeStatus::Regressed)
            .next()
            .expect("one");
        assert_eq!(
            (opaque.baseline_ms, opaque.current_ms, opaque.change),
            (Some(0.3), Some(0.6), Some(1.0)),
            "the minimums of the series"
        );
        assert_eq!(
            comparison
                .with_status(TimeStatus::Improved)
                .map(|change| change.change)
                .collect::<Vec<_>>(),
            [Some(-0.4)]
        );
        // A wider tolerance accepts the same numbers.
        let wide = Tolerance {
            relative: 1.0,
            noise_floor_ms: 0.0,
        };
        let comparison = compare(&baseline, &current, wide).expect("comparable");
        assert!(comparison.passed(), "{:?}", comparison.times);
        assert_eq!(
            status(&comparison, "gpu.pass.opaque"),
            TimeStatus::Same,
            "+100 % is not above a tolerance of 100 %"
        );
    }

    #[test]
    fn a_slower_clock_moves_the_medians_but_not_the_minimum() {
        let baseline = report();
        // Most frames at a lower GPU clock: the median of opaque goes from 0.4 to 0.6 ms
        // (+50 %), its fastest frame stays at 0.3 ms.
        let mut slow_clock = baseline.clone();
        slow_clock.gpu.passes[0].ms = Summary::of(&[0.3, 0.6, 0.6, 0.6]);
        let comparison = compare(&baseline, &slow_clock, Tolerance::default()).expect("comparable");
        assert!(comparison.passed(), "{:?}", comparison.times);
        assert_eq!(status(&comparison, "gpu.pass.opaque"), TimeStatus::Same);
        // A slower pass is slower in every frame, the fastest one too.
        let mut slower = baseline.clone();
        slower.gpu.passes[0].ms = Summary::of(&[0.45, 0.6, 0.6, 0.6]);
        let comparison = compare(&baseline, &slower, Tolerance::default()).expect("comparable");
        assert_eq!(
            status(&comparison, "gpu.pass.opaque"),
            TimeStatus::Regressed,
            "0.3 -> 0.45 ms at the minimum: +50 %"
        );
    }

    #[test]
    fn regressions_and_improvements_are_symmetric() {
        let tolerance = Tolerance::default();
        for (before, now) in [(0.4, 0.6), (1.0, 1.3), (0.01, 0.2), (5.0, 5.2), (2.0, 2.0)] {
            let forward = tolerance.classify(before, now);
            let backward = tolerance.classify(now, before);
            let expected = match forward {
                TimeStatus::Regressed => TimeStatus::Improved,
                TimeStatus::Improved => TimeStatus::Regressed,
                other => other,
            };
            assert_eq!(backward, expected, "{before} -> {now}");
        }
        assert_eq!(
            tolerance.classify(0.0, 0.051),
            TimeStatus::Regressed,
            "from zero"
        );
        assert_eq!(
            tolerance.classify(0.0, 0.05),
            TimeStatus::Same,
            "the floor itself"
        );
    }

    #[test]
    fn new_and_missing_series_and_counters_are_reported_but_never_fail() {
        // A baseline saved before the renderer counted the live particles (the effects of M8).
        let mut baseline = report();
        baseline.counters.remove("live_particles");
        let mut current = baseline.clone();
        let mut system = current.cpu.systems[0].clone();
        system.name = "bot_peek".to_owned();
        current.cpu.systems.push(system);
        current.gpu.passes.remove(1);
        current.counters.insert(
            "live_particles".to_owned(),
            CounterRange::of(&[12]).expect("one"),
        );
        current.counters.remove("visible_lights");
        if let Some(draws) = current.counters.get_mut("draw_calls") {
            draws.median += 4;
        }
        let comparison = compare(&baseline, &current, Tolerance::default()).expect("comparable");
        assert!(comparison.passed());
        assert_eq!(status(&comparison, "cpu.system.bot_peek"), TimeStatus::New);
        assert_eq!(status(&comparison, "gpu.pass.tonemap"), TimeStatus::Missing);
        assert_eq!(
            comparison.times.last().map(|change| change.series.as_str()),
            Some("gpu.pass.tonemap"),
            "series only in the baseline come last"
        );
        let counters: Vec<(&str, CounterStatus)> = comparison
            .counters
            .iter()
            .filter(|change| change.status != CounterStatus::Same)
            .map(|change| (change.counter.as_str(), change.status))
            .collect();
        assert_eq!(
            counters,
            [
                ("draw_calls", CounterStatus::Changed),
                ("live_particles", CounterStatus::New),
                ("visible_lights", CounterStatus::Missing)
            ]
        );
        // Without timestamps the GPU series are missing, with a warning.
        let mut untimed = baseline.clone();
        untimed.adapter.timestamp_queries = false;
        untimed.gpu.frame_ms = None;
        untimed
            .gpu
            .passes
            .iter_mut()
            .for_each(|pass| pass.ms = None);
        let comparison = compare(&baseline, &untimed, Tolerance::default()).expect("comparable");
        assert_eq!(status(&comparison, "gpu.frame"), TimeStatus::Missing);
        assert_eq!(
            comparison.warnings,
            ["timestamp queries: true in the baseline, false now"]
        );
    }

    #[test]
    fn reports_of_other_setups_cannot_be_compared() {
        let mut baseline = report();
        baseline.build.profile = "release".to_owned();
        let mut current = baseline.clone();
        current.setup.width = 960;
        current.setup.height = 540;
        current.setup.set = vec!["bot_1:Health.max=200".to_owned()];
        current.adapter.key = "llvmpipe-vulkan".to_owned();
        current.build.profile = "debug".to_owned();
        let error = compare(&baseline, &current, Tolerance::default()).expect_err("different");
        assert_eq!(
            error.differences,
            [
                "size: 2560x1440 in the baseline, 960x540 now",
                "--set: none in the baseline, `bot_1:Health.max=200` now",
                "adapter: `amd-radeon-rx-9070-xt-vulkan` in the baseline, `llvmpipe-vulkan` now",
                "build profile: release in the baseline, debug now"
            ]
        );
        assert!(
            error
                .to_string()
                .starts_with("the baseline was measured differently: size: ")
        );
    }

    #[test]
    fn a_baseline_is_checked_before_measuring_without_the_default_camera() {
        let baseline = report();
        let mut planned = baseline.setup.clone();
        planned.camera = String::new();
        let (key, profile) = (baseline.adapter.key.clone(), baseline.build.profile.clone());
        assert_eq!(
            check_before(&baseline, &planned, &key, &profile, false),
            Ok(())
        );
        let camera = check_before(&baseline, &planned, &key, &profile, true).expect_err("named");
        assert_eq!(
            camera.differences,
            ["camera: `player/eye` in the baseline, `` now"]
        );
        planned.width = 960;
        let error =
            check_before(&baseline, &planned, "llvmpipe-vulkan", &profile, false).expect_err("no");
        assert_eq!(
            error.differences,
            [
                "size: 2560x1440 in the baseline, 960x1440 now",
                "adapter: `amd-radeon-rx-9070-xt-vulkan` in the baseline, `llvmpipe-vulkan` now"
            ]
        );
    }

    #[test]
    fn other_drivers_frames_and_versions_are_warnings() {
        let baseline = report();
        let mut current = baseline.clone();
        current.adapter.driver_info = "26.1.1".to_owned();
        current.setup.frames = 100;
        current.build.version = "0.2.0".to_owned();
        let comparison = compare(&baseline, &current, Tolerance::default()).expect("comparable");
        assert_eq!(
            comparison.warnings,
            [
                format!(
                    "version: {} in the baseline, 0.2.0 now",
                    baseline.build.version
                ),
                "driver: `AMD proprietary driver 25.10.1` in the baseline, `AMD proprietary \
                 driver 26.1.1` now"
                    .to_owned(),
                "frames: 4 in the baseline, 100 now".to_owned()
            ]
        );
    }

    #[test]
    fn tolerances_are_checked() {
        assert_eq!(Tolerance::default().validate(), Ok(()));
        for (relative, noise_floor_ms) in [(-0.1, 0.0), (f64::NAN, 0.0), (101.0, 0.0), (0.1, -1.0)]
        {
            let tolerance = Tolerance {
                relative,
                noise_floor_ms,
            };
            assert!(tolerance.validate().is_err(), "{tolerance:?}");
        }
    }
}
