//! Turns the raw events between two ticks into the tick's [`InputFrame`] (ADR-0050).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::Tick;
use ferro_core::math::Vec2;

use crate::bindings::{ActionKind, Binding, Bindings};
use crate::device::{ButtonInput, GamepadAxis, Input, WheelDirection};
use crate::event::{RawEvent, RawInput};
use crate::frame::{InputFrame, Press};
use crate::source::InputSource;

/// Most wheel notches a single event can produce (guards against absurd values).
const MAX_NOTCHES_PER_EVENT: u32 = 16;

/// Collects the raw events of the open tick and closes it into an [`InputFrame`].
///
/// It never reads a clock: each [`RawEvent`] carries its time as a fraction of the open tick,
/// and the caller ends the tick with [`InputAccumulator::finish_tick`]. Between ticks the
/// renderer reads [`InputAccumulator::pending_mouse_delta`] to turn the view without latency.
#[derive(Debug, Clone)]
pub struct InputAccumulator {
    bindings: Bindings,
    /// Binding index of every bound key, mouse button and gamepad button.
    by_button: BTreeMap<ButtonInput, usize>,
    /// Binding index of the wheel directions (up, down).
    wheel: [Option<usize>; 2],
    /// Keys and buttons currently down, bound or not.
    down: BTreeSet<ButtonInput>,
    /// Gamepad axes away from the center.
    gamepad_axes: BTreeMap<GamepadAxis, f32>,
    /// Wheel rotation not yet worth a whole notch; its sign is the direction.
    wheel_rest: f32,
    /// The frame on screen, copied into each press; `None` until the loop reports one.
    screen: Option<Screen>,
    /// `Button` actions currently down.
    held: BTreeSet<String>,
    /// Time of the latest event of the open tick.
    last_at: f32,
    /// Presses of the open tick.
    presses: Vec<PendingPress>,
    /// Releases of the open tick.
    released: BTreeSet<String>,
    /// Mouse motion of the open tick, in counts.
    mouse: Vec2,
}

/// What the frame on screen showed: the world interpolated with `alpha` towards the state
/// after tick `next_tick - 1`, `next_tick` being the next tick to simulate when it was drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Screen {
    next_tick: u64,
    alpha: f32,
}

/// A press of the open tick with the frame on screen when it happened: how many ticks behind
/// that frame was is known only when the tick closes.
#[derive(Debug, Clone, PartialEq)]
struct PendingPress {
    press: Press,
    screen: Option<Screen>,
}

impl PendingPress {
    /// The press as part of the frame of `tick`.
    fn finish(self, tick: Tick) -> Press {
        let mut press = self.press;
        if let Some(screen) = self.screen {
            // The press belongs to a tick that had not run when the frame was drawn, so
            // `tick >= next_tick` and the newest tick shown is `next_tick - 1`.
            let behind = tick
                .0
                .saturating_add(1)
                .saturating_sub(screen.next_tick)
                .max(1);
            press.ticks_behind = u32::try_from(behind).unwrap_or(u32::MAX);
            press.alpha = screen.alpha;
        }
        press
    }
}

impl InputAccumulator {
    /// An accumulator with nothing pressed, using `bindings`.
    pub fn new(bindings: Bindings) -> Self {
        let mut by_button = BTreeMap::new();
        let mut wheel = [None, None];
        for (index, binding) in bindings.bindings().iter().enumerate() {
            match binding.input {
                Input::Wheel(WheelDirection::Up) => wheel[0] = Some(index),
                Input::Wheel(WheelDirection::Down) => wheel[1] = Some(index),
                input => {
                    if let Some(button) = input.as_button() {
                        by_button.insert(button, index);
                    }
                }
            }
        }
        Self {
            bindings,
            by_button,
            wheel,
            down: BTreeSet::new(),
            gamepad_axes: BTreeMap::new(),
            wheel_rest: 0.0,
            screen: None,
            held: BTreeSet::new(),
            last_at: 0.0,
            presses: Vec::new(),
            released: BTreeSet::new(),
            mouse: Vec2::ZERO,
        }
    }

