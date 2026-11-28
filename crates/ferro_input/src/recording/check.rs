//! Checks of a recording: its own structure, and whether given bindings can replay it.

use std::collections::BTreeSet;

use ferro_core::{Diagnostic, TickRate};

use super::{FORMAT_VERSION, InputRecording};
use crate::bindings::{ActionKind, Bindings};
use crate::frame::InputFrame;
use crate::locate::FieldIndex;

/// Diagnostics with the file and, when the source text is known, the line of the field.
struct Report<'a> {
    file: &'a str,
    index: Option<&'a FieldIndex>,
    diagnostics: Vec<Diagnostic>,
}

impl Report<'_> {
    fn push(&mut self, diagnostic: Diagnostic, field_name: &str, occurrence: usize) {
        let mut diagnostic = diagnostic.in_file(self.file);
        if let Some((line, column)) = self
            .index
            .and_then(|index| index.find(field_name, occurrence))
        {
            diagnostic = diagnostic.at(line, column);
        }
        self.diagnostics.push(diagnostic);
    }
}

/// Problems that make the recording itself invalid (ADR-0051).
pub(super) fn structure(
    recording: &InputRecording,
    file: &str,
    index: Option<&FieldIndex>,
) -> Vec<Diagnostic> {
    let mut report = Report {
        file,
        index,
        diagnostics: Vec::new(),
    };
    if recording.version != FORMAT_VERSION {
        let diagnostic = Diagnostic::error(format!(
            "unsupported input recording version {}",
            recording.version
        ))
        .field("version")
        .expected(FORMAT_VERSION.to_string())
        .found(recording.version.to_string());
        report.push(diagnostic, "version", 0);
    }
    let mut previous_tick = None;
    let mut press_index = 0;
    for (i, frame) in recording.frames.iter().enumerate() {
        for diagnostic in frame_problems(frame, i, previous_tick, recording.ticks) {
            report.push(diagnostic, "tick", i);
        }
        previous_tick = Some(frame.tick.0);
        let mut last_at = 0.0_f32;
        for (j, press) in frame.presses.iter().enumerate() {
            let problem = |field: &str, message: &str| {
                Diagnostic::error(format!(
                    "frame of tick {}: press of `{}` {message}",
                    frame.tick.0, press.action
                ))
                .field(format!("frames[{i}].presses[{j}].{field}"))
            };
            let mut problems = Vec::new();
            if !(0.0..=1.0).contains(&press.at) {
                problems.push(
                    problem("at", "is outside the tick")
                        .expected("a fraction of the tick in [0, 1]")
                        .found(format!("{:?}", press.at)),
                );
            } else if press.at < last_at {
                problems.push(
                    problem("at", "is earlier than the press before it")
                        .expected(format!(
                            "presses in chronological order (at >= {last_at:?})"
                        ))
                        .found(format!("{:?}", press.at)),
                );
            } else {
                last_at = press.at;
            }
            if !(0.0..=1.0).contains(&press.alpha) {
                problems.push(
                    problem("alpha", "has an interpolation factor outside [0, 1]")
                        .expected("an alpha in [0, 1]")
                        .found(format!("{:?}", press.alpha)),
                );
            }
            if !press.mouse.iter().all(|v| v.is_finite()) {
                problems.push(
                    problem("mouse", "has a mouse motion that is not finite")
                        .expected("finite counts")
                        .found(format!("{:?}", press.mouse)),
                );
            }
            for diagnostic in problems {
                report.push(diagnostic, "action", press_index);
            }
            press_index += 1;
        }
    }
    report.diagnostics
}

/// Problems of frame `i` itself (not of its presses), given the tick of the frame before it.
fn frame_problems(
    frame: &InputFrame,
    i: usize,
    previous_tick: Option<u64>,
    ticks: u64,
) -> Vec<Diagnostic> {
    let tick = frame.tick.0;
    let problem = |field: String, message: &str| {
        Diagnostic::error(format!("frame of tick {tick}: {message}")).field(field)
    };
    let mut problems = Vec::new();
    if let Some(previous) = previous_tick
        && tick <= previous
    {
        problems.push(
            problem(
                format!("frames[{i}].tick"),
                "frames are not in increasing tick order",
            )
            .expected(format!("a tick greater than {previous}"))
            .found(tick.to_string()),
        );
    }
    if tick >= ticks {
        problems.push(
            problem(
                format!("frames[{i}].tick"),
                "frame is past the end of the session",
            )
            .expected(format!("a tick below `ticks` ({ticks})"))
            .found(tick.to_string()),
        );
    }
    if !frame.mouse.iter().all(|v| v.is_finite()) {
        problems.push(
            problem(
                format!("frames[{i}].mouse"),
                "mouse motion is not a finite number",
            )
            .expected("finite counts")
            .found(format!("{:?}", frame.mouse)),
        );
    }
    for (name, value) in &frame.axes {
        if !value.is_finite() {
            problems.push(
                problem(
                    format!("frames[{i}].axes.{name}"),
                    "an axis is not a finite number",
                )
                .expected("a finite value")
                .found(format!("{value:?}")),
            );
        }
    }
    for (name, value) in &frame.axes2 {
        if !value.iter().all(|v| v.is_finite()) {
            problems.push(
                problem(
                    format!("frames[{i}].axes2.{name}"),
                    "an axis is not a finite number",
                )
                .expected("finite values")
                .found(format!("{value:?}")),
            );
        }
    }
    if names(frame).any(str::is_empty) {
        problems.push(
            problem(format!("frames[{i}]"), "an action name is empty")
                .expected("the name of a declared action")
                .found("\"\""),
        );
    }
    problems
}

