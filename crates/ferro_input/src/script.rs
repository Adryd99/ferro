//! Scripted input for tests and bots, in the recording format (ADR-0051).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::math::Vec2;
use ferro_core::{Diagnostic, Tick, TickRate};

use crate::bindings::{ActionKind, Bindings};
use crate::frame::{InputFrame, Press, Shown};
use crate::recording::{InputRecorder, InputRecording};
use crate::view::LookSettings;

/// Name of the action [`ScriptedInput::fire`] clicks: the shot of ADR-0009.
pub const FIRE: &str = "Fire";

/// Builds an [`InputRecording`] from operations at given ticks: what a test or a bot does in
/// place of a player.
///
/// The operations of one tick apply in order of their time `at` within the tick, then in call
/// order, with the semantics of the live accumulator: a press records the mouse motion of the
/// tick before it, and the `Axis2` action bound to `MouseMotion` (such as `Look`) receives the
/// mouse motion of the tick. Presses take what the screen showed as a [`Shown`] or, for the
/// usual case of the previous tick on screen, a bare alpha: `.fire(12, 0.375, 0.4)`.
/// [`ScriptedInput::build`] checks everything against the bindings.
#[derive(Debug, Clone)]
#[must_use]
pub struct ScriptedInput {
    tick_rate: TickRate,
    look: LookSettings,
    length: Option<u64>,
    ops: Vec<Op>,
}

#[derive(Debug, Clone)]
struct Op {
    tick: u64,
    at: f32,
    kind: OpKind,
}

#[derive(Debug, Clone)]
enum OpKind {
    Press { action: String, shown: Shown },
    Release { action: String },
    Click { action: String, shown: Shown },
    Mouse([f32; 2]),
    Axis { action: String, value: f32 },
}

impl OpKind {
    /// The action the operation refers to, with the kind it must have.
    fn target(&self) -> Option<(&str, ActionKind)> {
        match self {
            Self::Press { action, .. } | Self::Release { action } | Self::Click { action, .. } => {
                Some((action, ActionKind::Button))
            }
            Self::Axis { action, .. } => Some((action, ActionKind::Axis1)),
            Self::Mouse(_) => None,
        }
    }

    /// Short description for diagnostics: `press of `Fire``.
    fn describe(&self) -> String {
        match self {
            Self::Press { action, .. } => format!("press of `{action}`"),
            Self::Release { action } => format!("release of `{action}`"),
            Self::Click { action, .. } => format!("click of `{action}`"),
            Self::Mouse(_) => "mouse motion".to_owned(),
            Self::Axis { action, .. } => format!("value of `{action}`"),
        }
    }
}

impl ScriptedInput {
    /// An empty script for a session at `tick_rate` whose mouse counts turn the view with
    /// `look` (written in the recording's header).
    pub fn new(tick_rate: TickRate, look: LookSettings) -> Self {
        Self {
            tick_rate,
            look,
            length: None,
            ops: Vec::new(),
        }
    }

    fn push(mut self, tick: u64, at: f32, kind: OpKind) -> Self {
        self.ops.push(Op { tick, at, kind });
        self
    }

    /// Presses the `Button` action `action` at the start of `tick` (it stays held).
    pub fn press(self, tick: u64, action: &str) -> Self {
        self.press_at(tick, action, 0.0, Shown::default())
    }

    /// Presses `action` at fraction `at` of `tick`, while the screen showed `shown` (a bare
    /// alpha: the previous tick interpolated with it).
    pub fn press_at(self, tick: u64, action: &str, at: f32, shown: impl Into<Shown>) -> Self {
        let action = action.to_owned();
        let shown = shown.into();
        self.push(tick, at, OpKind::Press { action, shown })
    }

    /// Releases the held `Button` action `action` at the start of `tick`.
    pub fn release(self, tick: u64, action: &str) -> Self {
        let action = action.to_owned();
        self.push(tick, 0.0, OpKind::Release { action })
    }