    /// The bindings in use.
    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// Records the frame just put on screen (ADR-0009): it was drawn when `next_tick` was the
    /// next tick to simulate (the number of ticks done, ADR-0013's `SimTime.tick`), so it
    /// showed the world interpolated with `alpha` from the state after tick `next_tick - 2`
    /// to the state after tick `next_tick - 1`. Presses that follow carry `alpha` and how many
    /// ticks behind their own tick that frame was (`Press::ticks_behind`). `alpha` is clamped
    /// to [0, 1]; NaN counts as 1. Until the first call, presses record the previous tick
    /// fully shown.
    pub fn set_shown(&mut self, next_tick: Tick, alpha: f32) {
        let alpha = if alpha.is_nan() {
            1.0
        } else {
            alpha.clamp(0.0, 1.0)
        };
        self.screen = Some(Screen {
            next_tick: next_tick.0,
            alpha,
        });
    }

    /// Raw mouse motion of the open tick so far, in counts: the renderer adds it to the last
    /// tick's view ([`crate::render_view`]).
    pub fn pending_mouse_delta(&self) -> Vec2 {
        self.mouse
    }

    /// Applies one raw event of the open tick.
    pub fn push(&mut self, event: RawEvent) {
        let at = self.event_time(event.at);
        match event.input {
            RawInput::Pressed(button) => self.press(button, at),
            RawInput::Released(button) => self.release(button),
            RawInput::MouseMotion { dx, dy } => {
                if dx.is_finite() && dy.is_finite() {
                    self.mouse += Vec2::new(dx, dy);
                }
            }
            RawInput::Wheel { notches } => self.turn_wheel(notches, at),
            RawInput::GamepadAxis { axis, value } => self.move_axis(axis, value),
            RawInput::FocusLost => {
                self.release_where(|_| true);
                self.gamepad_axes.clear();
                self.wheel_rest = 0.0;
            }
            RawInput::GamepadDisconnected => {
                self.release_where(ButtonInput::is_gamepad);
                self.gamepad_axes.clear();
            }
        }
    }

    /// Applies raw events of the open tick in order.
    pub fn push_all(&mut self, events: impl IntoIterator<Item = RawEvent>) {
        for event in events {
            self.push(event);
        }
    }

    /// Closes the open tick: returns its frame and opens the next one (held buttons, axes and
    /// the frame on screen carry over; presses, releases and mouse motion start from zero).
    pub fn finish_tick(&mut self, tick: Tick) -> InputFrame {
        let mut axes = BTreeMap::new();
        let mut axes2 = BTreeMap::new();
        for action in self.bindings.actions() {
            let bindings = self.bindings.bindings_of(&action.name);
            match action.kind {
                ActionKind::Button => {}
                ActionKind::Axis1 => {
                    let sum = bindings
                        .iter()
                        .fold(0.0_f32, |sum, binding| sum + self.axis1_part(binding));
                    let value = sum.clamp(-1.0, 1.0);
                    if value != 0.0 {
                        axes.insert(action.name.clone(), value);
                    }
                }
                ActionKind::Axis2 => {
                    let mut value = bindings
                        .iter()
                        .fold(Vec2::ZERO, |sum, binding| sum + self.axis2_part(binding));
                    // Stick positions stay in [-1, 1]² even when two sticks drive one action;
                    // mouse counts (one binding at most) are not limited.
                    if bindings
                        .iter()
                        .any(|binding| matches!(binding.input, Input::GamepadStick(_)))
                    {
                        value = value.clamp(Vec2::NEG_ONE, Vec2::ONE);
                    }
                    if value != Vec2::ZERO {
                        axes2.insert(action.name.clone(), value.to_array());
                    }
                }
            }
        }
        let presses = std::mem::take(&mut self.presses)
            .into_iter()
            .map(|pending| pending.finish(tick))
            .collect();
        let frame = InputFrame {
            tick,
            presses,
            released: std::mem::take(&mut self.released),
            held: self.held.clone(),
            axes,
            axes2,
            mouse: self.mouse.to_array(),
        };
        self.mouse = Vec2::ZERO;
        self.last_at = 0.0;
        frame
    }