/// Every action name a frame mentions, with duplicates.
fn names(frame: &InputFrame) -> impl Iterator<Item = &str> {
    frame
        .presses
        .iter()
        .map(|press| press.action.as_str())
        .chain(frame.released.iter().map(String::as_str))
        .chain(frame.held.iter().map(String::as_str))
        .chain(frame.axes.keys().map(String::as_str))
        .chain(frame.axes2.keys().map(String::as_str))
}

/// Problems that stop `bindings` at `tick_rate` from replaying `recording`.
pub(super) fn compatibility(
    recording: &InputRecording,
    bindings: &Bindings,
    tick_rate: TickRate,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    if recording.tick_rate != tick_rate {
        diagnostics.push(
            Diagnostic::error(format!(
                "the recording runs at {} Hz but the simulation at {} Hz",
                recording.tick_rate.hz(),
                tick_rate.hz()
            ))
            .field("tick_rate")
            .expected(tick_rate.hz().to_string())
            .found(recording.tick_rate.hz().to_string()),
        );
    }
    let hash = bindings.hash();
    if recording.bindings_hash != hash {
        diagnostics.push(
            Diagnostic::warning(
                "the recording was made with different bindings; its actions are matched by name",
            )
            .field("bindings_hash")
            .expected(format!("\"{hash}\""))
            .found(format!("\"{}\"", recording.bindings_hash)),
        );
    }
    // Each problem once, at the first frame that shows it.
    let mut reported = BTreeSet::new();
    for (i, frame) in recording.frames.iter().enumerate() {
        let uses = frame
            .presses
            .iter()
            .map(|press| (press.action.as_str(), ActionKind::Button, "presses"))
            .chain(
                frame
                    .released
                    .iter()
                    .map(|a| (a.as_str(), ActionKind::Button, "released")),
            )
            .chain(
                frame
                    .held
                    .iter()
                    .map(|a| (a.as_str(), ActionKind::Button, "held")),
            )
            .chain(
                frame
                    .axes
                    .keys()
                    .map(|a| (a.as_str(), ActionKind::Axis1, "axes")),
            )
            .chain(
                frame
                    .axes2
                    .keys()
                    .map(|a| (a.as_str(), ActionKind::Axis2, "axes2")),
            );
        for (action, kind, field) in uses {
            let actual = bindings.kind(action);
            if actual == Some(kind) || !reported.insert(action.to_owned()) {
                continue;
            }
            let tick = frame.tick.0;
            let diagnostic = match actual {
                None => Diagnostic::error(format!(
                    "frame of tick {tick}: action `{action}` is not in the bindings"
                ))
                .expected("an action declared in the bindings"),
                Some(actual) => Diagnostic::error(format!(
                    "frame of tick {tick}: `{action}` is used as {kind:?} but the bindings declare it {actual:?}"
                ))
                .expected(format!("{actual:?} values")),
            };
            diagnostics.push(
                diagnostic
                    .field(format!("frames[{i}].{field}"))
                    .found(format!("\"{action}\"")),
            );
        }
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use ferro_core::{Severity, TickRate};

    use crate::fixtures;
    use crate::recording::InputRecording;

    fn problems(frames: &str) -> Vec<ferro_core::Diagnostic> {
        let text = format!(
            "InputRecording(\n    version: 1,\n    tick_rate: 128,\n    bindings_hash: \"x\",\n    ticks: 10,\n    frames: [\n{frames}\n    ],\n)\n"
        );
        InputRecording::from_ron(&text, "recordings/bad.input.ron").expect_err("invalid")
    }

    #[test]
    fn reports_structural_problems_with_lines() {
        let errors = problems(
            "        (tick: 3, presses: [(action: \"Fire\", at: 0.5), (action: \"Fire\", at: 0.25)]),\n        (tick: 3),\n        (tick: 12, presses: [(action: \"Jump\", at: 1.5, alpha: -0.1)]),\n        (tick: 4, axes: {\"\": 1.0}, mouse: (inf, 0.0)),",
        );
        let summary: Vec<(Option<u32>, Option<&str>)> = errors
            .iter()
            .map(|d| (d.line, d.field.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (Some(7), Some("frames[0].presses[1].at")),
                (Some(8), Some("frames[1].tick")),
                (Some(9), Some("frames[2].tick")),
                (Some(9), Some("frames[2].presses[0].at")),
                (Some(9), Some("frames[2].presses[0].alpha")),
                (Some(10), Some("frames[3].tick")),
                (Some(10), Some("frames[3].mouse")),
                (Some(10), Some("frames[3]")),
            ]
        );
        assert_eq!(
            errors[2].message,
            "frame of tick 12: frame is past the end of the session"
        );
        assert_eq!(errors[0].column, Some(57), "points at the second press");
    }

    #[test]
    fn rejects_other_versions_and_unknown_fields() {
        let text = "InputRecording(version: 2, tick_rate: 128, bindings_hash: \"x\", ticks: 0, frames: [])";
        let errors = InputRecording::from_ron(text, "a.ron").expect_err("version");
        assert_eq!(errors[0].field.as_deref(), Some("version"));
        assert_eq!(errors[0].expected.as_deref(), Some("1"));
        assert_eq!(errors[0].column, Some(16));
        let errors = problems("        (tick: 1, pressed: [\"Fire\"]),");
        assert_eq!(errors[0].found.as_deref(), Some("`pressed`"));
        assert_eq!(errors[0].line, Some(7));
    }

    #[test]
    fn zero_axes_are_dropped_on_read() {
        let text = "InputRecording(version: 1, tick_rate: 128, bindings_hash: \"x\", ticks: 2, frames: [(tick: 1, axes: {\"MoveForward\": 0.0, \"MoveRight\": -1.0}, axes2: {\"Look\": (0.0, 0.0)})])";
        let recording = InputRecording::from_ron(text, "a.ron").expect("valid");
        assert_eq!(recording.frames[0].axes.len(), 1);
        assert!(recording.frames[0].axes2.is_empty());
    }

    #[test]
    fn compatibility_with_bindings() {
        let bindings = fixtures::bindings();
        let text = r#"InputRecording(version: 1, tick_rate: 64, bindings_hash: "0123456789abcdef", ticks: 9, frames: [
            (tick: 1, presses: [(action: "Fire")], held: ["Fire", "Sprint"]),
            (tick: 2, held: ["Fire", "Sprint"], axes: {"Look": 1.0}),
            (tick: 3, axes2: {"MoveForward": (1.0, 0.0)}),
        ])"#;
        let recording = InputRecording::from_ron(text, "a.ron").expect("well formed");
        let problems = recording.check(&bindings, TickRate::DEFAULT);
        let summary: Vec<(Severity, Option<&str>, &str)> = problems
            .iter()
            .map(|d| (d.severity, d.field.as_deref(), d.message.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (
                    Severity::Error,
                    Some("tick_rate"),
                    "the recording runs at 64 Hz but the simulation at 128 Hz"
                ),
                (
                    Severity::Warning,
                    Some("bindings_hash"),
                    "the recording was made with different bindings; its actions are matched by name"
                ),
                (
                    Severity::Error,
                    Some("frames[0].held"),
                    "frame of tick 1: action `Sprint` is not in the bindings"
                ),
                (
                    Severity::Error,
                    Some("frames[1].axes"),
                    "frame of tick 2: `Look` is used as Axis1 but the bindings declare it Axis2"
                ),
                (
                    Severity::Error,
                    Some("frames[2].axes2"),
                    "frame of tick 3: `MoveForward` is used as Axis2 but the bindings declare it Axis1"
                ),
            ]
        );
        let mut matching = recording.clone();
        matching.tick_rate = TickRate::DEFAULT;
        matching.bindings_hash = bindings.hash();
        matching.frames.truncate(1);
        matching.frames[0].held.remove("Sprint");
        assert!(matching.check(&bindings, TickRate::DEFAULT).is_empty());
    }

    #[test]
    fn code_built_recordings_validate_too() {
        let mut recording = InputRecording::new(TickRate::DEFAULT, "x");
        assert!(recording.validate("<code>").is_ok());
        recording
            .frames
            .push(crate::frame::InputFrame::empty(ferro_core::Tick(0)));
        let errors = recording
            .validate("<code>")
            .expect_err("tick 0 is past ticks = 0");
        assert_eq!(errors[0].line, None);
        assert_eq!(errors[0].file.as_deref(), Some("<code>"));
    }
}
