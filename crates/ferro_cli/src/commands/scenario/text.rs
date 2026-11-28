//! The human output of `ferro scenario` (ADR-0160): per scenario its outcome, per expectation
//! its outcome, the expectation as written, the message with the tick and the values found,
//! then a summary line.

use ferro_testkit::scenario::{Outcome, ShotStatus};

use super::report::{Entry, Summary};

/// The whole text: the warnings, every scenario, the summary.
pub fn render(warnings: &[String], entries: &[Entry], summary: &Summary) -> String {
    let mut lines: Vec<String> = warnings.to_vec();
    for entry in entries {
        scenario(entry, &mut lines);
    }
    if entries.is_empty() {
        lines.push("no scenarios to run".to_owned());
    }
    lines.push(summary.line());
    lines.join("\n")
}

/// The lines of one scenario.
fn scenario(entry: &Entry, lines: &mut Vec<String>) {
    let label = entry.outcome.label();
    let Some(result) = &entry.result else {
        let message = entry
            .error
            .as_ref()
            .map_or("it did not run", |error| error.message.as_str());
        lines.push(format!("{label} {}: {message}", entry.file));
        return;
    };
    lines.push(format!(
        "{label} {} (scene {}, seed {}, {} ticks)",
        entry.file, result.scene, result.seed, result.run_ticks
    ));
    let report = &result.report;
    for e in &report.expectations {
        let outcome = match e.outcome {
            Outcome::Passed => "passed",
            Outcome::Failed => "failed",
            Outcome::Error => "error",
        };
        let source = e
            .error_source
            .map(|source| format!(" ({})", source.as_str()))
            .unwrap_or_default();
        lines.push(format!("  [{}] {outcome}{source} {}", e.index, e.expectation));
        lines.push(format!("      {}", e.message));
        if e.outcome != Outcome::Passed
            && let Some(actual) = &e.actual
        {
            lines.push(format!("      actual: {actual}"));
        }
    }
    if report.expectations.is_empty() {
        lines.push("  no expectations".to_owned());
    }
    if let Some(stop) = &report.stopped {
        let at = stop
            .tick
            .map_or_else(String::new, |tick| format!(" at tick {tick}"));
        lines.push(format!("  the run stopped{at}: {}", stop.message));
    }
    for shot in &report.shots {
        match (shot.status, &shot.path, &shot.reason) {
            (ShotStatus::Taken, Some(path), _) => lines.push(format!(
                "  screenshot at tick {}: {}",
                shot.tick,
                path.display()
            )),
            (_, _, reason) => lines.push(format!(
                "  screenshot at tick {} skipped: {}",
                shot.tick,
                reason.as_deref().unwrap_or("not taken")
            )),
        }
    }
    if let Some(dir) = &entry.out_dir {
        lines.push(format!("  output in {dir}"));
    }
}