    /// The event's time: clamped to [0, 1] and never earlier than the previous event.
    fn event_time(&mut self, at: f32) -> f32 {
        let at = if at.is_finite() {
            at.clamp(0.0, 1.0).max(self.last_at)
        } else {
            self.last_at
        };
        self.last_at = at;
        at
    }

    fn press(&mut self, button: ButtonInput, at: f32) {
        if !self.down.insert(button) {
            return; // Already down: a key repeat.
        }
        let Some(&index) = self.by_button.get(&button) else {
            return;
        };
        let action = &self.bindings.bindings()[index].action;
        if self.bindings.kind(action) == Some(ActionKind::Button)
            && self.held.insert(action.clone())
        {
            let press = self.sample(action.clone(), at);
            self.presses.push(press);
        }
    }

    /// A press of `action` at `at` with its sub-tick sample: the mouse motion so far and the
    /// frame on screen.
    fn sample(&self, action: String, at: f32) -> PendingPress {
        PendingPress {
            press: Press {
                at,
                mouse: self.mouse.to_array(),
                ..Press::new(action)
            },
            screen: self.screen,
        }
    }

    fn release(&mut self, button: ButtonInput) {
        if !self.down.remove(&button) {
            return; // Was not down.
        }
        let Some(&index) = self.by_button.get(&button) else {
            return;
        };
        let action = &self.bindings.bindings()[index].action;
        if self.bindings.kind(action) == Some(ActionKind::Button)
            && !self.any_input_down(action)
            && self.held.remove(action)
        {
            self.released.insert(action.clone());
        }
    }

    /// Releases every button that is down and matches `filter`, in sorted order.
    fn release_where(&mut self, filter: impl Fn(ButtonInput) -> bool) {
        let buttons: Vec<ButtonInput> = self.down.iter().copied().filter(|b| filter(*b)).collect();
        for button in buttons {
            self.release(button);
        }
    }

    /// True if any button bound to `action` is down.
    fn any_input_down(&self, action: &str) -> bool {
        self.bindings.bindings_of(action).iter().any(|binding| {
            binding
                .input
                .as_button()
                .is_some_and(|button| self.down.contains(&button))
        })
    }

    /// Whole wheel notches are presses immediately followed by releases of the bound action.
    fn turn_wheel(&mut self, notches: f32, at: f32) {
        if !notches.is_finite() || notches == 0.0 {
            return;
        }
        if self.wheel_rest != 0.0 && self.wheel_rest.signum() != notches.signum() {
            self.wheel_rest = 0.0; // The direction changed: drop the partial notch.
        }
        self.wheel_rest += notches;
        let whole = self.wheel_rest.trunc();
        self.wheel_rest -= whole;
        let count = whole.abs().min(MAX_NOTCHES_PER_EVENT as f32) as u32;
        if count == 0 {
            return; // Not a whole notch yet.
        }
        let binding = if whole > 0.0 {
            self.wheel[0]
        } else {
            self.wheel[1]
        };
        let Some(index) = binding else {
            return;
        };
        let action = self.bindings.bindings()[index].action.clone();
        for _ in 0..count {
            if self.held.contains(&action) {
                return; // Held by another input: no transition.
            }
            let press = self.sample(action.clone(), at);
            self.presses.push(press);
            self.released.insert(action.clone());
        }
    }

    fn move_axis(&mut self, axis: GamepadAxis, value: f32) {
        if !value.is_finite() {
            return;
        }
        let value = value.clamp(-1.0, 1.0);
        if value == 0.0 {
            self.gamepad_axes.remove(&axis);
        } else {
            self.gamepad_axes.insert(axis, value);
        }
    }

