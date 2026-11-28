//! A scenario's script as the input of its run (ADR-0162): the actions of the steps resolved
//! against the game's bindings, the frame of every tick, and the input source the runner feeds
//! between two ticks.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ferro_core::{Diagnostic, Tick, suggest};
use ferro_input::{ActionKind, Bindings, InputFrame, InputSource, Press};

use crate::scenario::{EntityPath, ScriptStep};

/// A script whose actions are known to the game's bindings.
#[derive(Debug, Clone)]
pub(crate) struct Script {
    steps: Vec<Step>,
    /// The `Axis2` action that follows the mouse (`Look`), which carries the look motion.
    mouse_action: Option<String>,
}

/// One step of a [`Script`].
#[derive(Debug, Clone)]
struct Step {
    /// Its position in `input.Script`.
    index: usize,
    tick: u64,
    look_at: Option<EntityPath>,
    action: Option<Hold>,
}

/// An action held by a step.
#[derive(Debug, Clone)]
struct Hold {
    name: String,
    /// A `Button` (pressed, held, released); otherwise an `Axis1` at 1.
    button: bool,
    /// The tick of the step, when it goes down.
    from: u64,
    /// The first tick it is no longer held (a `Button` is released then).
    until: u64,
}

impl Hold {
    /// Whether the action is down during `tick`.
    fn holds(&self, tick: u64) -> bool {
        (self.from..self.until).contains(&tick)
    }
}

/// A `look_at` of a step that could not be applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LookProblem {
    /// Its position in `input.Script`.
    pub(crate) index: usize,
    /// Its target.
    pub(crate) target: EntityPath,
    /// Why.
    pub(crate) reason: String,
}

impl Script {
    /// `steps` with their actions resolved against `bindings`, or a diagnostic (field
    /// `input.Script[i].action`) for every action that is not a `Button` or `Axis1` action of
    /// the bindings; `file` names the scenario.
    pub(crate) fn new(
        steps: &[ScriptStep],
        bindings: &Bindings,
        file: &str,
    ) -> Result<Self, Vec<Diagnostic>> {
        let mut problems = Vec::new();
        let mut resolved = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            let action = match &step.action {
                None => None,
                Some(action) => match action_problem(action.as_str(), bindings) {
                    Some(problem) => {
                        problems.push(
                            problem
                                .in_file(file)
                                .field(format!("input.Script[{index}].action")),
                        );
                        None
                    }
                    None => Some(Hold {
                        name: action.as_str().to_owned(),
                        button: bindings.kind(action.as_str()) == Some(ActionKind::Button),
                        from: step.tick,
                        until: step.tick.saturating_add(step.held_ticks()),
                    }),
                },
            };
            resolved.push(Step {
                index,
                tick: step.tick,
                look_at: step.look_at.clone(),
                action,
            });
        }
        if problems.is_empty() {
            Ok(Self {
                steps: resolved,
                mouse_action: bindings.mouse_motion_action().map(str::to_owned),
            })
        } else {
            Err(problems)
        }
    }

    /// The frame of `tick`: the actions held, pressed and released by the steps and, for the
    /// steps of this tick in order, the mouse motion `look` gives for each `look_at` (the
    /// counts from the view at the start of the tick to the target). A press after a `look_at`
    /// of the same tick samples its motion; with several `look_at`, the last one counts.
    pub(crate) fn frame(
        &self,
        tick: u64,
        mut look: impl FnMut(&EntityPath) -> Result<[f32; 2], String>,
    ) -> Result<InputFrame, LookProblem> {
        let mut frame = InputFrame::empty(Tick(tick));
        for hold in self.steps.iter().filter_map(|step| step.action.as_ref()) {
            let held = hold.holds(tick);
            if hold.button {
                if held {
                    frame.held.insert(hold.name.clone());
                }
                if tick == hold.until {
                    frame.released.insert(hold.name.clone());
                }
            } else if held {
                frame.axes.insert(hold.name.clone(), 1.0);
            }
        }
        let mut motion = [0.0_f32; 2];
        for step in self.steps.iter().filter(|step| step.tick == tick) {
            if let Some(target) = &step.look_at {
                motion = look(target).map_err(|reason| LookProblem {
                    index: step.index,
                    target: target.clone(),
                    reason,
                })?;
            }
            if let Some(hold) = step.action.as_ref().filter(|hold| hold.button) {
                frame.presses.push(Press {
                    mouse: motion,
                    ..Press::new(hold.name.as_str())
                });
            }
        }
        frame.mouse = motion;
        if motion != [0.0; 2]
            && let Some(action) = &self.mouse_action
        {
            frame.axes2.insert(action.clone(), motion);
        }
        Ok(frame)
    }
}

