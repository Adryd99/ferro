//! Checks of a recording: its own structure, and whether a simulation replays it identically.

use std::collections::BTreeSet;

use ferro_core::{Diagnostic, RonSlice, TickRate, field_path, suggest};

use super::{FORMAT_VERSION, InputRecording};
use crate::bindings::{ActionKind, Bindings};
use crate::frame::{InputFrame, Press};
use crate::view::LookSettings;

/// Diagnostics with the file and, when the source text is known, the position of the field.
struct Report<'a> {
    file: &'a str,
    document: Option<&'a RonSlice<'a>>,
    diagnostics: Vec<Diagnostic>,
}

impl Report<'_> {
    /// Records `diagnostic` in the file and, when the source text is known, at the position of
    /// its field (a field that is not written points at the frame or press that lacks it).
    fn push(&mut self, diagnostic: Diagnostic) {
        let diagnostic = match (self.document, diagnostic.field.clone()) {
            (Some(document), Some(field)) => document.place(diagnostic, &field),
            _ => diagnostic.in_file(self.file),
        };
        self.diagnostics.push(diagnostic);
    }
}

/// Problems that make the recording itself invalid (ADR-0051).
pub(super) fn structure(
    recording: &InputRecording,
    file: &str,
    document: Option<&RonSlice<'_>>,
) -> Vec<Diagnostic> {
    let mut report = Report {
        file,
        document,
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
        report.push(diagnostic);
    }
    let mouse_action = recording.mouse_motion_action.as_deref();
    if mouse_action == Some("") {
        let diagnostic = Diagnostic::error("the action driven by the mouse has an empty name")
            .field("mouse_motion_action")
            .expected("the name of the Axis2 action bound to MouseMotion, e.g. \"Look\"")
            .found("\"\"");
        report.push(diagnostic);
    }
    let mut previous_tick = None;
    for (i, frame) in recording.frames.iter().enumerate() {
        for diagnostic in frame_problems(frame, i, previous_tick, recording.ticks, mouse_action) {
            report.push(diagnostic);
        }
        previous_tick = Some(frame.tick.0);
        let mut last_at = 0.0_f32;
        for (j, press) in frame.presses.iter().enumerate() {
            for diagnostic in press_problems(frame, i, j, press, &mut last_at) {
                report.push(diagnostic);
            }
        }
    }
    report.diagnostics
}

/// Problems of `frame` on its own as frame `i` of a recording whose mouse drives
/// `mouse_action`: the checks of [`structure`] that need neither the other frames nor the
/// length of the session.
pub(super) fn frame_alone(
    frame: &InputFrame,
    i: usize,
    mouse_action: Option<&str>,
) -> Vec<Diagnostic> {
    let ticks = frame.tick.0.saturating_add(1);
    let mut problems = frame_problems(frame, i, None, ticks, mouse_action);
    let mut last_at = 0.0_f32;
    for (j, press) in frame.presses.iter().enumerate() {
        problems.extend(press_problems(frame, i, j, press, &mut last_at));
    }
    problems
}