    fn gamepad_axis(&self, axis: GamepadAxis) -> f32 {
        self.gamepad_axes.get(&axis).copied().unwrap_or(0.0)
    }

    /// What one binding adds to its `Axis1` action right now.
    fn axis1_part(&self, binding: &Binding) -> f32 {
        match binding.input {
            Input::GamepadAxis(axis) => self.gamepad_axis(axis) * binding.scale,
            input => match input.as_button() {
                Some(button) if self.down.contains(&button) => binding.scale,
                _ => 0.0,
            },
        }
    }

    /// What one binding adds to its `Axis2` action for the open tick.
    fn axis2_part(&self, binding: &Binding) -> Vec2 {
        match binding.input {
            Input::MouseMotion => self.mouse,
            Input::GamepadStick(stick) => {
                let (x, y) = stick.axes();
                Vec2::new(self.gamepad_axis(x), self.gamepad_axis(y))
            }
            _ => Vec2::ZERO,
        }
    }
}

impl InputSource for InputAccumulator {
    /// Live input: closes the open tick.
    fn frame(&mut self, tick: Tick) -> InputFrame {
        self.finish_tick(tick)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_core::math::Vec2;

    use super::InputAccumulator;
    use crate::device::{GamepadAxis, GamepadButton, MouseButton};
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::Press;
    use crate::key::Key;

    fn accumulator() -> InputAccumulator {
        InputAccumulator::new(fixtures::bindings())
    }

    fn at(at: f32, input: RawInput) -> RawEvent {
        RawEvent::new(at, input)
    }

    #[test]
    fn press_and_release_inside_one_tick_both_register() {
        let mut input = accumulator();
        input.push(at(0.2, RawInput::mouse_down(MouseButton::Left)));
        input.push(at(0.6, RawInput::mouse_up(MouseButton::Left)));
        let frame = input.finish_tick(Tick(0));
        assert!(frame.is_pressed("Fire"));
        assert!(frame.is_released("Fire"));
        assert!(!frame.is_held("Fire"));
        assert_eq!(frame.presses[0].at, 0.2);

        // Release and press again in the same tick: both register and it stays held.
        input.push(at(0.1, RawInput::key_down(Key::KeyR)));
        let frame = input.finish_tick(Tick(1));
        assert!(frame.is_pressed("Reload") && frame.is_held("Reload"));
        input.push(at(0.3, RawInput::key_up(Key::KeyR)));
        input.push(at(0.4, RawInput::key_down(Key::KeyR)));
        let frame = input.finish_tick(Tick(2));
        assert!(frame.is_released("Reload") && frame.is_pressed("Reload"));
        assert!(frame.is_held("Reload"));
    }

    #[test]
    fn held_buttons_carry_over_until_released() {
        let mut input = accumulator();
        input.push(at(0.5, RawInput::key_down(Key::ShiftLeft)));
        input.push(at(0.6, RawInput::motion(2.0, 1.0)));
        let first = input.finish_tick(Tick(0));
        assert!(first.is_pressed("Walk") && first.is_held("Walk"));
        let second = input.finish_tick(Tick(1));
        assert!(!second.is_pressed("Walk") && second.is_held("Walk"));
        let look = input.bindings().mouse_motion_action();
        assert_eq!(look, Some("Look"));
        assert_eq!(
            second,
            first.carried_over(Tick(1), look),
            "an idle tick is the previous one carried over, without the mouse-driven Look"
        );
        input.push(at(0.0, RawInput::key_up(Key::ShiftLeft)));
        let third = input.finish_tick(Tick(2));
        assert!(third.is_released("Walk") && third.held.is_empty());
    }

    #[test]
    fn repeats_stray_releases_and_unbound_keys_are_ignored() {
        let mut input = accumulator();
        input.push(at(0.1, RawInput::key_up(Key::Space)));
        input.push(at(0.2, RawInput::key_down(Key::Space)));
        input.push(at(0.3, RawInput::key_down(Key::Space)));
        input.push(at(0.4, RawInput::key_down(Key::KeyZ)));
        input.push(at(0.5, RawInput::key_up(Key::KeyZ)));
        input.push(at(0.6, RawInput::mouse_down(MouseButton::Back)));
        let frame = input.finish_tick(Tick(0));
        assert_eq!(
            frame.presses,
            [Press {
                at: 0.2,
                ..Press::new("Jump")
            }]
        );
        assert!(frame.released.is_empty());
        assert_eq!(frame.held.iter().collect::<Vec<_>>(), ["Jump"]);
    }

    #[test]
    fn an_action_stays_down_while_any_of_its_inputs_is_down() {
        let mut input = accumulator();
        input.push(at(0.1, RawInput::key_down(Key::Space)));
        input.push(at(0.2, RawInput::gamepad_down(GamepadButton::South)));
        input.push(at(0.3, RawInput::Wheel { notches: -1.0 }));
        input.push(at(0.4, RawInput::key_up(Key::Space)));
        let frame = input.finish_tick(Tick(0));
        assert_eq!(frame.presses.len(), 1, "one press for three inputs");
        assert!(frame.released.is_empty() && frame.is_held("Jump"));
        input.push(at(0.5, RawInput::gamepad_up(GamepadButton::South)));
        assert!(input.finish_tick(Tick(1)).is_released("Jump"));
    }

    #[test]
    fn axis1_sums_held_keys_and_sticks_within_one() {
        let mut input = accumulator();
        input.push(at(0.0, RawInput::key_down(Key::KeyW)));
        input.push(at(0.0, RawInput::key_down(Key::KeyA)));
        let frame = input.finish_tick(Tick(0));
        assert_eq!(frame.axis("MoveForward"), 1.0);
        assert_eq!(frame.axis("MoveRight"), -1.0);
        assert!(
            frame.presses.is_empty() && frame.held.is_empty(),
            "axes are not buttons"
        );

        input.push(at(0.0, RawInput::key_down(Key::ArrowUp)));
        input.push(at(0.0, RawInput::key_down(Key::KeyD)));
        let frame = input.finish_tick(Tick(1));
        assert_eq!(frame.axis("MoveForward"), 1.0, "W and Up clamp to 1");
        assert!(
            !frame.axes.contains_key("MoveRight"),
            "A and D cancel: 0 is omitted"
        );

        input.push(at(0.0, RawInput::key_up(Key::KeyW)));
        input.push(at(0.0, RawInput::key_up(Key::ArrowUp)));
        input.push(at(0.0, RawInput::key_up(Key::KeyA)));
        input.push(at(
            0.0,
            RawInput::GamepadAxis {
                axis: GamepadAxis::LeftStickY,
                value: -0.5,
            },
        ));
        let frame = input.finish_tick(Tick(2));
        assert_eq!(frame.axis("MoveForward"), -0.5);
        assert_eq!(frame.axis("MoveRight"), 1.0, "D still held");
        input.push(at(
            0.0,
            RawInput::GamepadAxis {
                axis: GamepadAxis::LeftStickY,
                value: 7.0,
            },
        ));
        assert_eq!(
            input.finish_tick(Tick(3)).axis("MoveForward"),
            1.0,
            "clamped"
        );
    }

    #[test]
    fn mouse_motion_is_summed_per_tick_in_counts() {
        let mut input = accumulator();
        input.push(at(0.1, RawInput::motion(3.0, -1.0)));
        input.push(at(0.2, RawInput::motion(2.0, 0.5)));
        assert_eq!(input.pending_mouse_delta(), Vec2::new(5.0, -0.5));
        let frame = input.finish_tick(Tick(0));
        assert_eq!(frame.mouse, [5.0, -0.5]);
        assert_eq!(
            frame.axis2("Look"),
            Vec2::new(5.0, -0.5),
            "Look is bound to the mouse"
        );
        assert_eq!(input.pending_mouse_delta(), Vec2::ZERO);
        let frame = input.finish_tick(Tick(1));
        assert_eq!(frame.mouse, [0.0; 2]);
        assert!(frame.axes2.is_empty(), "no motion, no Look");
    }

    #[test]
    fn presses_carry_sub_tick_samples() {
        let mut input = accumulator();
        input.set_shown(Tick(9), 0.25);
        input.push(at(0.1, RawInput::motion(4.0, 1.0)));
        input.push(at(0.375, RawInput::mouse_down(MouseButton::Left)));
        input.push(at(0.5, RawInput::motion(6.0, 1.0)));
        input.set_shown(Tick(9), 0.75);
        input.push(at(0.6, RawInput::key_down(Key::ControlLeft)));
        let frame = input.finish_tick(Tick(9));
        assert_eq!(
            frame.presses,
            [
                Press {
                    action: "Fire".into(),
                    at: 0.375,
                    mouse: [4.0, 1.0],
                    ticks_behind: 1,
                    alpha: 0.25,
                },
                Press {
                    action: "Crouch".into(),
                    at: 0.6,
                    mouse: [10.0, 2.0],
                    ticks_behind: 1,
                    alpha: 0.75,
                },
            ]
        );
        assert_eq!(frame.mouse, [10.0, 2.0]);
        assert_eq!(frame.presses[0].shown_tick(frame.tick), Some(Tick(8)));
    }

    #[test]
    fn a_click_after_a_tick_boundary_sees_an_older_tick() {
        // 128 Hz with a frame presented after tick 4 at alpha 0.8: the screen shows ticks 3→4.
        // A click 1 ms later lands in tick 5; one 2 ms later, past the end of tick 5 but before
        // the next frame, lands in tick 6 while the screen still shows ticks 3→4.
        let mut input = accumulator();
        input.set_shown(Tick(5), 0.8);
        input.push(at(0.93, RawInput::mouse_down(MouseButton::Left)));
        let early = input.finish_tick(Tick(5));
        input.push(at(0.06, RawInput::mouse_up(MouseButton::Left)));
        input.push(at(0.07, RawInput::mouse_down(MouseButton::Left)));
        let late = input.finish_tick(Tick(6));
        assert_eq!(
            (early.presses[0].ticks_behind, early.presses[0].alpha),
            (1, 0.8)
        );
        assert_eq!(
            (late.presses[0].ticks_behind, late.presses[0].alpha),
            (2, 0.8),
            "same alpha, one more tick behind"
        );
        assert_eq!(late.presses[0].shown_tick(late.tick), Some(Tick(4)));
        assert_eq!(early.presses[0].shown_tick(early.tick), Some(Tick(4)));

        // The next frame, drawn after tick 6, shows ticks 5→6.
        input.set_shown(Tick(7), 0.1);
        input.push(at(0.2, RawInput::key_down(Key::Space)));
        let next = input.finish_tick(Tick(7));
        assert_eq!(next.presses[0].shown_tick(next.tick), Some(Tick(6)));
    }

    #[test]
    fn the_shown_frame_defaults_and_is_clamped() {
        let mut input = accumulator();
        input.push(at(0.5, RawInput::key_down(Key::KeyR)));
        let frame = input.finish_tick(Tick(40));
        assert_eq!(
            frame.presses[0],
            Press {
                at: 0.5,
                ..Press::new("Reload")
            },
            "before any frame: the previous tick fully shown"
        );
        input.set_shown(Tick(41), f32::NAN);
        input.push(at(0.0, RawInput::key_down(Key::Space)));
        input.set_shown(Tick(41), 3.0);
        input.push(at(0.1, RawInput::key_down(Key::ShiftLeft)));
        input.set_shown(Tick(45), -2.0);
        input.push(at(0.2, RawInput::key_down(Key::ControlLeft)));
        let frame = input.finish_tick(Tick(41));
        let shown: Vec<(u32, f32)> = frame
            .presses
            .iter()
            .map(|p| (p.ticks_behind, p.alpha))
            .collect();
        assert_eq!(
            shown,
            [(1, 1.0), (1, 1.0), (1, 0.0)],
            "a frame drawn after the press's tick cannot be: at least 1 tick behind"
        );
    }

    #[test]
    fn event_times_are_clamped_and_never_go_back() {
        let mut input = accumulator();
        input.push(at(0.5, RawInput::key_down(Key::KeyR)));
        input.push(at(0.2, RawInput::key_down(Key::Space)));
        input.push(at(f32::NAN, RawInput::key_down(Key::ControlLeft)));
        input.push(at(7.0, RawInput::key_down(Key::ShiftLeft)));
        let times: Vec<f32> = input
            .finish_tick(Tick(0))
            .presses
            .iter()
            .map(|p| p.at)
            .collect();
        assert_eq!(times, [0.5, 0.5, 0.5, 1.0]);
        input.push(at(-1.0, RawInput::key_up(Key::KeyR)));
        input.push(at(0.1, RawInput::mouse_down(MouseButton::Left)));
        assert_eq!(
            input.finish_tick(Tick(1)).presses[0].at,
            0.1,
            "a new tick starts at 0"
        );
    }

    #[test]
    fn wheel_notches_are_taps() {
        let mut input = accumulator();
        input.push(at(0.1, RawInput::Wheel { notches: -0.5 }));
        assert!(
            input.finish_tick(Tick(0)).presses.is_empty(),
            "half a notch"
        );
        input.push(at(0.2, RawInput::Wheel { notches: -0.5 }));
        let frame = input.finish_tick(Tick(1));
        assert_eq!(
            frame.presses,
            [Press {
                at: 0.2,
                ..Press::new("Jump")
            }]
        );
        assert!(frame.is_released("Jump") && !frame.is_held("Jump"));

        input.push(at(0.0, RawInput::Wheel { notches: -0.75 }));
        input.push(at(0.1, RawInput::Wheel { notches: 0.5 }));
        input.push(at(0.2, RawInput::Wheel { notches: -0.5 }));
        assert!(
            input.finish_tick(Tick(2)).presses.is_empty(),
            "a change of direction drops the partial notch"
        );
        input.push(at(0.3, RawInput::Wheel { notches: -3.0 }));
        assert_eq!(input.finish_tick(Tick(3)).presses.len(), 3);
        input.push(at(0.3, RawInput::Wheel { notches: -1.0e9 }));
        assert_eq!(input.finish_tick(Tick(4)).presses.len(), 16, "capped");
        input.push(at(0.3, RawInput::Wheel { notches: 2.0 }));
        assert!(
            input.finish_tick(Tick(5)).presses.is_empty(),
            "wheel up is unbound"
        );
    }

    #[test]
    fn focus_loss_releases_everything() {
        let mut input = accumulator();
        input.push(at(0.0, RawInput::key_down(Key::KeyW)));
        input.push(at(0.0, RawInput::key_down(Key::ShiftLeft)));
        input.push(at(0.0, RawInput::mouse_down(MouseButton::Left)));
        input.push(at(
            0.0,
            RawInput::GamepadAxis {
                axis: GamepadAxis::RightStickX,
                value: 0.5,
            },
        ));
        let frame = input.finish_tick(Tick(0));
        assert_eq!(frame.held.iter().collect::<Vec<_>>(), ["Fire", "Walk"]);
        assert_eq!(frame.axis2("LookStick"), Vec2::new(0.5, 0.0));
        input.push(at(0.5, RawInput::FocusLost));
        let frame = input.finish_tick(Tick(1));
        assert_eq!(frame.released.iter().collect::<Vec<_>>(), ["Fire", "Walk"]);
        assert!(frame.held.is_empty() && frame.axes.is_empty() && frame.axes2.is_empty());
        input.push(at(0.0, RawInput::key_up(Key::KeyW)));
        assert!(
            input.finish_tick(Tick(2)).released.is_empty(),
            "W was already released"
        );
    }

    #[test]
    fn gamepad_disconnect_releases_only_the_gamepad() {
        let mut input = accumulator();
        input.push(at(
            0.0,
            RawInput::gamepad_down(GamepadButton::RightTrigger2),
        ));
        input.push(at(0.0, RawInput::key_down(Key::ShiftLeft)));
        input.push(at(
            0.0,
            RawInput::GamepadAxis {
                axis: GamepadAxis::LeftStickX,
                value: 0.25,
            },
        ));
        let frame = input.finish_tick(Tick(0));
        assert!(frame.is_pressed("Fire") && frame.axis("MoveRight") == 0.25);
        input.push(at(0.0, RawInput::GamepadDisconnected));
        let frame = input.finish_tick(Tick(1));
        assert!(frame.is_released("Fire") && frame.is_held("Walk"));
        assert!(frame.axes.is_empty());
    }

    #[test]
    fn two_sticks_on_one_action_stay_within_one() {
        let text = r#"Bindings(
    actions: [(name: "Stick", kind: Axis2)],
    bindings: [
        (action: "Stick", input: GamepadStick(Left)),
        (action: "Stick", input: GamepadStick(Right)),
    ],
)"#;
        let mut input = InputAccumulator::new(
            crate::bindings::Bindings::from_ron(text, "sticks.ron").expect("valid"),
        );
        for (axis, value) in [
            (GamepadAxis::LeftStickX, 1.0),
            (GamepadAxis::RightStickX, 1.0),
            (GamepadAxis::LeftStickY, -0.25),
            (GamepadAxis::RightStickY, 0.5),
        ] {
            input.push(at(0.0, RawInput::GamepadAxis { axis, value }));
        }
        assert_eq!(
            input.finish_tick(Tick(0)).axis2("Stick"),
            Vec2::new(1.0, 0.25),
            "clamped per component"
        );
    }

