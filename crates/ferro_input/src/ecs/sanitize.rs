//! Frames of custom sources made into frames live input could produce (ADR-0052), so that the
//! simulated state always restores from a snapshot and every recording loads back.

use ferro_core::Tick;

use crate::frame::InputFrame;
use crate::intent::unit_axis;

/// `frame`, given by a custom source for `tick`, as live input could have produced it with
/// bindings whose `MouseMotion` drives `mouse_action` (none: every `Axis2` value is a stick
/// position), following the rules a recording is read with (ADR-0051):
///
/// - the frame names `tick`;
/// - mouse motion (of the tick and of each press) that is not finite is no motion;
/// - `Axis1` values and stick positions are limited to [-1, 1], values that are not finite
///   count as 0 and zeros are dropped;
/// - the value of `mouse_action` is the tick's mouse motion (absent when there is none);
/// - presses keep their order, with times in [0, 1] that never go back (a time that is not
///   finite is the previous one, as for raw events), an alpha in [0, 1] (NaN counts as 1, as in
///   `set_shown`) and a frame on screen 1 to `tick + 1` ticks behind;
/// - empty action names are dropped.
///
/// A frame that already follows the rules comes back unchanged.
pub(crate) fn sanitized(
    mut frame: InputFrame,
    tick: Tick,
    mouse_action: Option<&str>,
) -> InputFrame {
    frame.tick = tick;
    frame.mouse = finite_motion(frame.mouse);
    let most_behind = u32::try_from(tick.0.saturating_add(1)).unwrap_or(u32::MAX);
    frame.presses.retain(|press| !press.action.is_empty());
    let mut last_at = 0.0_f32;
    for press in &mut frame.presses {
        let at = if press.at.is_finite() {
            press.at.clamp(0.0, 1.0)
        } else {
            last_at
        };
        press.at = if at < last_at { last_at } else { at };
        last_at = press.at;
        press.mouse = finite_motion(press.mouse);
        press.alpha = if press.alpha.is_nan() {
            1.0
        } else {
            press.alpha.clamp(0.0, 1.0)
        };
        press.ticks_behind = press.ticks_behind.clamp(1, most_behind);
    }
    frame.released.retain(|action| !action.is_empty());
    frame.held.retain(|action| !action.is_empty());
    frame.axes.retain(|action, value| {
        *value = unit_axis(*value);
        !action.is_empty() && *value != 0.0
    });
    frame.axes2.retain(|action, value| {
        *value = value.map(unit_axis);
        !action.is_empty() && Some(action.as_str()) != mouse_action && *value != [0.0; 2]
    });
    if let Some(action) = mouse_action
        && frame.mouse != [0.0; 2]
    {
        frame.axes2.insert(action.to_owned(), frame.mouse);
    }
    frame
}

