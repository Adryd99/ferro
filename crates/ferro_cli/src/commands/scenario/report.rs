//! What `ferro scenario` reports (ADR-0160): one entry per scenario, the summary, and the
//! failure that decides the exit code (ADR-0072: 1 for a mistake in a scenario, 2 for a failed
//! expectation or a stopped run, 3 for a problem of the runner).

use ferro_core::Diagnostic;
use ferro_testkit::ScenarioResult;
use ferro_testkit::golden::{GoldenStatus, GoldenSummary};
use ferro_testkit::scenario::{
    ErrorSource, Expectation, Outcome, OutcomeCounts, ScenarioOutcome, ShotStatus,
};
use serde::Serialize;

use super::select::Selected;
use crate::commands::validate::scenario::at_field;
use crate::output::{self, Failure};

/// One scenario in the output: what its run produced, or why it did not run.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Entry {
    /// The scenario ran.
    Ran(Box<Ran>),
    /// The runner could not run it.
    NotRun(NotRun),
}

/// A scenario that ran: its folder, the files written there and the fields of its
/// `report.json` (file, scene, seed, ticks, final hash, outcome, report).
#[derive(Debug, Clone, Serialize)]
pub struct Ran {
    /// The folder of its output under `<out>/scenarios/`.
    pub name: String,
    /// Its output folder.
    pub out_dir: String,
    /// Files written there, sorted.
    pub files: Vec<String>,
    /// The result of the run, as in `report.json`.
    #[serde(flatten)]
    pub result: ScenarioResult,
    /// The text of the file, for the positions of the diagnostics.
    #[serde(skip)]
    pub text: String,
}

/// A scenario the runner refused or could not finish: an error of the runner (exit code 3).
#[derive(Debug, Clone, Serialize)]
pub struct NotRun {
    /// The folder its output would have had under `<out>/scenarios/`.
    pub name: String,
    /// The scenario file.
    pub file: String,
    /// Always `error`.
    pub outcome: ScenarioOutcome,
    /// Always `runner`: the runner has to change, not the scenario.
    pub error_source: ErrorSource,
    /// What went wrong.
    pub message: String,
}

impl Entry {
    /// The entry of a scenario that ran.
    pub fn ran(
        selected: &Selected,
        out_dir: String,
        files: Vec<String>,
        result: ScenarioResult,
    ) -> Self {
        Self::Ran(Box::new(Ran {
            name: selected.name.clone(),
            out_dir,
            files,
            result,
            text: selected.text.clone(),
        }))
    }

    /// The entry of a scenario the runner could not run.
    pub fn not_run(selected: &Selected, message: String) -> Self {
        Self::NotRun(NotRun {
            name: selected.name.clone(),
            file: selected.file.clone(),
            outcome: ScenarioOutcome::Error,
            error_source: ErrorSource::Runner,
            message,
        })
    }

    /// The scenario file.
    pub fn file(&self) -> &str {
        match self {
            Self::Ran(ran) => &ran.result.file,
            Self::NotRun(not_run) => &not_run.file,
        }
    }

    /// Passed, failed or error.
    pub fn outcome(&self) -> ScenarioOutcome {
        match self {
            Self::Ran(ran) => ran.result.outcome,
            Self::NotRun(not_run) => not_run.outcome,
        }
    }

    /// Whether the runner left something it could not do: the scenario did not run, or an
    /// expectation could not be checked by its fault.
    fn has_runner_error(&self) -> bool {
        match self {
            Self::Ran(ran) => ran.result.report.has_error_from(ErrorSource::Runner),
            Self::NotRun(_) => true,
        }
    }
}

/// Totals over every scenario.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Scenarios selected.
    pub scenarios: usize,
    /// Scenarios that passed.
    pub passed: usize,
    /// Scenarios that failed (an expectation failed or the run stopped).
    pub failed: usize,
    /// Scenarios with errors only, or that did not run.
    pub errors: usize,
    /// Outcomes of every expectation of the scenarios that ran.
    pub expectations: OutcomeCounts,
    /// Screenshots that were taken (ADR-0200).
    pub shots_taken: usize,
    /// Screenshots that were skipped.
    pub shots_skipped: usize,
    /// Screenshots whose capture failed.
    pub shots_failed: usize,
    /// The golden comparisons of the screenshots, by status.
    pub goldens: GoldenSummary,
}