    #[test]
    fn non_finite_values_are_ignored() {
        let mut input = accumulator();
        input.push(at(0.0, RawInput::motion(f32::NAN, 1.0)));
        input.push(at(0.0, RawInput::motion(1.0, f32::INFINITY)));
        input.push(at(0.0, RawInput::Wheel { notches: f32::NAN }));
        input.push(at(
            0.0,
            RawInput::GamepadAxis {
                axis: GamepadAxis::LeftStickX,
                value: f32::NAN,
            },
        ));
        assert_eq!(
            input.finish_tick(Tick(0)),
            crate::frame::InputFrame::empty(Tick(0))
        );
    }

    #[test]
    fn frames_do_not_depend_on_binding_order() {
        let reversed = fixtures::BINDINGS.replace("\n        (action", "\n(action");
        let mut lines: Vec<&str> = reversed.lines().collect();
        let start = lines
            .iter()
            .position(|l| l.starts_with("(action"))
            .expect("bindings");
        let end = lines
            .iter()
            .rposition(|l| l.starts_with("(action"))
            .expect("bindings");
        lines[start..=end].reverse();
        let reordered =
            crate::bindings::Bindings::from_ron(&lines.join("\n"), "reordered.ron").expect("valid");
        let events = [
            at(0.1, RawInput::key_down(Key::ShiftLeft)),
            at(0.2, RawInput::key_down(Key::ControlLeft)),
            at(0.3, RawInput::key_down(Key::KeyS)),
            at(
                0.4,
                RawInput::GamepadAxis {
                    axis: GamepadAxis::LeftStickY,
                    value: 0.3,
                },
            ),
            at(0.5, RawInput::motion(1.5, -2.0)),
        ];
        let mut a = InputAccumulator::new(fixtures::bindings());
        let mut b = InputAccumulator::new(reordered);
        a.push_all(events);
        b.push_all(events);
        let (fa, fb) = (a.finish_tick(Tick(0)), b.finish_tick(Tick(0)));
        assert_eq!(fa, fb);
        assert_eq!(
            fa.held.iter().collect::<Vec<_>>(),
            ["Crouch", "Walk"],
            "sorted, not in event order"
        );
        assert!((fa.axis("MoveForward") + 0.7).abs() < 1e-6);
    }
}