/// `counts` of mouse motion, or no motion if a component is not finite (as the live
/// accumulator drops such motion).
fn finite_motion(counts: [f32; 2]) -> [f32; 2] {
    if counts.iter().all(|count| count.is_finite()) {
        counts
    } else {
        [0.0; 2]
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::sanitized;
    use crate::accumulator::InputAccumulator;
    use crate::device::MouseButton;
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::{InputFrame, Press};
    use crate::key::Key;
    use crate::recording::{InputRecorder, InputRecording};

    const LOOK: Option<&str> = Some("Look");

    /// `frame` recorded alone as the only stored frame of a session, written and read back.
    fn round_trip(frame: &InputFrame) -> Result<InputRecording, Vec<ferro_core::Diagnostic>> {
        let mut recorder =
            InputRecorder::new(TickRate::DEFAULT, &fixtures::bindings(), fixtures::look());
        for tick in 0..frame.tick.0 {
            recorder
                .record(&InputFrame::empty(Tick(tick)))
                .expect("in order");
        }
        recorder.record(frame).expect("in order");
        let text = recorder.finish().to_ron().expect("serialize");
        InputRecording::from_ron(&text, "recordings/bot.input.ron")
    }

    /// A frame with every kind of value a faulty bot can return.
    fn garbage() -> InputFrame {
        let mut frame = InputFrame::empty(Tick(999));
        frame.mouse = [f32::NAN, 3.0];
        frame.presses = vec![
            Press {
                at: 0.5,
                mouse: [f32::INFINITY, 0.0],
                ticks_behind: 0,
                alpha: f32::NAN,
                ..Press::new("Fire")
            },
            Press {
                at: 0.25,
                ticks_behind: 40,
                alpha: -2.0,
                ..Press::new("Fire")
            },
            Press {
                at: f32::NAN,
                alpha: 7.0,
                ..Press::new("Jump")
            },
            Press {
                at: 3.0,
                ..Press::new("")
            },
        ];
        frame.released.extend([String::new(), "Fire".to_owned()]);
        frame.held.extend([String::new(), "Walk".to_owned()]);
        frame.axes.insert("MoveForward".to_owned(), 7.0);
        frame.axes.insert("MoveRight".to_owned(), f32::NAN);
        frame.axes.insert("Lean".to_owned(), -0.0);
        frame.axes.insert(String::new(), 0.5);
        frame.axes2.insert("Look".to_owned(), [100.0, 2.0]);
        frame
            .axes2
            .insert("LookStick".to_owned(), [f32::NEG_INFINITY, -3.0]);
        frame.axes2.insert("Pad".to_owned(), [f32::NAN, 0.0]);
        frame
    }

    #[test]
    fn values_live_input_cannot_produce_are_made_valid() {
        let frame = sanitized(garbage(), Tick(3), LOOK);
        assert_eq!(frame.tick, Tick(3));
        assert_eq!(
            frame.mouse, [0.0; 2],
            "motion that is not finite is no motion"
        );
        let presses: Vec<(&str, f32, [f32; 2], u32, f32)> = frame
            .presses
            .iter()
            .map(|p| (p.action.as_str(), p.at, p.mouse, p.ticks_behind, p.alpha))
            .collect();
        assert_eq!(
            presses,
            [
                ("Fire", 0.5, [0.0; 2], 1, 1.0),
                ("Fire", 0.5, [0.0; 2], 4, 0.0),
                ("Jump", 0.5, [0.0; 2], 1, 1.0),
            ],
            "times never go back, the screen shows a tick that existed"
        );
        assert_eq!(frame.released.iter().collect::<Vec<_>>(), ["Fire"]);
        assert_eq!(frame.held.iter().collect::<Vec<_>>(), ["Walk"]);
        assert_eq!(
            frame
                .axes
                .iter()
                .map(|(a, v)| (a.as_str(), *v))
                .collect::<Vec<_>>(),
            [("MoveForward", 1.0)],
            "limited, and zeros (also from NaN and -0) dropped"
        );
        assert_eq!(
            frame
                .axes2
                .iter()
                .map(|(a, v)| (a.as_str(), *v))
                .collect::<Vec<_>>(),
            [("LookStick", [0.0, -1.0])],
            "no motion, so no Look; sticks limited"
        );
        assert!(round_trip(&frame).is_ok(), "a recording can hold it");
    }

    #[test]
    fn the_mouse_action_holds_the_mouse_motion() {
        let mut frame = InputFrame::empty(Tick(0));
        frame.mouse = [12.0, -3.0];
        frame.axes2.insert("LookStick".to_owned(), [0.5, 0.0]);
        let fixed = sanitized(frame.clone(), Tick(0), LOOK);
        assert_eq!(fixed.axis2("Look").to_array(), [12.0, -3.0], "added");
        assert_eq!(fixed.axis2("LookStick").to_array(), [0.5, 0.0]);
        let recording = round_trip(&fixed).expect("valid");
        assert_eq!(
            recording.frames,
            std::slice::from_ref(&fixed),
            "read back exactly"
        );

        frame.axes2.insert("Look".to_owned(), [1.0, 1.0]);
        assert_eq!(
            sanitized(frame.clone(), Tick(0), LOOK),
            fixed,
            "overwritten"
        );
        let without = sanitized(frame, Tick(0), None);
        assert_eq!(
            without.axis2("Look").to_array(),
            [1.0, 1.0],
            "without a mouse action Look is a stick position like any other"
        );
        assert_eq!(without.mouse, [12.0, -3.0]);
    }

    #[test]
    fn the_screen_is_never_more_behind_than_the_world_before_tick_zero() {
        let mut frame = InputFrame::empty(Tick(0));
        frame.presses.push(Press {
            ticks_behind: u32::MAX,
            ..Press::new("Fire")
        });
        let at_zero = sanitized(frame.clone(), Tick(0), LOOK);
        assert_eq!(at_zero.presses[0].ticks_behind, 1);
        let late = sanitized(frame, Tick(u64::MAX), LOOK);
        assert_eq!(late.presses[0].ticks_behind, u32::MAX, "no overflow");
    }

    #[test]
    fn frames_of_live_input_are_unchanged() {
        let mut input = InputAccumulator::new(fixtures::bindings());
        input.set_shown(Tick(1), 0.3);
        input.push_all([
            RawEvent::new(0.1, RawInput::motion(5.0, -1.5)),
            RawEvent::new(0.2, RawInput::key_down(Key::KeyW)),
            RawEvent::new(0.4, RawInput::mouse_down(MouseButton::Left)),
            RawEvent::new(0.5, RawInput::motion(0.25, 0.0)),
            RawEvent::new(0.6, RawInput::mouse_up(MouseButton::Left)),
            RawEvent::new(0.7, RawInput::Wheel { notches: -1.0 }),
        ]);
        let first = input.finish_tick(Tick(2));
        let second = input.finish_tick(Tick(3));
        for frame in [first, second, InputFrame::empty(Tick(3))] {
            let tick = frame.tick;
            assert_eq!(sanitized(frame.clone(), tick, LOOK), frame);
        }
        let repaired = sanitized(garbage(), Tick(3), LOOK);
        assert_eq!(
            sanitized(repaired.clone(), Tick(3), LOOK),
            repaired,
            "idempotent"
        );
    }
}