    /// Presses and releases `action` inside `tick`, at fraction `at`, while the screen showed
    /// `shown` (a bare alpha: the previous tick interpolated with it).
    pub fn click(self, tick: u64, action: &str, at: f32, shown: impl Into<Shown>) -> Self {
        let action = action.to_owned();
        let shown = shown.into();
        self.push(tick, at, OpKind::Click { action, shown })
    }

    /// Clicks [`FIRE`] at fraction `at` of `tick` while the screen showed `shown`: one shot
    /// with its sub-tick sample (the mouse part is the motion scripted earlier in the same
    /// tick). `.fire(12, 0.375, 0.4)` shoots with tick 11 shown at alpha 0.4;
    /// `.fire(13, 0.05, Shown::new(2, 0.8))` with the same frame still on screen a tick later.
    pub fn fire(self, tick: u64, at: f32, shown: impl Into<Shown>) -> Self {
        self.click(tick, FIRE, at, shown)
    }

    /// Moves the mouse by (`dx`, `dy`) counts at the start of `tick`.
    pub fn mouse(self, tick: u64, dx: f32, dy: f32) -> Self {
        self.mouse_at(tick, 0.0, dx, dy)
    }

    /// Moves the mouse at fraction `at` of `tick`, so it can come before or after a click.
    pub fn mouse_at(self, tick: u64, at: f32, dx: f32, dy: f32) -> Self {
        self.push(tick, at, OpKind::Mouse([dx, dy]))
    }

    /// Sets the `Axis1` action `action` to `value` (in [-1, 1]) from `tick` on.
    pub fn axis(self, tick: u64, action: &str, value: f32) -> Self {
        let action = action.to_owned();
        self.push(tick, 0.0, OpKind::Axis { action, value })
    }

    /// Makes the session `ticks` long; by default it ends one tick after the last operation.
    pub fn length(mut self, ticks: u64) -> Self {
        self.length = Some(ticks);
        self
    }

    /// The scripted session as a recording made with `bindings`, or every problem found.
    pub fn build(&self, bindings: &Bindings) -> Result<InputRecording, Vec<Diagnostic>> {
        let length = self
            .length
            .unwrap_or_else(|| self.ops.iter().map(|op| op.tick + 1).max().unwrap_or(0));
        let mut problems = Vec::new();
        for (i, op) in self.ops.iter().enumerate() {
            if let Some(problem) = check_op(op, bindings, length) {
                problems.push(script_error(i, op, &problem));
            }
        }
        if !problems.is_empty() {
            return Err(problems);
        }

        let mut order: Vec<usize> = (0..self.ops.len()).collect();
        order.sort_by(|&a, &b| {
            let (a_op, b_op) = (&self.ops[a], &self.ops[b]);
            a_op.tick
                .cmp(&b_op.tick)
                .then(a_op.at.total_cmp(&b_op.at))
                .then(a.cmp(&b))
        });
        let mouse_action = bindings.mouse_motion_action();

        let mut recorder = InputRecorder::new(self.tick_rate, bindings, self.look);
        let mut held: BTreeSet<String> = BTreeSet::new();
        let mut axes: BTreeMap<String, f32> = BTreeMap::new();
        let mut next = order.iter().peekable();
        for tick in 0..length {
            let mut presses = Vec::new();
            let mut released = BTreeSet::new();
            let mut mouse = Vec2::ZERO;
            while let Some(&&i) = next.peek() {
                let op = &self.ops[i];
                if op.tick != tick {
                    break;
                }
                next.next();
                let press = |action: &str, shown: Shown| Press {
                    action: action.to_owned(),
                    at: op.at,
                    mouse: mouse.to_array(),
                    ticks_behind: shown.ticks_behind,
                    alpha: shown.alpha,
                };
                match &op.kind {
                    OpKind::Press { action, shown } => {
                        if held.contains(action) {
                            problems.push(script_error(i, op, "the action is already held"));
                        } else {
                            presses.push(press(action, *shown));
                            held.insert(action.clone());
                        }
                    }
                    OpKind::Release { action } => {
                        if held.remove(action) {
                            released.insert(action.clone());
                        } else {
                            problems.push(script_error(i, op, "the action is not held"));
                        }
                    }
                    OpKind::Click { action, shown } => {
                        if held.contains(action) {
                            problems.push(script_error(i, op, "the action is already held"));
                        } else {
                            presses.push(press(action, *shown));
                            released.insert(action.clone());
                        }
                    }
                    OpKind::Mouse(delta) => mouse += Vec2::from(*delta),
                    OpKind::Axis { action, value } => {
                        if *value == 0.0 {
                            axes.remove(action);
                        } else {
                            axes.insert(action.clone(), *value);
                        }
                    }
                }
            }
            let axes2 = match mouse_action {
                Some(action) if mouse != Vec2::ZERO => {
                    BTreeMap::from([(action.to_owned(), mouse.to_array())])
                }
                _ => BTreeMap::new(),
            };
            let frame = InputFrame {
                tick: Tick(tick),
                presses,
                released,
                held: held.clone(),
                axes: axes.clone(),
                axes2,
                mouse: mouse.to_array(),
            };
            recorder
                .record(&frame)
                .map_err(|err| vec![Diagnostic::error(err.to_string())])?;
        }
        if problems.is_empty() {
            Ok(recorder.finish())
        } else {
            Err(problems)
        }
    }
}