impl Summary {
    /// The totals of `entries`.
    pub fn of(entries: &[Entry]) -> Self {
        let mut summary = Self {
            scenarios: entries.len(),
            ..Self::default()
        };
        for entry in entries {
            match entry.outcome() {
                ScenarioOutcome::Passed => summary.passed += 1,
                ScenarioOutcome::Failed => summary.failed += 1,
                ScenarioOutcome::Error => summary.errors += 1,
            }
            if let Entry::Ran(ran) = entry {
                let report = &ran.result.report;
                summary.expectations.passed += report.counts.passed;
                summary.expectations.failed += report.counts.failed;
                summary.expectations.errors += report.counts.errors;
                summary.shots_taken += report.count_shots(ShotStatus::Taken);
                summary.shots_skipped += report.skipped_shots();
                summary.shots_failed += report.count_shots(ShotStatus::Failed);
                for golden in report.shots.iter().filter_map(|shot| shot.golden.as_ref()) {
                    let goldens = &mut summary.goldens;
                    *match golden.status {
                        GoldenStatus::Passed => &mut goldens.passed,
                        GoldenStatus::Failed => &mut goldens.failed,
                        GoldenStatus::Missing => &mut goldens.missing,
                        GoldenStatus::Blessed => &mut goldens.blessed,
                        GoldenStatus::Skipped => &mut goldens.skipped,
                    } += 1;
                }
            }
        }
        summary
    }

    /// `2 scenarios: 1 passed, 1 failed, 0 errors; 5 expectations: 4 passed, 1 failed, 0
    /// errors; 1 screenshot taken; 1 screenshot skipped`, then the failed screenshots and the
    /// goldens when there are any.
    pub fn line(&self) -> String {
        let e = &self.expectations;
        let mut line = format!(
            "{}: {} passed, {} failed, {}; {}: {} passed, {} failed, {}",
            count(self.scenarios, "scenario"),
            self.passed,
            self.failed,
            count(self.errors, "error"),
            count(e.passed + e.failed + e.errors, "expectation"),
            e.passed,
            e.failed,
            count(e.errors, "error")
        );
        for (shots, status) in [
            (self.shots_taken, "taken"),
            (self.shots_skipped, "skipped"),
            (self.shots_failed, "failed"),
        ] {
            if shots > 0 {
                line.push_str(&format!("; {} {status}", count(shots, "screenshot")));
            }
        }
        let g = &self.goldens;
        if g.passed + g.failed + g.missing + g.blessed + g.skipped > 0 {
            line.push_str(&format!("; goldens: {g}"));
        }
        line
    }
}

/// `1 scenario`, `2 scenarios`.
pub fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// The failure for the outcomes of `entries` in the order of ADR-0072, with `data` (the
/// whole output) attached; `None` when every scenario passed.
pub fn verdict<T: Serialize>(entries: &[Entry], data: &T) -> Result<Option<Failure>, Failure> {
    let mistakes = scenario_mistakes(entries);
    let failed: Vec<&Entry> = entries
        .iter()
        .filter(|entry| entry.outcome() == ScenarioOutcome::Failed)
        .collect();
    let runner: Vec<&Entry> = entries.iter().filter(|e| e.has_runner_error()).collect();
    let mut failure = if let Some(first) = mistakes.first() {
        Failure::validation(
            format!(
                "{} cannot be checked because the scenario is wrong; the first: {}",
                count(mistakes.len(), "expectation"),
                first.message
            ),
            mistakes,
        )
    } else if let Some(first) = failed.first() {
        Failure::test_failed(
            format!(
                "{} of {} failed; the first: {}: {}",
                count(failed.len(), "scenario"),
                entries.len(),
                first.file(),
                first_problem(first)
            ),
            None,
        )
    } else if let Some(first) = runner.first() {
        Failure::internal(format!(
            "the scenario runner could not do its part in {}; the first: {}: {}",
            count(runner.len(), "scenario"),
            first.file(),
            first_problem(first)
        ))
    } else {
        return Ok(None);
    };
    failure.data = Some(output::to_value(data)?);
    Ok(Some(failure))
}

