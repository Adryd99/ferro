//! What `ferro scenario` reports (ADR-0160): one entry per scenario, the summary, and the
//! failure that decides the exit code (ADR-0072: 1 for a mistake in a scenario, 2 for a failed
//! expectation or a stopped run, 3 for a problem of the runner).

use ferro_core::Diagnostic;
use ferro_testkit::ScenarioResult;
use ferro_testkit::scenario::{
    ErrorSource, Expectation, Outcome, OutcomeCounts, ScenarioOutcome,
};
use serde::Serialize;

use super::select::Selected;
use crate::commands::validate::scenario::at_field;
use crate::output::{self, Failure};

/// A scenario that could not run, with who has to fix it.
#[derive(Debug, Clone, Serialize)]
pub struct NotRun {
    /// `runner`: the runner cannot run it (input in this stage, a failed build).
    pub source: ErrorSource,
    /// What went wrong.
    pub message: String,
}

/// One scenario in the output.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// The folder of its output under `<out>/scenarios/`.
    pub name: String,
    /// The scenario file.
    pub file: String,
    /// Passed, failed or error.
    pub outcome: ScenarioOutcome,
    /// Its output folder, when files were written.
    pub out_dir: Option<String>,
    /// Files written there, sorted.
    pub files: Vec<String>,
    /// The result of the run (`report.json`), when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<ScenarioResult>,
    /// Why it did not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<NotRun>,
    /// The text of the file, for the positions of the diagnostics.
    #[serde(skip)]
    pub text: String,
}

impl Entry {
    /// The entry of a scenario that ran.
    pub fn ran(selected: &Selected, out_dir: String, files: Vec<String>, result: ScenarioResult) -> Self {
        Self {
            name: selected.name.clone(),
            file: selected.file.clone(),
            outcome: result.outcome,
            out_dir: Some(out_dir),
            files,
            result: Some(result),
            error: None,
            text: selected.text.clone(),
        }
    }

    /// The entry of a scenario the runner could not run.
    pub fn not_run(selected: &Selected, message: String) -> Self {
        Self {
            name: selected.name.clone(),
            file: selected.file.clone(),
            outcome: ScenarioOutcome::Error,
            out_dir: None,
            files: Vec::new(),
            result: None,
            error: Some(NotRun {
                source: ErrorSource::Runner,
                message,
            }),
            text: selected.text.clone(),
        }
    }

    /// Whether the runner left something it could not do (the scenario did not run, or an
    /// expectation could not be checked by its fault).
    fn has_runner_error(&self) -> bool {
        self.error.is_some()
            || self
                .result
                .as_ref()
                .is_some_and(|result| result.report.has_error_from(ErrorSource::Runner))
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
    /// Outcomes of every expectation.
    pub expectations: OutcomeCounts,
    /// Screenshots that were skipped.
    pub shots_skipped: usize,
}

impl Summary {
    /// The totals of `entries`.
    pub fn of(entries: &[Entry]) -> Self {
        let mut summary = Self {
            scenarios: entries.len(),
            ..Self::default()
        };
        for entry in entries {
            match entry.outcome {
                ScenarioOutcome::Passed => summary.passed += 1,
                ScenarioOutcome::Failed => summary.failed += 1,
                ScenarioOutcome::Error => summary.errors += 1,
            }
            if let Some(result) = &entry.result {
                let counts = result.report.counts;
                summary.expectations.passed += counts.passed;
                summary.expectations.failed += counts.failed;
                summary.expectations.errors += counts.errors;
                summary.shots_skipped += result.report.skipped_shots();
            }
        }
        summary
    }

    /// `2 scenarios: 1 passed, 1 failed, 0 errors; 5 expectations: 4 passed, 1 failed, 0
    /// errors; 1 screenshot skipped`.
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
        if self.shots_skipped > 0 {
            line.push_str(&format!(
                "; {} skipped",
                count(self.shots_skipped, "screenshot")
            ));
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
        .filter(|entry| entry.outcome == ScenarioOutcome::Failed)
        .collect();
    let runner: Vec<&Entry> = entries.iter().filter(|e| e.has_runner_error()).collect();
    let mut failure = if !mistakes.is_empty() {
        let errors = mistakes.len();
        Failure::validation(
            format!(
                "{} cannot be checked because the scenario is wrong; the first: {}",
                count(errors, "expectation"),
                mistakes[0].message
            ),
            mistakes,
        )
    } else if let Some(first) = failed.first() {
        Failure::test_failed(
            format!(
                "{} of {} failed; the first: {}: {}",
                count(failed.len(), "scenario"),
                entries.len(),
                first.file,
                first_problem(first)
            ),
            None,
        )
    } else if let Some(first) = runner.first() {
        Failure::internal(format!(
            "the scenario runner could not do its part in {}; the first: {}: {}",
            count(runner.len(), "scenario"),
            first.file,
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
        let Some(result) = &entry.result else {
            continue;
        };
        for expectation in &result.report.expectations {
            if expectation.error_source != Some(ErrorSource::Scenario) {
                continue;
            }
            let field = match expectation.expectation {
                Expectation::At { .. } => "check",
                Expectation::Event { .. } => "within_ticks",
                Expectation::NoErrors => "",
            };
            let path = if field.is_empty() {
                format!("expect[{}]", expectation.index)
            } else {
                format!("expect[{}].{field}", expectation.index)
            };
            let diagnostic = Diagnostic::error(expectation.message.clone())
                .expected("an expectation that can be checked")
                .found(expectation.expectation.to_string());
            diagnostics.push(at_field(&entry.file, &entry.text, diagnostic, &path));
        }
    }
    diagnostics
}

/// What went wrong first in `entry`: the stop, the first expectation that did not pass, or
/// why it did not run.
fn first_problem(entry: &Entry) -> String {
    if let Some(error) = &entry.error {
        return error.message.clone();
    }
    let Some(result) = &entry.result else {
        return "no result".to_owned();
    };
    let report = &result.report;
    let expectation = report
        .expectations
        .iter()
        .find(|e| e.outcome == Outcome::Failed)
        .or_else(|| report.failures().next());
    match (expectation, &report.stopped) {
        (Some(e), _) => format!("[{}] {}", e.index, e.message),
        (None, Some(stop)) => match stop.tick {
            Some(tick) => format!("the run stopped at tick {tick}: {}", stop.message),
            None => format!("the run stopped: {}", stop.message),
        },
        (None, None) => "no problem found".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Summary, count};
    use ferro_testkit::scenario::OutcomeCounts;

    #[test]
    fn the_summary_line_counts_scenarios_expectations_and_skipped_screenshots() {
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
        };
        assert_eq!(
            summary.line(),
            "2 scenarios: 1 passed, 1 failed, 0 errors; 5 expectations: 4 passed, 1 failed, \
             0 errors; 1 screenshot skipped"
        );
        assert_eq!(count(1, "error"), "1 error");
    }
}
