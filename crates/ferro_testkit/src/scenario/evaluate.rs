//! Checking a scenario's expectations against what a run produced (ADR-0072).

use std::fmt;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::format::{Expectation, Scenario};
use super::record::{EventRecord, RunError, RunRecord, ShotGolden};
use crate::expr::{EvalErrorKind, Expr, Names};

/// How many related events or errors a failure lists.
const MAX_LISTED: usize = 10;

/// Outcome of one expectation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It holds.
    Passed,
    /// The game did not do what was expected.
    Failed,
    /// It could not be checked: a problem of the scenario or of the runner (see
    /// [`ErrorSource`]).
    Error,
}

impl Outcome {
    /// Uppercase label for text reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "PASSED",
            Self::Failed => "FAILED",
            Self::Error => "ERROR",
        }
    }
}

/// Who has to fix an expectation that could not be checked (ADR-0072 maps it to the exit
/// code of `ferro scenario`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorSource {
    /// The scenario: a check of the wrong type, an empty tick window (exit code 1).
    Scenario,
    /// The runner: a snapshot it did not take, entity data that is not an object (exit
    /// code 3).
    Runner,
}

impl ErrorSource {
    /// Lowercase name, as serialized.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scenario => "scenario",
            Self::Runner => "runner",
        }
    }
}

/// The result of one expectation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExpectationReport {
    /// Position in `expect`.
    pub index: usize,
    /// The expectation itself.
    pub expectation: Expectation,
    /// Outcome.
    pub outcome: Outcome,
    /// Who must fix an `error` outcome (absent for the other outcomes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_source: Option<ErrorSource>,
    /// Tick the outcome refers to (the checked state, the event, the first error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<u64>,
    /// What happened, in words.
    pub message: String,
    /// What was actually there: path values, related events or errors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<Value>,
    /// Screenshot of the tick (or of the event window), when the scenario took one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<PathBuf>,
}

/// Counts of outcomes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OutcomeCounts {
    /// Expectations that hold.
    pub passed: usize,
    /// Expectations that do not hold.
    pub failed: usize,
    /// Expectations that could not be checked.
    pub errors: usize,
}

/// Whether a screenshot of `shots` exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShotStatus {
    /// The runner took it.
    Taken,
    /// The runner could not take it here: no capture, no adapter, no output folder, a run that
    /// stopped before (never counted as taken, ADR-0070).
    Skipped,
    /// The capture was attempted and failed (a camera that is gone, a content problem, a GPU
    /// error): the scenario fails (ADR-0200).
    Failed,
}

impl ShotStatus {
    /// Lowercase name, as serialized.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Taken => "taken",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }
}

/// One screenshot of `shots`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ShotReport {
    /// Tick at the end of which it is taken.
    pub tick: u64,
    /// Taken, skipped or failed.
    pub status: ShotStatus,
    /// The image, when taken (relative to the scenario's output folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Why it was skipped or failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The comparison with its golden reference, when one was made (ADR-0200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub golden: Option<ShotGolden>,
}

impl ShotReport {
    /// Whether this screenshot fails the scenario: its capture failed, or its golden failed or
    /// is missing.
    pub fn is_failure(&self) -> bool {
        self.status == ShotStatus::Failed
            || self
                .golden
                .as_ref()
                .is_some_and(|golden| golden.status.is_failure())
    }
}

/// Outcome of a whole scenario (ADR-0160).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioOutcome {
    /// Every expectation passed and the run did not stop early.
    Passed,
    /// An expectation failed, or the run stopped early.
    Failed,
    /// No failure, but an expectation could not be checked.
    Error,
}

impl ScenarioOutcome {
    /// Uppercase label for text reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "PASSED",
            Self::Failed => "FAILED",
            Self::Error => "ERROR",
        }
    }
}