/// Problems of frame `i` itself (not of its presses), given the tick of the frame before it
/// and the action that follows the mouse.
fn frame_problems(
    frame: &InputFrame,
    i: usize,
    previous_tick: Option<u64>,
    ticks: u64,
    mouse_action: Option<&str>,
) -> Vec<Diagnostic> {
    let tick = frame.tick.0;
    let problem = |field: String, message: &str| {
        Diagnostic::error(format!("frame of tick {tick}: {message}")).field(field)
    };
    let mut problems = Vec::new();
    if let Some(previous) = previous_tick
        && tick <= previous
    {
        let diagnostic = problem(
            format!("frames[{i}].tick"),
            "frames are not in increasing tick order",
        )
        .expected(format!("a tick greater than {previous}"))
        .found(tick.to_string());
        problems.push(diagnostic);
    }
    if tick >= ticks {
        let diagnostic = problem(
            format!("frames[{i}].tick"),
            "frame is past the end of the session",
        )
        .expected(format!("a tick below `ticks` ({ticks})"))
        .found(tick.to_string());
        problems.push(diagnostic);
    }
    let mouse_is_finite = frame.mouse.iter().all(|v| v.is_finite());
    if !mouse_is_finite {
        let diagnostic = problem(
            format!("frames[{i}].mouse"),
            "mouse motion is not a finite number",
        )
        .expected("finite counts")
        .found(pair(frame.mouse));
        problems.push(diagnostic);
    }
    for (name, value) in &frame.axes {
        if !(-1.0..=1.0).contains(value) {
            let diagnostic = problem(
                field_path::join_key(&format!("frames[{i}].axes"), name),
                "an Axis1 value is outside [-1, 1]",
            )
            .expected("a value in [-1, 1]")
            .found(format!("{value:?}"));
            problems.push(diagnostic);
        }
    }
    for (name, value) in &frame.axes2 {
        if Some(name.as_str()) != mouse_action && !value.iter().all(|v| (-1.0..=1.0).contains(v)) {
            let diagnostic = problem(
                field_path::join_key(&format!("frames[{i}].axes2"), name),
                "a stick position is outside [-1, 1]",
            )
            .expected(format!(
                "a stick position in [-1, 1]² (if `{name}` follows the mouse, name it in \
                 `mouse_motion_action`)"
            ))
            .found(pair(*value));
            problems.push(diagnostic);
        }
    }
    if let Some(action) = mouse_action
        && mouse_is_finite
    {
        let value = frame.axes2.get(action).copied().unwrap_or([0.0; 2]);
        if value != frame.mouse {
            let diagnostic = problem(
                field_path::join_key(&format!("frames[{i}].axes2"), action),
                &format!("`{action}` follows the mouse, so its value is the tick's mouse motion"),
            )
            .expected(format!("{} (the frame's `mouse`)", pair(frame.mouse)))
            .found(pair(value));
            problems.push(diagnostic);
        }
    }
    if names(frame).any(str::is_empty) {
        let diagnostic = problem(format!("frames[{i}]"), "an action name is empty")
            .expected("the name of a declared action")
            .found("\"\"");
        problems.push(diagnostic);
    }
    problems
}

