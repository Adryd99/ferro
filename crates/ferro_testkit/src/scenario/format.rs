//! The scenario file format (design §9, ADR-0072), its parsing and its validation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ferro_core::{AssetPath, Diagnostic};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::names::{ActionName, EntityPath};
use crate::expr::Expr;

/// A gameplay test: load a scene, feed input, run, check expectations, take screenshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// Scene to load, relative to the content folder.
    pub scene: AssetPath,
    /// Seed of the world RNG.
    pub seed: u64,
    /// Scripted input or a recording (default: no input).
    #[serde(default)]
    pub input: ScenarioInput,
    /// Number of ticks to simulate: ticks `0..run_ticks`.
    pub run_ticks: u64,
    /// What must hold after the run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expect: Vec<Expectation>,
    /// Ticks at the end of which a screenshot is taken.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shots: Vec<u64>,
    /// Camera entity of the screenshots (default: the scene's primary camera, else the first
    /// one; ADR-0200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot_camera: Option<String>,
    /// Width and height of the screenshots in pixels (default: 960 x 540, the golden size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot_size: Option<(u32, u32)>,
}

/// Size of the screenshots of a scenario without `shot_size`: the size of the golden images.
pub const DEFAULT_SHOT_SIZE: (u32, u32) = (960, 540);

/// The largest side of a screenshot: the 2D texture limit of the renderer's device, which asks
/// for WebGPU's default limits (ADR-0023).
pub fn max_shot_side() -> u32 {
    ferro_render::wgpu::Limits::default().max_texture_dimension_2d
}

/// Where the input of a scenario comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum ScenarioInput {
    /// Steps written in the scenario.
    Script(Vec<ScriptStep>),
    /// A recorded session (`recordings/*.input.ron`, design §8).
    Recording(AssetPath),
}

impl Default for ScenarioInput {
    fn default() -> Self {
        Self::Script(Vec::new())
    }
}

/// One scripted input: aim at a target and/or press an action at a tick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScriptStep {
    /// Tick whose `Input` phase receives the step.
    pub tick: u64,
    /// Turn the view to this entity (or `entity/part`) at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_at: Option<EntityPath>,
    /// Press this action (after `look_at`, when both are given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionName>,
    /// Ticks the action stays pressed, from `tick` (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_ticks: Option<u64>,
}

impl ScriptStep {
    /// Ticks the action stays pressed.
    pub fn held_ticks(&self) -> u64 {
        self.hold_ticks.unwrap_or(1)
    }
}

/// Something that must hold after the run (ticks are states at the end of a tick).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum Expectation {
    /// `check` holds for the components of `entity` in the state at `tick`.
    At {
        /// Tick of the state.
        tick: u64,
        /// Entity name.
        entity: String,
        /// Assertion over the entity's components (ADR-0071).
        check: Expr,
    },
    /// At least one event of `kind` was emitted, optionally filtered.
    Event {
        /// Event kind (`Kill`, `Damage`, `SoundPlayed`, ...).
        kind: String,
        /// Entity that caused it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// Entity it concerns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity: Option<String>,
        /// Inclusive tick window (default: the whole run).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within_ticks: Option<(u64, u64)>,
    },
    /// The run logged no errors.
    NoErrors,
}

impl fmt::Display for Expectation {
    /// The expectation as written in RON, on one line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At {
                tick,
                entity,
                check,
            } => write!(
                f,
                "At(tick: {tick}, entity: {entity:?}, check: {:?})",
                check.source()
            ),
            Self::Event {
                kind,
                by,
                entity,
                within_ticks,
            } => {
                write!(f, "Event(kind: {kind:?}")?;
                if let Some(by) = by {
                    write!(f, ", by: {by:?}")?;
                }
                if let Some(entity) = entity {
                    write!(f, ", entity: {entity:?}")?;
                }
                if let Some((first, last)) = within_ticks {
                    write!(f, ", within_ticks: ({first}, {last})")?;
                }
                f.write_str(")")
            }
            Self::NoErrors => f.write_str("NoErrors"),
        }
    }
}