/// The result of a whole scenario.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioReport {
    /// True when every expectation passed, the run did not stop early and no screenshot failed
    /// (its capture or its golden, ADR-0200).
    pub passed: bool,
    /// Outcome counts.
    pub counts: OutcomeCounts,
    /// One entry per expectation, in order.
    pub expectations: Vec<ExpectationReport>,
    /// Why the run stopped before its last tick, if it did: the scenario then fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<RunError>,
    /// The screenshots of `shots`, in tick order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shots: Vec<ShotReport>,
}

impl ScenarioReport {
    /// The reports that did not pass.
    pub fn failures(&self) -> impl Iterator<Item = &ExpectationReport> {
        self.expectations
            .iter()
            .filter(|e| e.outcome != Outcome::Passed)
    }

    /// `passed`, `failed` (an expectation failed, the run stopped or a screenshot failed) or
    /// `error`.
    pub fn outcome(&self) -> ScenarioOutcome {
        if self.passed {
            ScenarioOutcome::Passed
        } else if self.counts.failed > 0 || self.stopped.is_some() || self.has_shot_failures() {
            ScenarioOutcome::Failed
        } else {
            ScenarioOutcome::Error
        }
    }

    /// Whether a screenshot failed: its capture, or its golden (`failed` or `missing`).
    pub fn has_shot_failures(&self) -> bool {
        self.shots.iter().any(ShotReport::is_failure)
    }

    /// Screenshots with `status`.
    pub fn count_shots(&self, status: ShotStatus) -> usize {
        self.shots
            .iter()
            .filter(|shot| shot.status == status)
            .count()
    }

    /// Whether an expectation could not be checked because of `source`.
    pub fn has_error_from(&self, source: ErrorSource) -> bool {
        self.expectations
            .iter()
            .any(|e| e.error_source == Some(source))
    }

    /// Screenshots that were skipped.
    pub fn skipped_shots(&self) -> usize {
        self.count_shots(ShotStatus::Skipped)
    }

    /// Asserts inside a `#[test]` that every expectation passed.
    ///
    /// # Panics
    ///
    /// When an expectation failed or could not be checked; the message is the text report.
    pub fn assert_passed(&self) {
        assert!(self.passed, "scenario failed:\n{self}");
    }
}

impl fmt::Display for ScenarioReport {
    /// A summary line, then one line per expectation, the early stop and the skipped
    /// screenshots.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = &self.counts;
        write!(
            f,
            "{} passed, {} failed, {} errors",
            c.passed, c.failed, c.errors
        )?;
        for status in [ShotStatus::Skipped, ShotStatus::Failed] {
            let count = self.count_shots(status);
            if count > 0 {
                write!(
                    f,
                    "; {count} screenshot{} {}",
                    if count == 1 { "" } else { "s" },
                    status.as_str()
                )?;
            }
        }
        for e in &self.expectations {
            write!(f, "\n[{}] {}", e.index, e.outcome.label())?;
            if let Some(source) = e.error_source {
                write!(f, " ({})", source.as_str())?;
            }
            write!(f, " {}: {}", e.expectation, e.message)?;
            if e.outcome != Outcome::Passed {
                if let Some(actual) = &e.actual {
                    write!(f, "\n    actual: {actual}")?;
                }
                if let Some(shot) = &e.screenshot {
                    write!(f, "\n    screenshot: {}", shot.display())?;
                }
            }
        }
        if let Some(stop) = &self.stopped {
            write!(f, "\n{}", describe_stop(stop))?;
        }
        for shot in &self.shots {
            if let Some(reason) = &shot.reason {
                write!(
                    f,
                    "\nscreenshot at tick {} {}: {reason}",
                    shot.tick,
                    shot.status.as_str()
                )?;
            }
            if let Some(golden) = &shot.golden {
                write!(
                    f,
                    "\nscreenshot at tick {}: golden {}: {}",
                    shot.tick, golden.status, golden.message
                )?;
            }
        }
        Ok(())
    }
}