/// What is wrong with one operation on its own, if anything.
fn check_op(op: &Op, bindings: &Bindings, length: u64) -> Option<String> {
    if op.tick >= length {
        return Some(format!(
            "tick {} is past the end of the session ({length} ticks)",
            op.tick
        ));
    }
    if !(op.at.is_finite() && (0.0..=1.0).contains(&op.at)) {
        return Some(format!(
            "`at` must be a fraction of the tick in [0, 1], found {:?}",
            op.at
        ));
    }
    match &op.kind {
        OpKind::Press { shown, .. } | OpKind::Click { shown, .. }
            if !(0.0..=1.0).contains(&shown.alpha) =>
        {
            return Some(format!(
                "`alpha` must be in [0, 1], found {:?}",
                shown.alpha
            ));
        }
        OpKind::Press { shown, .. } | OpKind::Click { shown, .. }
            if shown.ticks_behind == 0
                || u64::from(shown.ticks_behind) > op.tick.saturating_add(1) =>
        {
            return Some(format!(
                "`ticks_behind` must be between 1 (the previous tick on screen) and {} (the \
                 world before tick 0), found {}",
                op.tick.saturating_add(1),
                shown.ticks_behind
            ));
        }
        OpKind::Mouse(delta) if !delta.iter().all(|v| v.is_finite()) => {
            return Some(format!("mouse motion must be finite, found {delta:?}"));
        }
        OpKind::Axis { value, .. } if !(-1.0..=1.0).contains(value) => {
            return Some(format!(
                "an Axis1 value must be in [-1, 1], found {value:?}"
            ));
        }
        _ => {}
    }
    let (action, kind) = op.kind.target()?;
    match bindings.kind(action) {
        None => Some(format!("action `{action}` is not in the bindings")),
        Some(actual) if actual != kind => Some(format!(
            "`{action}` is declared {actual:?}, but this operation needs a {kind:?} action"
        )),
        Some(_) => None,
    }
}

