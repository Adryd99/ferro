//! Checking a scenario's expectations against what a run produced (ADR-0072).

use std::fmt;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::format::{Expectation, Scenario};
use super::record::{EventRecord, RunRecord};
use crate::expr::{Expr, Names};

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
    /// It could not be checked: a problem of the scenario or of the runner.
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

/// The result of one expectation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExpectationReport {
    /// Position in `expect`.
    pub index: usize,
    /// The expectation itself.
    pub expectation: Expectation,
    /// Outcome.
    pub outcome: Outcome,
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
            write!(
                f,
                "\n[{}] {} {}: {}",
                e.index,
                e.outcome.label(),
                e.expectation,
                e.message
            )?;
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
                outcome: result.outcome,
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

/// The parts of an [`ExpectationReport`] computed per kind.
struct Checked {
    outcome: Outcome,
    tick: Option<u64>,
    message: String,
    actual: Option<Value>,
    screenshot: Option<PathBuf>,
}

fn at(tick: u64, entity: &str, check: &Expr, record: &RunRecord) -> Checked {
    let screenshot = record.shots.get(&tick).cloned();
    let checked = |outcome, message, actual| Checked {
        outcome,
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
        return checked(Outcome::Error, message, None);
    };
    let Some(components) = snapshot.entities.get(entity) else {
        let names = Names(snapshot.entities.keys().cloned().collect());
        let message =
            format!("entity `{entity}` does not exist at tick {tick} (entities: {names})");
        return checked(Outcome::Failed, message, None);
    };
    let values = check.path_values(components);
    let actual = (!values.is_empty()).then(|| json!(values));
    match check.check(components) {
        Ok(true) => checked(
            Outcome::Passed,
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
            checked(Outcome::Failed, message, actual)
        }
        Err(err) => {
            // Missing data is a gameplay outcome; a type error is a mistake in the check.
            let outcome = if err.is_missing() {
                Outcome::Failed
            } else {
                Outcome::Error
            };
            let message = format!("cannot evaluate `{check}` for `{entity}` at tick {tick}: {err}");
            checked(outcome, message, actual)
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
            outcome: Outcome::Passed,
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
        outcome: Outcome::Failed,
        tick: window.map(|(first, _)| first),
        message,
        actual,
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
            outcome: Outcome::Passed,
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
        outcome: Outcome::Failed,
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