/// `the run stopped at tick 5: system `fire` panicked: boom`.
pub(crate) fn describe_stop(stop: &RunError) -> String {
    match stop.tick {
        Some(tick) => format!("the run stopped at tick {tick}: {}", stop.message),
        None => format!("the run stopped: {}", stop.message),
    }
}

/// Checks every expectation of `scenario` against `record`.
///
/// Never panics: an empty tick window (which `Scenario::validate` rejects) or a check of the
/// wrong type becomes an `error` outcome with [`ErrorSource::Scenario`].
pub fn evaluate(scenario: &Scenario, record: &RunRecord) -> ScenarioReport {
    let expectations: Vec<ExpectationReport> = scenario
        .expect
        .iter()
        .enumerate()
        .map(|(index, expectation)| {
            let result = match expectation {
                Expectation::At {
                    tick,
                    entity,
                    check,
                } => at(*tick, entity, check, record),
                Expectation::Event {
                    kind,
                    by,
                    entity,
                    within_ticks,
                } => event(
                    kind,
                    by.as_deref(),
                    entity.as_deref(),
                    *within_ticks,
                    record,
                ),
                Expectation::NoErrors => no_errors(record),
            };
            ExpectationReport {
                index,
                expectation: expectation.clone(),
                outcome: result.verdict.outcome(),
                error_source: result.verdict.error_source(),
                tick: result.tick,
                message: result.message,
                actual: result.actual,
                screenshot: result.screenshot,
            }
        })
        .collect();
    let mut counts = OutcomeCounts::default();
    for e in &expectations {
        match e.outcome {
            Outcome::Passed => counts.passed += 1,
            Outcome::Failed => counts.failed += 1,
            Outcome::Error => counts.errors += 1,
        }
    }
    let stopped = record.stop();
    let shots = shots(scenario, record);
    let shot_failure = shots.iter().any(ShotReport::is_failure);
    ScenarioReport {
        passed: counts.failed == 0 && counts.errors == 0 && stopped.is_none() && !shot_failure,
        counts,
        expectations,
        stopped,
        shots,
    }
}

/// A report for every tick of `scenario.shots`: taken when the record has its image (with its
/// golden comparison, if one was made), failed when the runner tried and failed, skipped
/// otherwise (with the runner's reason).
fn shots(scenario: &Scenario, record: &RunRecord) -> Vec<ShotReport> {
    scenario
        .shot_ticks()
        .into_iter()
        .map(|tick| {
            let (status, path, reason) = match record.shots.get(&tick) {
                Some(path) => (ShotStatus::Taken, Some(path.clone()), None),
                None => match record.failed_shots.get(&tick) {
                    Some(reason) => (ShotStatus::Failed, None, Some(reason.clone())),
                    None => (
                        ShotStatus::Skipped,
                        None,
                        Some(record.skipped_shots.get(&tick).cloned().unwrap_or_else(|| {
                            "the runner did not take this screenshot".to_owned()
                        })),
                    ),
                },
            };
            ShotReport {
                tick,
                status,
                path,
                reason,
                golden: record.shot_goldens.get(&tick).cloned(),
            }
        })
        .collect()
}

/// An outcome together with the source of an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Passed,
    Failed,
    Error(ErrorSource),
}

impl Verdict {
    fn outcome(self) -> Outcome {
        match self {
            Self::Passed => Outcome::Passed,
            Self::Failed => Outcome::Failed,
            Self::Error(_) => Outcome::Error,
        }
    }

    fn error_source(self) -> Option<ErrorSource> {
        match self {
            Self::Error(source) => Some(source),
            Self::Passed | Self::Failed => None,
        }
    }
}

/// The parts of an [`ExpectationReport`] computed per kind.
struct Checked {
    verdict: Verdict,
    tick: Option<u64>,
    message: String,
    actual: Option<Value>,
    screenshot: Option<PathBuf>,
}