impl Scenario {
    /// Parses a scenario file; `file` is used in the diagnostic. An invalid `check` is
    /// reported with its field (`expect[i].check`), what was expected and what was found.
    pub fn parse(text: &str, file: &str) -> Result<Self, Diagnostic> {
        ferro_core::from_ron(text, file)
            .map_err(|diagnostic| super::check_error::locate(diagnostic, text, file))
    }

    /// Checks what the format cannot express (tick ranges, step order, empty names, an action
    /// held by two steps at once); the result is empty for a valid scenario.
    pub fn validate(&self, file: &str) -> Vec<Diagnostic> {
        let mut check = Checker {
            file,
            run_ticks: self.run_ticks,
            diagnostics: Vec::new(),
        };
        if self.run_ticks == 0 {
            check.error(
                "run_ticks",
                "at least 1 tick",
                "0".to_owned(),
                "nothing would run",
            );
        }
        if let ScenarioInput::Script(steps) = &self.input {
            check.script(steps);
        }
        for (i, expectation) in self.expect.iter().enumerate() {
            check.expectation(i, expectation);
        }
        let mut seen = BTreeSet::new();
        for (i, &tick) in self.shots.iter().enumerate() {
            let field = format!("shots[{i}]");
            check.tick_in_run(&field, tick);
            if !seen.insert(tick) {
                check.diagnostics.push(
                    Diagnostic::warning(format!("screenshot at tick {tick} is listed twice"))
                        .in_file(file)
                        .field(field),
                );
            }
        }
        check.screenshots(self);
        check.diagnostics
    }

    /// Width and height of the screenshots: `shot_size`, or [`DEFAULT_SHOT_SIZE`].
    pub fn shot_size(&self) -> (u32, u32) {
        self.shot_size.unwrap_or(DEFAULT_SHOT_SIZE)
    }

    /// Ticks whose state the runner must snapshot for [`super::evaluate`] (the `At` ticks).
    pub fn snapshot_ticks(&self) -> BTreeSet<u64> {
        self.expect
            .iter()
            .filter_map(|e| match e {
                Expectation::At { tick, .. } => Some(*tick),
                _ => None,
            })
            .collect()
    }

    /// Ticks at the end of which the runner takes a screenshot.
    pub fn shot_ticks(&self) -> BTreeSet<u64> {
        self.shots.iter().copied().collect()
    }
}

/// Collects validation diagnostics.
struct Checker<'a> {
    file: &'a str,
    run_ticks: u64,
    diagnostics: Vec<Diagnostic>,
}

