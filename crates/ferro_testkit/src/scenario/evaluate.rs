//! Checking a scenario's expectations against what a run produced (ADR-0072).

use std::fmt;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::format::{Expectation, Scenario};
use super::record::{EventRecord, RunRecord};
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

/// The result of a whole scenario.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioReport {
    /// True when every expectation passed.
    pub passed: bool,
    /// Outcome counts.
    pub counts: OutcomeCounts,
    /// One entry per expectation, in order.
    pub expectations: Vec<ExpectationReport>,
}

impl ScenarioReport {
    /// The reports that did not pass.
    pub fn failures(&self) -> impl Iterator<Item = &ExpectationReport> {
        self.expectations
            .iter()
            .filter(|e| e.outcome != Outcome::Passed)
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
    /// A summary line, then one line per expectation.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = &self.counts;
        write!(
            f,
            "{} passed, {} failed, {} errors",
            c.passed, c.failed, c.errors
        )?;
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
        Ok(())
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
    ScenarioReport {
        passed: counts.failed == 0 && counts.errors == 0,
        counts,
        expectations,
    }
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
    match check.check(components) {
        Ok(true) => checked(
            Verdict::Passed,
            format!("`{check}` holds for `{entity}` at tick {tick}"),
            actual,
        ),
        Ok(false) => {
            let mut message = format!("`{check}` is false for `{entity}` at tick {tick}");
            if !values.is_empty() {
                let shown: Vec<String> = values
                    .iter()
                    .map(|(path, value)| format!("{path} = {value}"))
                    .collect();
                message.push_str(&format!(" ({})", shown.join(", ")));
            }
            checked(Verdict::Failed, message, actual)
        }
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
    let message = if same_kind.is_empty() {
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

    use super::{ErrorSource, ExpectationReport, Outcome, evaluate};
    use crate::scenario::{EventRecord, RunRecord, Scenario, Snapshot};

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
}