fn at(tick: u64, entity: &str, check: &Expr, record: &RunRecord) -> Checked {
    let screenshot = record.shots.get(&tick).cloned();
    let checked = |verdict, message, actual| Checked {
        verdict,
        tick: Some(tick),
        message,
        actual,
        screenshot: screenshot.clone(),
    };
    let Some(snapshot) = record.snapshot(tick) else {
        // A run that stopped has no state from its stop on: the game failed, not the runner.
        if record
            .stopped_at
            .is_some_and(|stopped_at| tick >= stopped_at)
            && let Some(stop) = record.stop()
        {
            let message = format!("no state at tick {tick}: {}", describe_stop(&stop));
            return checked(Verdict::Failed, message, None);
        }
        let taken = Names(
            record
                .snapshots
                .iter()
                .map(|s| s.tick.to_string())
                .collect(),
        );
        let message = format!(
            "no snapshot of tick {tick}: the runner must capture every tick of \
             `Scenario::snapshot_ticks` (captured: {taken})"
        );
        return checked(Verdict::Error(ErrorSource::Runner), message, None);
    };
    let Some(components) = snapshot.entities.get(entity) else {
        let names = Names(snapshot.entities.keys().cloned().collect());
        let message =
            format!("entity `{entity}` does not exist at tick {tick} (entities: {names})");
        return checked(Verdict::Failed, message, None);
    };
    let values = check.path_values(components);
    let actual = (!values.is_empty()).then(|| json!(values));
    // `(Health.current = 0, Health.max = 150)`: the values found, for every outcome.
    let shown = if values.is_empty() {
        String::new()
    } else {
        let shown: Vec<String> = values
            .iter()
            .map(|(path, value)| format!("{path} = {value}"))
            .collect();
        format!(" ({})", shown.join(", "))
    };
    match check.check(components) {
        Ok(true) => checked(
            Verdict::Passed,
            format!("`{check}` holds for `{entity}` at tick {tick}{shown}"),
            actual,
        ),
        Ok(false) => checked(
            Verdict::Failed,
            format!("`{check}` is false for `{entity}` at tick {tick}{shown}"),
            actual,
        ),
        Err(err) => {
            // Missing data is a gameplay outcome; entity data that is not an object of
            // components is the runner's fault; anything else is a mistake in the check.
            let verdict = if err.is_missing() {
                Verdict::Failed
            } else if matches!(err.kind, EvalErrorKind::NotAnObject { .. }) {
                Verdict::Error(ErrorSource::Runner)
            } else {
                Verdict::Error(ErrorSource::Scenario)
            };
            let message = format!("cannot evaluate `{check}` for `{entity}` at tick {tick}: {err}");
            checked(verdict, message, actual)
        }
    }
}

fn event(
    kind: &str,
    by: Option<&str>,
    entity: Option<&str>,
    window: Option<(u64, u64)>,
    record: &RunRecord,
) -> Checked {
    if let Some((first, last)) = window
        && first > last
    {
        return Checked {
            verdict: Verdict::Error(ErrorSource::Scenario),
            tick: None,
            message: format!(
                "empty tick window ({first}, {last}): `within_ticks` needs (first, last) with \
                 first <= last"
            ),
            actual: None,
            screenshot: None,
        };
    }
    let (first, last) = window.unwrap_or((0, u64::MAX));
    let wanted = describe_wanted(kind, by, entity, window);
    let matches = |e: &&EventRecord| {
        e.kind == kind
            && by.is_none_or(|by| e.by.as_deref() == Some(by))
            && entity.is_none_or(|entity| e.entity.as_deref() == Some(entity))
            && (first..=last).contains(&e.tick)
    };
    if let Some(found) = record.events.iter().find(matches) {
        return Checked {
            verdict: Verdict::Passed,
            tick: Some(found.tick),
            message: format!("{wanted} happened at tick {}", found.tick),
            actual: serde_json::to_value(found).ok(),
            screenshot: record.shots.get(&found.tick).cloned(),
        };
    }
    let same_kind: Vec<&EventRecord> = record.events.iter().filter(|e| e.kind == kind).collect();
    let mut message = if same_kind.is_empty() {
        format!("no {wanted}: no `{kind}` event at all")
    } else {
        let listed: Vec<String> = same_kind
            .iter()
            .take(MAX_LISTED)
            .map(|e| describe_event(e))
            .collect();
        format!(
            "no {wanted}; `{kind}` events: {}{}",
            listed.join(", "),
            if same_kind.len() > MAX_LISTED {
                ", ..."
            } else {
                ""
            }
        )
    };
    // The window may reach ticks that never ran.
    if let Some(stopped_at) = record.stopped_at.filter(|&stopped_at| stopped_at <= last) {
        message.push_str(&format!(" (the run stopped at tick {stopped_at})"));
    }
    let actual = (!same_kind.is_empty())
        .then(|| serde_json::to_value(&same_kind[..same_kind.len().min(MAX_LISTED)]).ok())
        .flatten();
    Checked {
        verdict: Verdict::Failed,
        tick: window.map(|(first, _)| first),
        message,
        actual,
        // `first <= last` was checked above, so the range is valid.
        screenshot: record
            .shots
            .range(first..=last)
            .next()
            .map(|(_, path)| path.clone()),
    }
}