/// Problems of press `j` of frame `i`; `last_at` is the time of the press before it.
fn press_problems(
    frame: &InputFrame,
    i: usize,
    j: usize,
    press: &Press,
    last_at: &mut f32,
) -> Vec<Diagnostic> {
    let problem = |field: &str, message: &str| {
        Diagnostic::error(format!(
            "frame of tick {}: press of `{}` {message}",
            frame.tick.0, press.action
        ))
        .field(format!("frames[{i}].presses[{j}].{field}"))
    };
    let mut problems = Vec::new();
    if !(0.0..=1.0).contains(&press.at) {
        let diagnostic = problem("at", "is outside the tick")
            .expected("a fraction of the tick in [0, 1]")
            .found(format!("{:?}", press.at));
        problems.push(diagnostic);
    } else if press.at < *last_at {
        let diagnostic = problem("at", "is earlier than the press before it")
            .expected(format!(
                "presses in chronological order (at >= {:?})",
                *last_at
            ))
            .found(format!("{:?}", press.at));
        problems.push(diagnostic);
    } else {
        *last_at = press.at;
    }
    // The newest tick on screen is before the press's tick and not before the world that
    // exists before tick 0.
    let most_behind = frame.tick.0.saturating_add(1);
    if press.ticks_behind == 0 || u64::from(press.ticks_behind) > most_behind {
        let diagnostic = problem("ticks_behind", "shows a tick that cannot be on screen")
            .expected(format!(
                "between 1 (the previous tick) and {most_behind} (the world before tick 0)"
            ))
            .found(press.ticks_behind.to_string());
        problems.push(diagnostic);
    }
    if !(0.0..=1.0).contains(&press.alpha) {
        let diagnostic = problem("alpha", "has an interpolation factor outside [0, 1]")
            .expected("an alpha in [0, 1]")
            .found(format!("{:?}", press.alpha));
        problems.push(diagnostic);
    }
    if !press.mouse.iter().all(|v| v.is_finite()) {
        let diagnostic = problem("mouse", "has a mouse motion that is not finite")
            .expected("finite counts")
            .found(pair(press.mouse));
        problems.push(diagnostic);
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

/// Problems that stop a simulation at `tick_rate` with `bindings` and `look` from replaying
/// `recording` identically; every diagnostic names `file`.
pub(super) fn compatibility(
    recording: &InputRecording,
    bindings: &Bindings,
    tick_rate: TickRate,
    look: &LookSettings,
    file: &str,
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
    if !recording.look.rotates_like(look) {
        diagnostics.push(
            Diagnostic::error(
                "the recording was made with other look settings: the replayed view and shots \
                 would differ",
            )
            .field("look")
            .expected(describe_look(look))
            .found(describe_look(&recording.look)),
        );
    }
    let recorded = recording.mouse_motion_action.as_deref();
    let bound = bindings.mouse_motion_action();
    if recorded != bound {
        let name =
            |action: Option<&str>| action.map_or("no action".to_owned(), |a| format!("`{a}`"));
        let quoted =
            |action: Option<&str>| action.map_or("none".to_owned(), |a| format!("\"{a}\""));
        diagnostics.push(
            Diagnostic::error(format!(
                "the recording's mouse motion drove {}, but in the bindings it drives {}",
                name(recorded),
                name(bound)
            ))
            .field("mouse_motion_action")
            .expected(quoted(bound))
            .found(quoted(recorded)),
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
    diagnostics.extend(action_problems(recording, bindings));
    diagnostics
        .into_iter()
        .map(|diagnostic| diagnostic.in_file(file))
        .collect()
}

/// Actions of the frames that the bindings do not declare, or declare with another kind:
/// each problem once, at the first frame that shows it.
fn action_problems(recording: &InputRecording, bindings: &Bindings) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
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
                None => unknown_action(tick, action, kind, bindings),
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

/// An action of `kind` the bindings do not declare, with the likely intended one and the list
/// of declared actions of that kind.
fn unknown_action(tick: u64, action: &str, kind: ActionKind, bindings: &Bindings) -> Diagnostic {
    let declared: Vec<&str> = bindings
        .actions()
        .iter()
        .filter(|declared| declared.kind == kind)
        .map(|declared| declared.name.as_str())
        .collect();
    let hint = suggest(action, declared.iter().copied())
        .map(|close| format!(" (did you mean `{close}`?)"))
        .unwrap_or_default();
    let expected = if declared.is_empty() {
        format!("a {kind:?} action declared in the bindings (they declare none)")
    } else {
        let list: Vec<String> = declared.iter().map(|name| format!("`{name}`")).collect();
        format!("one of the declared {kind:?} actions: {}", list.join(", "))
    };
    Diagnostic::error(format!(
        "frame of tick {tick}: action `{action}` is not in the bindings{hint}"
    ))
    .expected(expected)
}

/// A two-component value as written in RON: `(12.0, -3.0)`.
fn pair(value: [f32; 2]) -> String {
    format!("({:?}, {:?})", value[0], value[1])
}

/// Look settings as written in a recording header.
fn describe_look(look: &LookSettings) -> String {
    format!(
        "(sensitivity: {:?}, invert_y: {}, max_pitch: {:?})",
        f64::from(look.sensitivity),
        look.invert_y,
        look.max_pitch
    )
}

#[cfg(test)]
mod tests {
    use ferro_core::{Severity, TickRate};

    use crate::fixtures;
    use crate::recording::InputRecording;
    use crate::sensitivity::Sensitivity;
    use crate::view::LookSettings;

    const HEADER: &str = "InputRecording(\n    version: 1,\n    tick_rate: 128,\n    bindings_hash: \"x\",\n    mouse_motion_action: \"Look\",\n    look: (sensitivity: 0.028),\n    ticks: 10,\n    frames: [\n";

    fn problems(frames: &str) -> Vec<ferro_core::Diagnostic> {
        let text = format!("{HEADER}{frames}\n    ],\n)\n");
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
                (Some(9), Some("frames[0].presses[1].at")),
                (Some(10), Some("frames[1].tick")),
                (Some(11), Some("frames[2].tick")),
                (Some(11), Some("frames[2].presses[0].at")),
                (Some(11), Some("frames[2].presses[0].alpha")),
                (Some(12), Some("frames[3].tick")),
                (Some(12), Some("frames[3].mouse")),
                (Some(12), Some("frames[3]")),
            ]
        );
        assert_eq!(
            errors[2].message,
            "frame of tick 12: frame is past the end of the session"
        );
        assert_eq!(
            errors[0].column,
            Some(73),
            "points at the second press's `at`"
        );
        assert_eq!(errors[4].column, Some(56), "points at `alpha`");
        assert_eq!(errors[6].column, Some(36), "points at the frame's `mouse`");
    }

    #[test]
    fn values_live_input_cannot_produce_are_rejected() {
        let errors = problems(
            "        (tick: 1, axes: {\"MoveForward\": 5.0}, axes2: {\"LookStick\": (0.5, -2.0)}),\n        (tick: 2, axes2: {\"Look\": (4.0, 1.0)}, mouse: (4.0, 2.0)),\n        (tick: 3, mouse: (1.0, 0.0)),\n        (tick: 4, axes2: {\"Look\": (1.0, 0.0)}),\n        (tick: 5, presses: [(action: \"Fire\", ticks_behind: 0), (action: \"Fire\", ticks_behind: 7)]),\n        (tick: 6, presses: [(action: \"Fire\", ticks_behind: 7)]),",
        );
        let summary: Vec<(Option<u32>, Option<&str>)> = errors
            .iter()
            .map(|d| (d.line, d.field.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (Some(9), Some("frames[0].axes.MoveForward")),
                (Some(9), Some("frames[0].axes2.LookStick")),
                (Some(10), Some("frames[1].axes2.Look")),
                (Some(11), Some("frames[2].axes2.Look")),
                (Some(12), Some("frames[3].axes2.Look")),
                (Some(13), Some("frames[4].presses[0].ticks_behind")),
                (Some(13), Some("frames[4].presses[1].ticks_behind")),
            ],
            "{errors:#?}"
        );
        assert_eq!(errors[0].expected.as_deref(), Some("a value in [-1, 1]"));
        assert_eq!(
            errors[2].message,
            "frame of tick 2: `Look` follows the mouse, so its value is the tick's mouse motion"
        );
        assert_eq!(
            errors[2].expected.as_deref(),
            Some("(4.0, 2.0) (the frame's `mouse`)")
        );
        assert_eq!(errors[3].found.as_deref(), Some("(0.0, 0.0)"));
        assert_eq!(
            errors[6].expected.as_deref(),
            Some("between 1 (the previous tick) and 6 (the world before tick 0)")
        );
    }

    #[test]
    fn rejects_other_versions_and_unknown_fields() {
        let text = "InputRecording(version: 2, tick_rate: 128, bindings_hash: \"x\", look: (sensitivity: 0.028), ticks: 0, frames: [])";
        let errors = InputRecording::from_ron(text, "a.ron").expect_err("version");
        assert_eq!(errors[0].field.as_deref(), Some("version"));
        assert_eq!(errors[0].expected.as_deref(), Some("1"));
        assert_eq!(errors[0].column, Some(16));
        let errors = problems("        (tick: 1, pressed: [\"Fire\"]),");
        assert_eq!(errors[0].found.as_deref(), Some("`pressed`"));
        assert_eq!(errors[0].line, Some(9));
        assert_eq!(errors[0].field.as_deref(), Some("frames[0].pressed"));
        assert!(
            errors[0].message.ends_with("did you mean `presses`?"),
            "{}",
            errors[0]
        );
        let text = "InputRecording(version: 1, tick_rate: 128, bindings_hash: \"x\", ticks: 0, frames: [])";
        let errors = InputRecording::from_ron(text, "a.ron").expect_err("no look");
        assert_eq!(errors[0].expected.as_deref(), Some("field `look`"));
    }

    #[test]
    fn map_keys_that_are_not_identifiers_are_quoted_in_field_paths() {
        let errors = problems("        (tick: 1, axes: {\"Move Forward\": 5.0}),");
        let [error] = errors.as_slice() else {
            panic!("one problem expected: {errors:#?}");
        };
        assert_eq!(
            error.field.as_deref(),
            Some("frames[0].axes[\"Move Forward\"]")
        );
        assert_eq!(
            (error.line, error.column),
            (Some(9), Some(26)),
            "points at the key"
        );
    }

    #[test]
    fn zero_axes_are_dropped_on_read() {
        let text = "InputRecording(version: 1, tick_rate: 128, bindings_hash: \"x\", look: (sensitivity: 0.028), ticks: 2, frames: [(tick: 1, axes: {\"MoveForward\": 0.0, \"MoveRight\": -1.0}, axes2: {\"Look\": (0.0, 0.0)})])";
        let recording = InputRecording::from_ron(text, "a.ron").expect("valid");
        assert_eq!(recording.frames[0].axes.len(), 1);
        assert!(recording.frames[0].axes2.is_empty());
    }

    #[test]
    fn compatibility_with_bindings() {
        let bindings = fixtures::bindings();
        let text = r#"InputRecording(version: 1, tick_rate: 64, bindings_hash: "0123456789abcdef", look: (sensitivity: 0.022), ticks: 9, frames: [
            (tick: 1, presses: [(action: "Fire")], held: ["Fire", "Sprint"]),
            (tick: 2, held: ["Fire", "Sprint", "Wlak"], axes: {"Look": 1.0}),
            (tick: 3, axes2: {"MoveForward": (1.0, 0.0)}),
        ])"#;
        let recording = InputRecording::from_ron(text, "a.ron").expect("well formed");
        let problems = recording.check(
            &bindings,
            TickRate::DEFAULT,
            &fixtures::look(),
            "recordings/a.input.ron",
        );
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
                    Severity::Error,
                    Some("look"),
                    "the recording was made with other look settings: the replayed view and shots would differ"
                ),
                (
                    Severity::Error,
                    Some("mouse_motion_action"),
                    "the recording's mouse motion drove no action, but in the bindings it drives `Look`"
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
                    Some("frames[1].held"),
                    "frame of tick 2: action `Wlak` is not in the bindings (did you mean `Walk`?)"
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
        assert!(
            problems
                .iter()
                .all(|d| d.file.as_deref() == Some("recordings/a.input.ron"))
        );
        assert_eq!(
            problems[1].expected.as_deref(),
            Some("(sensitivity: 0.028, invert_y: false, max_pitch: 89.0)")
        );
        assert_eq!(
            problems[1].found.as_deref(),
            Some("(sensitivity: 0.022, invert_y: false, max_pitch: 89.0)")
        );
        assert_eq!(problems[2].expected.as_deref(), Some("\"Look\""));
        assert_eq!(problems[2].found.as_deref(), Some("none"));
        assert_eq!(
            problems[4].expected.as_deref(),
            Some("one of the declared Button actions: `Crouch`, `Fire`, `Jump`, `Reload`, `Walk`")
        );
        assert_eq!(
            problems[4].to_string(),
            "recordings/a.input.ron: error: frame of tick 1: action `Sprint` is not in the bindings (field `frames[0].held`, expected one of the declared Button actions: `Crouch`, `Fire`, `Jump`, `Reload`, `Walk`, found \"Sprint\")"
        );

        let mut matching = recording.clone();
        matching.tick_rate = TickRate::DEFAULT;
        matching.bindings_hash = bindings.hash();
        matching.mouse_motion_action = Some("Look".into());
        matching.look = fixtures::look();
        matching.frames.truncate(1);
        matching.frames[0].held.remove("Sprint");
        assert!(
            matching
                .check(&bindings, TickRate::DEFAULT, &fixtures::look(), "a.ron")
                .is_empty()
        );
        let valorant = LookSettings::new(Sensitivity::valorant(0.4).expect("valid"));
        assert!(
            matching
                .check(&bindings, TickRate::DEFAULT, &valorant, "a.ron")
                .is_empty(),
            "0.07 × 0.4 and 0.028 are the same f32 degrees per count"
        );
    }

    #[test]
    fn code_built_recordings_validate_too() {
        let mut recording =
            InputRecording::new(TickRate::DEFAULT, &fixtures::bindings(), fixtures::look());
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

    #[test]
    fn a_frame_alone_gets_the_checks_of_a_recording() {
        let mut recording =
            InputRecording::new(TickRate::DEFAULT, &fixtures::bindings(), fixtures::look());
        let mut frame = crate::frame::InputFrame::empty(ferro_core::Tick(2));
        frame.axes.insert("MoveForward".into(), 2.0);
        frame.mouse = [1.0, 0.0];
        frame.presses.push(crate::frame::Press {
            ticks_behind: 9,
            ..crate::frame::Press::new("Fire")
        });
        let alone = super::frame_alone(&frame, 0, Some("Look"));
        assert_eq!(alone, recording.next_frame_problems(&frame));
        recording.frames.push(frame);
        recording.ticks = 3;
        let whole = recording.validate("a.ron").expect_err("invalid");
        let alone: Vec<ferro_core::Diagnostic> = alone
            .into_iter()
            .map(|diagnostic| diagnostic.in_file("a.ron"))
            .collect();
        assert_eq!(alone, whole);
        let fields: Vec<Option<&str>> = alone.iter().map(|d| d.field.as_deref()).collect();
        assert_eq!(
            fields,
            [
                Some("frames[0].axes.MoveForward"),
                Some("frames[0].axes2.Look"),
                Some("frames[0].presses[0].ticks_behind"),
            ]
        );
    }
}