/// Why `action` cannot be held by a script step with `bindings`, if it cannot.
fn action_problem(action: &str, bindings: &Bindings) -> Option<Diagnostic> {
    let holdable: Vec<&str> = bindings
        .actions()
        .iter()
        .filter(|declared| matches!(declared.kind, ActionKind::Button | ActionKind::Axis1))
        .map(|declared| declared.name.as_str())
        .collect();
    let expected = if holdable.is_empty() {
        "a Button or Axis1 action of the game's bindings (they declare none)".to_owned()
    } else {
        format!(
            "a Button or Axis1 action of the game's bindings: {}",
            holdable.join(", ")
        )
    };
    let message = match bindings.kind(action) {
        Some(ActionKind::Button | ActionKind::Axis1) => return None,
        Some(kind) => format!(
            "`{action}` is an {kind:?} action: a script presses Button actions and holds Axis1 \
             actions at 1; turn the view with `look_at`"
        ),
        None => {
            let hint = suggest(action, holdable.iter().copied())
                .map(|close| format!("; did you mean `{close}`?"))
                .unwrap_or_default();
            format!("action `{action}` is not in the game's bindings{hint}")
        }
    };
    Some(
        Diagnostic::error(message)
            .expected(expected)
            .found(format!("`{action}`")),
    )
}

/// The frame of the next tick, shared by the runner, which puts it there between two ticks,
/// and the [`FedSource`] the app reads.
#[derive(Debug, Clone, Default)]
pub(crate) struct Feed(Arc<Mutex<Option<InputFrame>>>);

impl Feed {
    /// Makes `frame` the input of its tick.
    pub(crate) fn put(&self, frame: InputFrame) {
        *self.slot() = Some(frame);
    }

    /// The input source of the app, reading this feed.
    pub(crate) fn source(&self) -> FedSource {
        FedSource(self.clone())
    }