fn no_errors(record: &RunRecord) -> Checked {
    let Some(first) = record.errors.first() else {
        return Checked {
            verdict: Verdict::Passed,
            tick: None,
            message: "no errors".to_owned(),
            actual: None,
            screenshot: None,
        };
    };
    let at = first
        .tick
        .map_or_else(String::new, |tick| format!(" at tick {tick}"));
    let listed = &record.errors[..record.errors.len().min(MAX_LISTED)];
    Checked {
        verdict: Verdict::Failed,
        tick: first.tick,
        message: format!(
            "{} error(s), the first{at}: {}",
            record.errors.len(),
            first.message
        ),
        actual: serde_json::to_value(listed).ok(),
        screenshot: first.tick.and_then(|tick| record.shots.get(&tick).cloned()),
    }
}

/// `` `Kill` event by `player` on `bot_1` within ticks 10..=14 ``.
fn describe_wanted(
    kind: &str,
    by: Option<&str>,
    entity: Option<&str>,
    window: Option<(u64, u64)>,
) -> String {
    let mut text = format!("`{kind}` event");
    if let Some(by) = by {
        text.push_str(&format!(" by `{by}`"));
    }
    if let Some(entity) = entity {
        text.push_str(&format!(" on `{entity}`"));
    }
    if let Some((first, last)) = window {
        text.push_str(&format!(" within ticks {first}..={last}"));
    }
    text
}