impl Checker<'_> {
    fn error(&mut self, field: &str, expected: &str, found: String, message: &str) {
        self.diagnostics.push(
            Diagnostic::error(message)
                .in_file(self.file)
                .field(field)
                .expected(expected)
                .found(found),
        );
    }

    fn tick_in_run(&mut self, field: &str, tick: u64) {
        if tick >= self.run_ticks {
            let expected = format!("a tick below run_ticks ({})", self.run_ticks);
            self.error(
                field,
                &expected,
                tick.to_string(),
                "tick is outside the run (ticks count from 0)",
            );
        }
    }

    fn script(&mut self, steps: &[ScriptStep]) {
        let mut previous = None;
        // The step that holds each action, with the first tick it is free again.
        let mut holding: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
        for (i, step) in steps.iter().enumerate() {
            if let Some(action) = &step.action {
                let until = step.tick.saturating_add(step.held_ticks());
                if let Some((held_by, free)) = holding.insert(action.as_str(), (i, until))
                    && step.tick < free
                {
                    self.error(
                        &format!("input.Script[{i}].tick"),
                        &format!(
                            "a tick >= {free} (`{action}` is held by input.Script[{held_by}] \
                             until then)"
                        ),
                        step.tick.to_string(),
                        "the action is pressed again while another step holds it",
                    );
                }
            }
            let field = format!("input.Script[{i}]");
            self.tick_in_run(&format!("{field}.tick"), step.tick);
            if let Some(previous) = previous.filter(|p| step.tick < *p) {
                self.error(
                    &format!("{field}.tick"),
                    &format!("a tick >= {previous} (steps are in tick order)"),
                    step.tick.to_string(),
                    "script step is out of order",
                );
            }
            previous = Some(step.tick);
            if step.look_at.is_none() && step.action.is_none() {
                self.error(
                    &field,
                    "`look_at`, `action` or both",
                    "neither".to_owned(),
                    "script step does nothing",
                );
            }
            match (step.hold_ticks, &step.action) {
                (Some(0), _) => self.error(
                    &format!("{field}.hold_ticks"),
                    "at least 1",
                    "0".to_owned(),
                    "an action is held for at least one tick",
                ),
                (Some(_), None) => self.error(
                    &format!("{field}.hold_ticks"),
                    "an `action` to hold",
                    "no action".to_owned(),
                    "`hold_ticks` without `action`",
                ),
                (Some(hold), Some(action)) if step.tick.saturating_add(hold) > self.run_ticks => {
                    self.diagnostics.push(
                        Diagnostic::warning(format!(
                            "`{action}` is held past the end of the run ({} ticks)",
                            self.run_ticks
                        ))
                        .in_file(self.file)
                        .field(format!("{field}.hold_ticks")),
                    );
                }
                _ => {}
            }
        }
    }

    /// `shot_camera` and `shot_size` (ADR-0200): a name, sides the renderer accepts, and
    /// screenshots to apply them to.
    fn screenshots(&mut self, scenario: &Scenario) {
        let file = self.file;
        let unused = |field: &str| {
            Diagnostic::warning(format!(
                "`{field}` is set but `shots` is empty: no screenshot is taken"
            ))
            .in_file(file)
            .field(field)
        };
        if let Some(camera) = &scenario.shot_camera {
            if camera.is_empty() {
                self.error(
                    "shot_camera",
                    "the name of a camera entity",
                    "\"\"".to_owned(),
                    "empty camera name",
                );
            } else if scenario.shots.is_empty() {
                self.diagnostics.push(unused("shot_camera"));
            }
        }
        if let Some((width, height)) = scenario.shot_size {
            let max = max_shot_side();
            if !(1..=max).contains(&width) || !(1..=max).contains(&height) {
                self.error(
                    "shot_size",
                    &format!("a width and a height from 1 to {max} pixels"),
                    format!("({width}, {height})"),
                    "screenshot size out of range",
                );
            } else if scenario.shots.is_empty() {
                self.diagnostics.push(unused("shot_size"));
            }
        }
    }

    fn expectation(&mut self, i: usize, expectation: &Expectation) {
        let field = format!("expect[{i}]");
        match expectation {
            Expectation::At { tick, entity, .. } => {
                self.tick_in_run(&format!("{field}.tick"), *tick);
                if entity.is_empty() {
                    self.error(
                        &format!("{field}.entity"),
                        "an entity name",
                        "\"\"".to_owned(),
                        "empty entity name",
                    );
                }
            }
            Expectation::Event {
                kind, within_ticks, ..
            } => {
                if kind.is_empty() {
                    self.error(
                        &format!("{field}.kind"),
                        "an event kind such as \"Kill\"",
                        "\"\"".to_owned(),
                        "empty event kind",
                    );
                }
                if let Some((first, last)) = *within_ticks {
                    let window = format!("{field}.within_ticks");
                    if first > last {
                        self.error(
                            &window,
                            "(first, last) with first <= last",
                            format!("({first}, {last})"),
                            "empty tick window",
                        );
                    }
                    self.tick_in_run(&window, last);
                }
            }
            Expectation::NoErrors => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Severity;

    use super::{Scenario, ScenarioInput};

    const FILE: &str = "scenarios/test.ron";

    fn parse(text: &str) -> Scenario {
        Scenario::parse(text, FILE).expect("valid scenario")
    }

    /// `(field, expected)` of every error, in order.
    fn errors(text: &str) -> Vec<(String, String)> {
        parse(text)
            .validate(FILE)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| (d.field.unwrap_or_default(), d.expected.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn minimal_scenarios_and_recordings() {
        let s = parse("Scenario(scene: \"scenes/a.ron\", seed: 1, run_ticks: 5)");
        assert_eq!(s.input, ScenarioInput::Script(Vec::new()));
        assert!(s.expect.is_empty() && s.shots.is_empty());
        assert!(s.validate(FILE).is_empty());
        let r = parse(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 5, \
             input: Recording(\"recordings/peek.input.ron\"))",
        );
        let ScenarioInput::Recording(path) = &r.input else {
            panic!("expected a recording");
        };
        assert_eq!(path.path(), "recordings/peek.input.ron");
        let held = parse(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 100, \
             input: Script([(tick: 0, action: MoveForward, hold_ticks: 50), \
             (tick: 0, look_at: \"bot_1\", action: Fire)]))",
        );
        assert!(held.validate(FILE).is_empty());
    }

    #[test]
    fn parse_errors_name_the_file_line_and_field() {
        let err = Scenario::parse(
            "Scenario(\n  scene: \"scenes/a.ron\",\n  seed: 1,\n  run_tick: 5,\n)",
            FILE,
        )
        .expect_err("typo");
        assert_eq!(err.file.as_deref(), Some(FILE));
        assert_eq!(err.line, Some(4));
        assert_eq!(err.found.as_deref(), Some("`run_tick`"));
        let err = Scenario::parse(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 5, \
             expect: [At(tick: 1, entity: \"a\", check: \"Health.current = 0\")])",
            FILE,
        )
        .expect_err("bad check");
        assert_eq!(
            err.message,
            "invalid check `Health.current = 0` at column 16 of the check"
        );
        assert_eq!(err.field.as_deref(), Some("expect[0].check"));
        assert_eq!(
            err.expected.as_deref(),
            Some("`==` (a single `=` is not an operator)")
        );
        assert_eq!(err.found.as_deref(), Some("`=`"));
        assert!(Scenario::parse("(scene: \"../a.ron\", seed: 1, run_ticks: 5)", FILE).is_err());
        assert!(
            Scenario::parse(
                "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 5, \
                 input: Script([(tick: 0, actoin: Fire)]))",
                FILE
            )
            .is_err()
        );
    }

    #[test]
    fn validation_reports_every_problem_with_its_field() {
        let found = errors(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 20, \
             input: Script([ \
                 (tick: 5, action: Fire), \
                 (tick: 3, look_at: \"bot_1\"), \
                 (tick: 4), \
                 (tick: 25, action: Jump, hold_ticks: 0), \
                 (tick: 6, look_at: \"bot_1\", hold_ticks: 2), \
             ]), \
             expect: [ \
                 At(tick: 20, entity: \"\", check: \"A.b == 1\"), \
                 Event(kind: \"\", within_ticks: (9, 3)), \
                 Event(kind: \"Kill\", within_ticks: (1, 30)), \
             ], \
             shots: [19, 20])",
        );
        let fields: Vec<&str> = found.iter().map(|(field, _)| field.as_str()).collect();
        assert_eq!(
            fields,
            [
                "input.Script[1].tick",
                "input.Script[2]",
                "input.Script[3].tick",
                "input.Script[3].hold_ticks",
                "input.Script[4].tick",
                "input.Script[4].hold_ticks",
                "expect[0].tick",
                "expect[0].entity",
                "expect[1].kind",
                "expect[1].within_ticks",
                "expect[2].within_ticks",
                "shots[1]",
            ]
        );
        assert_eq!(found[0].1, "a tick >= 5 (steps are in tick order)");
        assert_eq!(found[2].1, "a tick below run_ticks (20)");
        let none = errors("(scene: \"scenes/a.ron\", seed: 1, run_ticks: 0)");
        assert_eq!(
            none,
            [("run_ticks".to_owned(), "at least 1 tick".to_owned())]
        );
    }

    #[test]
    fn an_action_is_held_by_one_step_at_a_time() {
        let found = errors(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 100, \
             input: Script([ \
                 (tick: 0, action: MoveForward, hold_ticks: 50), \
                 (tick: 10, action: Fire), \
                 (tick: 11, action: Fire), \
                 (tick: 20, action: MoveForward, hold_ticks: 5), \
                 (tick: 50, action: MoveForward), \
             ]))",
        );
        assert_eq!(
            found,
            [(
                "input.Script[3].tick".to_owned(),
                "a tick >= 50 (`MoveForward` is held by input.Script[0] until then)".to_owned()
            )],
            "a press right after the release is fine"
        );
    }

    #[test]
    fn suspicious_but_valid_input_gives_warnings() {
        let diagnostics = parse(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 10, \
             input: Script([(tick: 8, action: MoveForward, hold_ticks: 5)]), shots: [3, 3])",
        )
        .validate(FILE);
        assert_eq!(diagnostics.len(), 2);
        assert!(diagnostics.iter().all(|d| d.severity == Severity::Warning));
        assert_eq!(
            diagnostics[0].message,
            "`MoveForward` is held past the end of the run (10 ticks)"
        );
        assert_eq!(diagnostics[1].field.as_deref(), Some("shots[1]"));
    }

    #[test]
    fn screenshots_have_a_camera_and_a_size() {
        let plain = parse("(scene: \"scenes/a.ron\", seed: 1, run_ticks: 10, shots: [3])");
        assert_eq!(
            (plain.shot_camera.as_deref(), plain.shot_size()),
            (None, (960, 540))
        );
        let chosen = parse(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 10, shots: [3], \
             shot_camera: \"player/eye\", shot_size: (320, 180))",
        );
        assert_eq!(chosen.shot_camera.as_deref(), Some("player/eye"));
        assert_eq!(chosen.shot_size(), (320, 180));
        assert!(chosen.validate(FILE).is_empty());
        let json = serde_json::to_value(&chosen).expect("json");
        assert_eq!(json["shot_size"], serde_json::json!([320, 180]));
        assert!(
            serde_json::to_value(&plain)
                .expect("json")
                .get("shot_camera")
                .is_none()
        );

        let found = errors(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 10, shots: [3], \
             shot_camera: \"\", shot_size: (0, 9000))",
        );
        assert_eq!(
            found,
            [
                (
                    "shot_camera".to_owned(),
                    "the name of a camera entity".to_owned()
                ),
                (
                    "shot_size".to_owned(),
                    format!(
                        "a width and a height from 1 to {} pixels",
                        super::max_shot_side()
                    )
                ),
            ]
        );
        let unused = parse(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 10, shot_camera: \"cam\", \
             shot_size: (64, 64))",
        )
        .validate(FILE);
        let warnings: Vec<(Severity, Option<&str>)> = unused
            .iter()
            .map(|d| (d.severity, d.field.as_deref()))
            .collect();
        assert_eq!(
            warnings,
            [
                (Severity::Warning, Some("shot_camera")),
                (Severity::Warning, Some("shot_size"))
            ]
        );
        assert_eq!(
            unused[0].message,
            "`shot_camera` is set but `shots` is empty: no screenshot is taken"
        );
        assert_eq!(super::max_shot_side(), 8192, "WebGPU's default limit");
    }
}