/// A diagnostic for every expectation that could not be checked because the scenario is
/// wrong (`error_source: scenario`), at its field in the file.
fn scenario_mistakes(entries: &[Entry]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for entry in entries {
        let Entry::Ran(ran) = entry else {
            continue;
        };
        for expectation in &ran.result.report.expectations {
            if expectation.error_source != Some(ErrorSource::Scenario) {
                continue;
            }
            let field = match expectation.expectation {
                Expectation::At { .. } => format!("expect[{}].check", expectation.index),
                Expectation::Event { .. } => {
                    format!("expect[{}].within_ticks", expectation.index)
                }
                Expectation::NoErrors => format!("expect[{}]", expectation.index),
            };
            let diagnostic = Diagnostic::error(expectation.message.clone())
                .expected("an expectation that can be checked")
                .found(expectation.expectation.to_string());
            diagnostics.push(at_field(&ran.result.file, &ran.text, diagnostic, &field));
        }
    }
    diagnostics
}

/// What went wrong first in `entry`: the first failed expectation, the stop, the first
/// expectation that could not be checked, or why it did not run.
fn first_problem(entry: &Entry) -> String {
    let ran = match entry {
        Entry::Ran(ran) => ran,
        Entry::NotRun(not_run) => return not_run.message.clone(),
    };
    let report = &ran.result.report;
    let failed = report
        .expectations
        .iter()
        .find(|e| e.outcome == Outcome::Failed);
    match (failed, &report.stopped, report.failures().next()) {
        (Some(e), _, _) => format!("[{}] {}", e.index, e.message),
        (None, Some(stop), _) => match stop.tick {
            Some(tick) => format!("the run stopped at tick {tick}: {}", stop.message),
            None => format!("the run stopped: {}", stop.message),
        },
        (None, None, failure) => match report.shots.iter().find(|shot| shot.is_failure()) {
            Some(shot) => match (&shot.reason, &shot.golden) {
                (Some(reason), _) => format!("screenshot at tick {}: {reason}", shot.tick),
                (None, Some(golden)) => format!(
                    "screenshot at tick {}: golden {}: {}",
                    shot.tick, golden.status, golden.message
                ),
                (None, None) => format!("screenshot at tick {} failed", shot.tick),
            },
            None => match failure {
                Some(e) => format!("[{}] {}", e.index, e.message),
                None => "no problem found".to_owned(),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::golden::GoldenSummary;
    use ferro_testkit::scenario::OutcomeCounts;

    use super::{Summary, count};

    #[test]
    fn the_summary_line_counts_scenarios_expectations_and_screenshots() {
        let summary = Summary {
            scenarios: 2,
            passed: 1,
            failed: 1,
            errors: 0,
            expectations: OutcomeCounts {
                passed: 4,
                failed: 1,
                errors: 0,
            },
            shots_skipped: 1,
            ..Summary::default()
        };
        assert_eq!(
            summary.line(),
            "2 scenarios: 1 passed, 1 failed, 0 errors; 5 expectations: 4 passed, 1 failed, \
             0 errors; 1 screenshot skipped"
        );
        assert_eq!(count(1, "error"), "1 error");
        let none = Summary::default();
        assert_eq!(
            none.line(),
            "0 scenarios: 0 passed, 0 failed, 0 errors; 0 expectations: 0 passed, 0 failed, \
             0 errors"
        );
        let shots = Summary {
            scenarios: 1,
            passed: 1,
            shots_taken: 3,
            shots_failed: 1,
            goldens: GoldenSummary {
                passed: 2,
                skipped: 1,
                ..GoldenSummary::default()
            },
            ..Summary::default()
        };
        assert_eq!(
            shots.line(),
            "1 scenario: 1 passed, 0 failed, 0 errors; 0 expectations: 0 passed, 0 failed, 0 \
             errors; 3 screenshots taken; 1 screenshot failed; goldens: 2 passed, 0 failed, 0 \
             missing, 0 blessed, 1 skipped"
        );
    }
}