/// `tick 22 (by `player`, on `bot_1`)`.
fn describe_event(event: &EventRecord) -> String {
    let mut parts = Vec::new();
    if let Some(by) = &event.by {
        parts.push(format!("by `{by}`"));
    }
    if let Some(entity) = &event.entity {
        parts.push(format!("on `{entity}`"));
    }
    if parts.is_empty() {
        format!("tick {}", event.tick)
    } else {
        format!("tick {} ({})", event.tick, parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use serde_json::{Value, json};

    use super::{ErrorSource, ExpectationReport, Outcome, ShotStatus, evaluate};
    use crate::golden::GoldenStatus;
    use crate::scenario::{EventRecord, RunRecord, Scenario, ShotGolden, Snapshot};

    /// A 100-tick scenario with the given expectations (RON).
    fn scenario(expect: &str) -> Scenario {
        Scenario::parse(
            &format!("(scene: \"scenes/a.ron\", seed: 1, run_ticks: 100, expect: [{expect}])"),
            "scenarios/test.ron",
        )
        .expect("valid scenario")
    }

    fn kill(tick: u64, by: &str, entity: &str) -> EventRecord {
        EventRecord {
            tick,
            kind: "Kill".to_owned(),
            entity: Some(entity.to_owned()),
            by: Some(by.to_owned()),
            fields: BTreeMap::new(),
        }
    }

    fn record(events: Vec<EventRecord>, shots: &[u64]) -> RunRecord {
        RunRecord {
            events,
            shots: shots
                .iter()
                .map(|&tick| (tick, PathBuf::from(format!("out/shots/{tick}.png"))))
                .collect(),
            ..RunRecord::default()
        }
    }

    /// The report of the only expectation.
    fn only(expect: &str, record: &RunRecord) -> ExpectationReport {
        let mut report = evaluate(&scenario(expect), record);
        assert_eq!(report.expectations.len(), 1);
        report.expectations.remove(0)
    }

    fn shot(tick: u64) -> Option<PathBuf> {
        Some(PathBuf::from(format!("out/shots/{tick}.png")))
    }

    #[test]
    fn the_entity_filter_selects_the_event() {
        let run = record(
            vec![kill(5, "player", "bot_2"), kill(8, "player", "bot_1")],
            &[8],
        );
        let found = only("Event(kind: \"Kill\", entity: \"bot_1\")", &run);
        assert_eq!(found.outcome, Outcome::Passed);
        assert_eq!(found.tick, Some(8));
        assert_eq!(found.message, "`Kill` event on `bot_1` happened at tick 8");
        assert_eq!(found.screenshot, shot(8));
        assert_eq!(
            found.actual.as_ref().map(|a| a["entity"].clone()),
            Some(json!("bot_1"))
        );

        let other = only(
            "Event(kind: \"Kill\", by: \"player\", entity: \"bot_3\")",
            &run,
        );
        assert_eq!(other.outcome, Outcome::Failed);
        assert_eq!(other.error_source, None);
        assert_eq!(
            other.message,
            "no `Kill` event by `player` on `bot_3`; `Kill` events: tick 5 (by `player`, on \
             `bot_2`), tick 8 (by `player`, on `bot_1`)"
        );
        assert_eq!(
            other
                .actual
                .as_ref()
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(2)
        );
    }

    #[test]
    fn without_a_window_the_whole_run_counts() {
        let run = record(vec![kill(99, "player", "bot_1")], &[40, 60]);
        let found = only("Event(kind: \"Kill\")", &run);
        assert_eq!(found.outcome, Outcome::Passed);
        assert_eq!(found.tick, Some(99));
        assert_eq!(found.screenshot, None, "no screenshot at tick 99");

        let missing = only("Event(kind: \"Kill\", by: \"bot_1\")", &run);
        assert_eq!(missing.outcome, Outcome::Failed);
        assert_eq!(missing.tick, None, "no window, no tick");
        assert_eq!(missing.screenshot, shot(40), "first screenshot of the run");
    }

    #[test]
    fn no_event_of_the_kind_at_all_is_said_plainly() {
        let mut shot_at_3 = record(Vec::new(), &[3]);
        shot_at_3.events.push(EventRecord {
            kind: "Damage".to_owned(),
            ..kill(2, "player", "bot_1")
        });
        let report = only(
            "Event(kind: \"Kill\", by: \"player\", within_ticks: (1, 5))",
            &shot_at_3,
        );
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(
            report.message,
            "no `Kill` event by `player` within ticks 1..=5: no `Kill` event at all"
        );
        assert_eq!(report.actual, None);
        assert_eq!(report.tick, Some(1));
        assert_eq!(report.screenshot, shot(3));
    }

    #[test]
    fn long_lists_of_events_are_cut() {
        let events = (0..12).map(|tick| kill(tick, "bot_2", "bot_9")).collect();
        let report = only(
            "Event(kind: \"Kill\", by: \"player\")",
            &record(events, &[]),
        );
        assert_eq!(report.outcome, Outcome::Failed);
        assert!(
            report
                .message
                .ends_with("tick 9 (by `bot_2`, on `bot_9`), ..."),
            "{}",
            report.message
        );
        assert!(!report.message.contains("tick 10"), "{}", report.message);
        assert_eq!(
            report
                .actual
                .as_ref()
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(10)
        );
    }

    #[test]
    fn an_inverted_window_is_a_scenario_error_not_a_panic() {
        for shots in [&[][..], &[5][..]] {
            let run = record(vec![kill(5, "player", "bot_1")], shots);
            let report = only("Event(kind: \"Kill\", within_ticks: (9, 3))", &run);
            assert_eq!(report.outcome, Outcome::Error);
            assert_eq!(report.error_source, Some(ErrorSource::Scenario));
            assert_eq!(
                report.message,
                "empty tick window (9, 3): `within_ticks` needs (first, last) with first <= last"
            );
            assert_eq!((report.tick, report.screenshot), (None, None));
        }
    }

    #[test]
    fn errors_name_who_has_to_fix_them() {
        let mut run = RunRecord {
            snapshots: vec![Snapshot {
                tick: 4,
                entities: [
                    ("bot_1".to_owned(), json!({"Health": {"current": 0}})),
                    ("broken".to_owned(), json!([1, 2])),
                    ("target".to_owned(), json!({"Target": {"pos": null}})),
                ]
                .into_iter()
                .collect(),
            }],
            ..RunRecord::default()
        };
        run.shots.insert(4, PathBuf::from("out/shots/4.png"));
        let report = evaluate(
            &scenario(
                "At(tick: 4, entity: \"bot_1\", check: \"Health.current == 'zero'\"), \
                 At(tick: 4, entity: \"broken\", check: \"Health.current == 0\"), \
                 At(tick: 5, entity: \"bot_1\", check: \"Health.current == 0\"), \
                 At(tick: 4, entity: \"target\", check: \"Target.pos.x > 0\"), \
                 At(tick: 4, entity: \"bot_1\", check: \"Health.current == 0\")",
            ),
            &run,
        );
        let sources: Vec<(Outcome, Option<ErrorSource>)> = report
            .expectations
            .iter()
            .map(|e| (e.outcome, e.error_source))
            .collect();
        assert_eq!(
            sources,
            [
                (Outcome::Error, Some(ErrorSource::Scenario)),
                (Outcome::Error, Some(ErrorSource::Runner)),
                (Outcome::Error, Some(ErrorSource::Runner)),
                (Outcome::Failed, None),
                (Outcome::Passed, None),
            ]
        );
        assert_eq!(report.counts.errors, 3);
        assert!(
            report.expectations[3]
                .message
                .ends_with("`Target.pos` is null, so it has no field `x`"),
            "{}",
            report.expectations[3].message
        );
        let text = report.to_string();
        assert!(text.contains("\n[0] ERROR (scenario) At("), "{text}");
        assert!(text.contains("\n[2] ERROR (runner) At("), "{text}");
        assert!(text.contains("\n[4] PASSED At("), "{text}");
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["expectations"][1]["error_source"], "runner");
        assert!(json["expectations"][3].get("error_source").is_none());
    }

    #[test]
    fn a_stopped_run_fails_after_the_stop_and_the_runner_answers_before_it() {
        let run = RunRecord {
            errors: vec![crate::scenario::RunError {
                tick: Some(6),
                message: "system `fire` panicked: boom".to_owned(),
            }],
            stopped_at: Some(6),
            ..RunRecord::default()
        };
        let report = evaluate(
            &scenario(
                "At(tick: 5, entity: \"bot_1\", check: \"Health.max == 1\"), \
                 At(tick: 6, entity: \"bot_1\", check: \"Health.max == 1\")",
            ),
            &run,
        );
        let before = &report.expectations[0];
        assert_eq!(before.outcome, Outcome::Error);
        assert_eq!(before.error_source, Some(ErrorSource::Runner));
        let after = &report.expectations[1];
        assert_eq!(after.outcome, Outcome::Failed);
        assert_eq!(
            after.message,
            "no state at tick 6: the run stopped at tick 6: system `fire` panicked: boom"
        );
        assert_eq!(report.outcome(), super::ScenarioOutcome::Failed);
        assert!(report.has_error_from(ErrorSource::Runner));
        assert!(!report.has_error_from(ErrorSource::Scenario));
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["stopped"]["tick"], 6);
        assert!(json.get("shots").is_none(), "no screenshots, no field");
    }

    #[test]
    fn screenshots_are_taken_or_skipped_with_a_reason() {
        let mut run = record(Vec::new(), &[3]);
        run.skipped_shots.insert(7, "no capture".to_owned());
        let text = "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 10, shots: [7, 3, 9])";
        let report = evaluate(
            &Scenario::parse(text, "scenarios/test.ron").expect("valid"),
            &run,
        );
        let shots: Vec<(u64, ShotStatus, Option<&str>)> = report
            .shots
            .iter()
            .map(|s| (s.tick, s.status, s.reason.as_deref()))
            .collect();
        assert_eq!(
            shots,
            [
                (3, ShotStatus::Taken, None),
                (7, ShotStatus::Skipped, Some("no capture")),
                (
                    9,
                    ShotStatus::Skipped,
                    Some("the runner did not take this screenshot")
                ),
            ]
        );
        assert_eq!(report.shots[0].path, shot(3));
        assert_eq!(report.skipped_shots(), 2);
        assert!(report.passed, "screenshots are not expectations");
        assert_eq!(report.outcome(), super::ScenarioOutcome::Passed);
    }

    fn golden(status: GoldenStatus) -> ShotGolden {
        ShotGolden {
            status,
            reference: "golden/scenario-test/cam_3.png".to_owned(),
            message: format!("the golden is {status}"),
            comparison: None,
        }
    }

    #[test]
    fn a_failed_capture_or_golden_fails_the_scenario() {
        let text = "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 10, shots: [3, 5], \
                    expect: [NoErrors])";
        let scenario = Scenario::parse(text, "scenarios/test.ron").expect("valid");
        let mut run = record(Vec::new(), &[3]);
        run.shot_goldens.insert(3, golden(GoldenStatus::Skipped));
        run.skipped_shots.insert(5, "no adapter".to_owned());
        let report = evaluate(&scenario, &run);
        assert!(report.passed, "a skipped golden is not a failure");
        assert_eq!(
            report.shots[0].golden.as_ref().map(|g| g.status),
            Some(GoldenStatus::Skipped)
        );

        for failing in [GoldenStatus::Failed, GoldenStatus::Missing] {
            run.shot_goldens.insert(3, golden(failing));
            let report = evaluate(&scenario, &run);
            assert!(!report.passed, "{failing}");
            assert!(report.has_shot_failures());
            assert_eq!(report.outcome(), super::ScenarioOutcome::Failed);
            assert!(
                report
                    .to_string()
                    .contains(&format!("screenshot at tick 3: golden {failing}")),
                "{report}"
            );
        }
        run.shot_goldens.insert(3, golden(GoldenStatus::Blessed));
        assert!(evaluate(&scenario, &run).passed, "a blessed golden passes");

        run.skipped_shots.remove(&5);
        run.failed_shots
            .insert(5, "the camera `cam` is gone".to_owned());
        let report = evaluate(&scenario, &run);
        assert_eq!(report.shots[1].status, ShotStatus::Failed);
        assert_eq!(
            report.shots[1].reason.as_deref(),
            Some("the camera `cam` is gone")
        );
        assert_eq!(report.outcome(), super::ScenarioOutcome::Failed);
        assert_eq!(report.count_shots(ShotStatus::Failed), 1);
        let text = report.to_string();
        assert!(
            text.starts_with("1 passed, 0 failed, 0 errors; 1 screenshot failed"),
            "{text}"
        );
        assert!(text.contains("screenshot at tick 5 failed: the camera `cam` is gone"));
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["shots"][1]["status"], "failed");
        assert_eq!(json["shots"][0]["golden"]["status"], "blessed");
    }
}