fn script_error(i: usize, op: &Op, problem: &str) -> Diagnostic {
    Diagnostic::error(format!(
        "scripted {} at tick {}: {problem}",
        op.kind.describe(),
        op.tick
    ))
    .field(format!("script[{i}]"))
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec2;
    use ferro_core::{Tick, TickRate};

    use super::ScriptedInput;
    use crate::accumulator::InputAccumulator;
    use crate::device::MouseButton;
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::{Press, Shown};
    use crate::key::Key;
    use crate::recording::InputRecorder;

    fn script() -> ScriptedInput {
        ScriptedInput::new(TickRate::DEFAULT, fixtures::look())
    }

    #[test]
    fn builds_sparse_frames() {
        let recording = script()
            .press(1, "Walk")
            .axis(1, "MoveForward", 1.0)
            .mouse(3, 4.0, -2.0)
            .release(5, "Walk")
            .axis(6, "MoveForward", 0.0)
            .build(&fixtures::bindings())
            .expect("valid");
        assert_eq!(recording.ticks, 7);
        assert_eq!(recording.bindings_hash, fixtures::bindings().hash());
        assert_eq!(recording.mouse_motion_action.as_deref(), Some("Look"));
        assert_eq!(recording.look, fixtures::look());
        let ticks: Vec<u64> = recording.frames.iter().map(|f| f.tick.0).collect();
        assert_eq!(ticks, [1, 3, 5, 6], "tick 4 is idle: Look lasted one tick");
        let look = &recording.frames[1];
        assert_eq!(look.mouse, [4.0, -2.0]);
        assert_eq!(
            look.axes2["Look"],
            [4.0, -2.0],
            "Look is bound to MouseMotion"
        );
        assert!(look.is_held("Walk") && look.axis("MoveForward") == 1.0);
        let idle = recording.frame(Tick(4)).expect("inside");
        assert_eq!(idle.axis2("Look"), Vec2::ZERO, "Look back to zero");
        assert!(idle.is_held("Walk") && idle.axis("MoveForward") == 1.0);
        assert!(recording.frames[2].is_released("Walk"));
        assert!(recording.frames[3].axes.is_empty());
    }

    #[test]
    fn a_shot_samples_the_motion_before_it() {
        let recording = script()
            .mouse_at(2, 0.75, 1.0, 0.0)
            .fire(2, 0.5, 0.25)
            .mouse_at(2, 0.25, 3.0, 1.0)
            .fire(3, 0.1, Shown::new(2, 0.25))
            .build(&fixtures::bindings())
            .expect("valid");
        let frame = &recording.frames[0];
        assert_eq!(
            frame.presses,
            [Press {
                action: "Fire".into(),
                at: 0.5,
                mouse: [3.0, 1.0],
                ticks_behind: 1,
                alpha: 0.25,
            }]
        );
        assert_eq!(frame.mouse, [4.0, 1.0]);
        assert!(frame.is_released("Fire") && !frame.is_held("Fire"));
        let late = &recording.frames[1].presses[0];
        assert_eq!(late.shown(), Shown::new(2, 0.25));
        assert_eq!(late.shown_tick(Tick(3)), Some(Tick(1)));
    }

    #[test]
    fn matches_the_live_accumulator() {
        let bindings = fixtures::bindings();
        let script = script()
            .axis(0, "MoveForward", 1.0)
            .mouse_at(1, 0.2, 3.0, -1.0)
            .fire(1, 0.5, 0.25)
            .mouse_at(1, 0.7, 2.0, 0.0)
            .press_at(2, "Crouch", 0.4, 0.75)
            .click(3, "Jump", 0.1, Shown::new(2, 0.75))
            .release(4, "Crouch")
            .axis(4, "MoveForward", 0.0)
            .length(6)
            .build(&bindings)
            .expect("valid");

        let mut live = InputAccumulator::new(bindings.clone());
        let mut recorder = InputRecorder::new(TickRate::DEFAULT, &bindings, fixtures::look());
        let events: [&[RawEvent]; 6] = [
            &[RawEvent::new(0.1, RawInput::key_down(Key::KeyW))],
            &[
                RawEvent::new(0.2, RawInput::motion(3.0, -1.0)),
                RawEvent::new(0.5, RawInput::mouse_down(MouseButton::Left)),
                RawEvent::new(0.7, RawInput::motion(2.0, 0.0)),
                RawEvent::new(0.8, RawInput::mouse_up(MouseButton::Left)),
            ],
            &[RawEvent::new(0.4, RawInput::key_down(Key::ControlLeft))],
            &[
                RawEvent::new(0.1, RawInput::key_down(Key::Space)),
                RawEvent::new(0.2, RawInput::key_up(Key::Space)),
            ],
            &[
                RawEvent::new(0.0, RawInput::key_up(Key::ControlLeft)),
                RawEvent::new(0.3, RawInput::key_up(Key::KeyW)),
            ],
            &[],
        ];
        for (tick, events) in events.iter().enumerate() {
            // Frames are drawn before ticks 1 and 2; none before tick 3, so its click still
            // sees the frame drawn before tick 2.
            match tick {
                1 => live.set_shown(Tick(1), 0.25),
                2 => live.set_shown(Tick(2), 0.75),
                _ => {}
            }
            live.push_all(events.iter().copied());
            let frame = live.finish_tick(Tick(tick as u64));
            recorder.record(&frame).expect("in order");
        }
        let recorded = recorder.finish();
        assert_eq!(recorded, script);
        assert_eq!(
            recorded.to_ron().expect("ron"),
            script.to_ron().expect("ron"),
            "the same file"
        );
    }

    #[test]
    fn reports_script_mistakes() {
        let errors = script()
            .press(1, "Shoot")
            .press(1, "MoveForward")
            .axis(1, "Fire", 1.0)
            .click(2, "Jump", 1.5, 1.0)
            .fire(3, 0.5, 2.0)
            .axis(3, "MoveRight", -3.0)
            .mouse(3, f32::NAN, 0.0)
            .press(12, "Jump")
            .length(10)
            .build(&fixtures::bindings())
            .expect_err("invalid");
        let fields: Vec<&str> = errors.iter().filter_map(|d| d.field.as_deref()).collect();
        assert_eq!(
            fields,
            [
                "script[0]",
                "script[1]",
                "script[2]",
                "script[3]",
                "script[4]",
                "script[5]",
                "script[6]",
                "script[7]"
            ]
        );
        assert_eq!(
            errors[0].message,
            "scripted press of `Shoot` at tick 1: action `Shoot` is not in the bindings"
        );
        assert_eq!(
            errors[1].message,
            "scripted press of `MoveForward` at tick 1: `MoveForward` is declared Axis1, but this operation needs a Button action"
        );
        assert!(
            errors[7]
                .message
                .contains("past the end of the session (10 ticks)")
        );

        let errors = script()
            .press(1, "Walk")
            .press(2, "Walk")
            .release(3, "Jump")
            .build(&fixtures::bindings())
            .expect_err("state mistakes");
        let messages: Vec<&str> = errors.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "scripted press of `Walk` at tick 2: the action is already held",
                "scripted release of `Jump` at tick 3: the action is not held"
            ]
        );

        let errors = script()
            .fire(3, 0.5, Shown::new(0, 0.5))
            .fire(4, 0.5, Shown::new(6, 0.5))
            .press_at(5, "Walk", 0.0, Shown::new(6, 0.5))
            .build(&fixtures::bindings())
            .expect_err("impossible screens");
        let messages: Vec<&str> = errors.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "scripted click of `Fire` at tick 3: `ticks_behind` must be between 1 (the previous tick on screen) and 4 (the world before tick 0), found 0",
                "scripted click of `Fire` at tick 4: `ticks_behind` must be between 1 (the previous tick on screen) and 5 (the world before tick 0), found 6",
            ],
            "tick 5 may still show the world before tick 0"
        );
    }

    #[test]
    fn empty_script_is_an_empty_session() {
        let recording = script().build(&fixtures::bindings()).expect("valid");
        assert_eq!(recording.ticks, 0);
        assert!(recording.frames.is_empty());
    }
}
