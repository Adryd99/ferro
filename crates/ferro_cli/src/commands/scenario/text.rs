//! The human output of `ferro scenario` (ADR-0160): per scenario its outcome, per expectation
//! its outcome, the expectation as written, the message with the tick and the values found,
//! then a summary line.

use std::path::Path;

use ferro_testkit::scenario::{Outcome, ShotStatus};

use super::report::{Entry, Ran, Summary};

/// The whole text: the warnings, every scenario, the summary.
pub fn render(warnings: &[String], entries: &[Entry], summary: &Summary) -> String {
    let mut lines: Vec<String> = warnings.to_vec();
    for entry in entries {
        match entry {
            Entry::Ran(ran) => scenario(ran, &mut lines),
            Entry::NotRun(not_run) => lines.push(format!(
                "{} {}: not run: {}",
                not_run.outcome.label(),
                not_run.file,
                not_run.message
            )),
        }
    }
    if entries.is_empty() {
        lines.push("no scenarios to run".to_owned());
    }
    lines.push(summary.line());
    lines.join("\n")
}

/// The lines of a scenario that ran.
fn scenario(ran: &Ran, lines: &mut Vec<String>) {
    let result = &ran.result;
    lines.push(format!(
        "{} {} (scene {}, seed {}, {} ticks)",
        result.outcome.label(),
        result.file,
        result.scene,
        result.seed,
        result.run_ticks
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
        lines.push(format!(
            "  [{}] {outcome}{source} {}",
            e.index, e.expectation
        ));
        lines.push(format!("      {}", e.message));
        if e.outcome != Outcome::Passed {
            if let Some(actual) = &e.actual {
                lines.push(format!("      actual: {actual}"));
            }
            if let Some(shot) = &e.screenshot {
                let file =
                    crate::offscreen::on_disk(Path::new(&ran.out_dir), &shot.to_string_lossy());
                lines.push(format!("      screenshot: {}", file.display()));
            }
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
        match (shot.status, &shot.path) {
            (ShotStatus::Taken, Some(path)) => lines.push(format!(
                "  screenshot at tick {}: {}",
                shot.tick,
                crate::offscreen::on_disk(Path::new(&ran.out_dir), &path.to_string_lossy())
                    .display()
            )),
            (status, _) => lines.push(format!(
                "  screenshot at tick {} {}: {}",
                shot.tick,
                status.as_str(),
                shot.reason.as_deref().unwrap_or("not taken")
            )),
        }
        if let Some(golden) = &shot.golden {
            lines.push(format!(
                "      golden {}: {}",
                golden.status.as_str().to_uppercase(),
                golden.message
            ));
        }
    }
    lines.push(format!("  output in {}", ran.out_dir));
}