    fn slot(&self) -> MutexGuard<'_, Option<InputFrame>> {
        // A panic while the slot is held cannot leave a half-written frame: keep going.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The input source of a scripted scenario: the frame the runner prepared for the tick, or the
/// empty frame if it prepared none for it.
#[derive(Debug)]
pub(crate) struct FedSource(Feed);

impl InputSource for FedSource {
    fn frame(&mut self, tick: Tick) -> InputFrame {
        match self.0.slot().take() {
            Some(frame) if frame.tick == tick => frame,
            _ => InputFrame::empty(tick),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_input::{InputSource, Press};

    use super::{Feed, Script};
    use crate::scenario::{Scenario, ScenarioInput, ScriptStep};

    /// The steps of a script written in RON.
    fn steps(script: &str) -> Vec<ScriptStep> {
        let text = format!("(scene: \"scenes/a.ron\", seed: 1, run_ticks: 100, input: {script})");
        match Scenario::parse(&text, "scenarios/t.ron")
            .expect("valid")
            .input
        {
            ScenarioInput::Script(steps) => steps,
            ScenarioInput::Recording(_) => panic!("a script"),
        }
    }

    fn bindings() -> ferro_input::Bindings {
        ferro_app::engine::default_bindings()
    }

    fn script(text: &str) -> Script {
        Script::new(&steps(text), &bindings(), "scenarios/t.ron").expect("valid actions")
    }

    #[test]
    fn buttons_are_pressed_held_and_released_and_axes_held_at_one() {
        let script = script(
            "Script([(tick: 2, action: Fire), (tick: 3, action: Walk, hold_ticks: 3), \
             (tick: 3, action: MoveForward, hold_ticks: 2), (tick: 6, action: Walk)])",
        );
        let frame = |tick| script.frame(tick, |_| Ok([0.0; 2])).expect("no look_at");
        assert_eq!(frame(1), ferro_input::InputFrame::empty(Tick(1)));
        let fire = frame(2);
        assert_eq!(fire.presses, [Press::new("Fire")]);
        assert!(fire.is_held("Fire") && fire.released.is_empty());
        let next = frame(3);
        assert!(next.is_released("Fire") && !next.is_held("Fire"));
        assert!(next.is_pressed("Walk") && next.is_held("Walk"));
        assert_eq!(next.axis("MoveForward"), 1.0);
        assert_eq!(frame(4).axis("MoveForward"), 1.0);
        assert_eq!(frame(5).axis("MoveForward"), 0.0, "two ticks");
        assert!(frame(5).is_held("Walk") && frame(5).presses.is_empty());
        // Released by the first step and pressed again by the second in the same tick.
        let again = frame(6);
        assert!(again.is_released("Walk") && again.is_pressed("Walk") && again.is_held("Walk"));
        assert!(frame(7).is_released("Walk") && !frame(7).is_held("Walk"));
    }

    #[test]
    fn a_press_after_a_look_at_samples_its_motion() {
        let script = script(
            "Script([(tick: 4, look_at: \"bot_1/head\", action: Fire), \
             (tick: 4, action: Jump), (tick: 5, look_at: \"bot_2\"), (tick: 5, look_at: \"bot_1\")])",
        );
        let mut asked = Vec::new();
        let mut look = |target: &crate::scenario::EntityPath| {
            asked.push(target.to_string());
            Ok(if target.as_str() == "bot_1" {
                [1.0, 2.0]
            } else {
                [-30.5, 4.25]
            })
        };
        let shot = script.frame(4, &mut look).expect("aimed");
        assert_eq!(shot.mouse, [-30.5, 4.25]);
        assert_eq!(
            shot.axis2("Look").to_array(),
            [-30.5, 4.25],
            "Look follows the mouse"
        );
        let samples: Vec<(&str, [f32; 2])> = shot
            .presses
            .iter()
            .map(|press| (press.action.as_str(), press.mouse))
            .collect();
        assert_eq!(samples, [("Fire", [-30.5, 4.25]), ("Jump", [-30.5, 4.25])]);
        let last = script.frame(5, &mut look).expect("aimed");
        assert_eq!(
            last.mouse,
            [1.0, 2.0],
            "the last look_at of the tick counts"
        );
        assert_eq!(asked, ["bot_1/head", "bot_2", "bot_1"]);
        let problem = script
            .frame(4, |_| Err("gone".to_owned()))
            .expect_err("no target");
        assert_eq!((problem.index, problem.reason.as_str()), (0, "gone"));
        assert_eq!(problem.target.as_str(), "bot_1/head");
    }

    #[test]
    fn actions_must_be_buttons_or_axes_of_the_bindings() {
        let problems = Script::new(
            &steps("Script([(tick: 0, action: Fier), (tick: 1, action: Look), (tick: 2, action: Jump)])"),
            &bindings(),
            "scenarios/t.ron",
        )
        .expect_err("two problems");
        let fields: Vec<&str> = problems.iter().filter_map(|d| d.field.as_deref()).collect();
        assert_eq!(fields, ["input.Script[0].action", "input.Script[1].action"]);
        assert_eq!(
            problems[0].message,
            "action `Fier` is not in the game's bindings; did you mean `Fire`?"
        );
        assert!(
            problems[0]
                .expected
                .as_deref()
                .is_some_and(|e| e.ends_with("Crouch, Fire, Jump, MoveForward, MoveRight, Walk")),
            "{problems:?}"
        );
        assert!(
            problems[1].message.starts_with("`Look` is an Axis2 action"),
            "{}",
            problems[1].message
        );
        assert_eq!(problems[1].file.as_deref(), Some("scenarios/t.ron"));
    }

    #[test]
    fn the_source_gives_the_frame_of_its_tick_once() {
        let feed = Feed::default();
        let mut source = feed.source();
        let mut frame = ferro_input::InputFrame::empty(Tick(3));
        frame.held.insert("Walk".to_owned());
        feed.put(frame.clone());
        assert_eq!(source.frame(Tick(3)), frame);
        assert_eq!(
            source.frame(Tick(4)),
            ferro_input::InputFrame::empty(Tick(4))
        );
        feed.put(frame);
        assert_eq!(
            source.frame(Tick(5)),
            ferro_input::InputFrame::empty(Tick(5)),
            "a frame of another tick is not used"
        );
    }
}
