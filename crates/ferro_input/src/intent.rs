//! What the input asks the controlled body to do in one tick, independent of the physics engine
//! (ADR-0052). `ferro_app` bridges it to the character controller of `ferro_physics`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::actions::{CROUCH, JUMP, MOVE_FORWARD, MOVE_RIGHT, WALK};
use crate::frame::InputFrame;

/// Movement asked for by one tick of input, read from the actions of [`crate::actions`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveIntent {
    /// [`MOVE_FORWARD`] in [-1, 1]: +1 forward, -1 back.
    pub forward: f32,
    /// [`MOVE_RIGHT`] in [-1, 1]: +1 right, -1 left.
    pub right: f32,
    /// [`JUMP`] was pressed during the tick (a wheel notch is a press too).
    pub jump: bool,
    /// [`CROUCH`] is held at the end of the tick.
    pub crouch: bool,
    /// [`WALK`] is held at the end of the tick.
    pub walk: bool,
    /// Yaw to move along, in degrees ([`crate::ViewAngles`] conventions: 0 looks along -Z,
    /// positive turns left); `ferro_physics` takes radians.
    pub yaw: f32,
}

impl MoveIntent {
    /// The movement `frame` asks for, along `yaw` degrees. Axes are limited to [-1, 1] and a
    /// value that is not finite counts as 0, whatever the source.
    pub fn from_frame(frame: &InputFrame, yaw: f32) -> Self {
        Self {
            forward: unit_axis(frame.axis(MOVE_FORWARD)),
            right: unit_axis(frame.axis(MOVE_RIGHT)),
            jump: frame.is_pressed(JUMP),
            crouch: frame.is_held(CROUCH),
            walk: frame.is_held(WALK),
            yaw,
        }
    }
}

/// `value` limited to [-1, 1]; 0 if it is not finite.
pub(crate) fn unit_axis(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;

    use super::MoveIntent;
    use crate::InputAccumulator;
    use crate::device::MouseButton;
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::{InputFrame, Press};
    use crate::key::Key;

    #[test]
    fn reads_the_documented_actions() {
        let mut input = InputAccumulator::new(fixtures::bindings());
        input.push_all([
            RawEvent::new(0.0, RawInput::key_down(Key::KeyW)),
            RawEvent::new(0.1, RawInput::key_down(Key::KeyA)),
            RawEvent::new(0.2, RawInput::key_down(Key::ShiftLeft)),
            RawEvent::new(0.3, RawInput::key_down(Key::ControlLeft)),
            RawEvent::new(0.4, RawInput::Wheel { notches: -1.0 }),
            RawEvent::new(0.5, RawInput::mouse_down(MouseButton::Left)),
        ]);
        let frame = input.finish_tick(Tick(0));
        let intent = MoveIntent::from_frame(&frame, 30.0);
        assert_eq!(
            intent,
            MoveIntent {
                forward: 1.0,
                right: -1.0,
                jump: true,
                crouch: true,
                walk: true,
                yaw: 30.0,
            },
            "a wheel notch jumps although Jump is never held"
        );

        let next = MoveIntent::from_frame(&input.finish_tick(Tick(1)), 30.0);
        assert!(!next.jump, "holding still does not jump again");
        assert!(next.walk && next.crouch && next.forward == 1.0);
    }

    #[test]
    fn a_held_jump_key_jumps_once() {
        let mut input = InputAccumulator::new(fixtures::bindings());
        input.push(RawEvent::new(0.5, RawInput::key_down(Key::Space)));
        assert!(MoveIntent::from_frame(&input.finish_tick(Tick(0)), 0.0).jump);
        assert!(!MoveIntent::from_frame(&input.finish_tick(Tick(1)), 0.0).jump);
    }

    #[test]
    fn a_tap_shorter_than_a_tick_does_not_crouch() {
        let mut frame = InputFrame::empty(Tick(2));
        frame.presses.push(Press::new("Crouch"));
        frame.released.insert("Crouch".to_owned());
        assert_eq!(
            MoveIntent::from_frame(&frame, 0.0),
            MoveIntent::default(),
            "pressed and released inside the tick: not held at its end"
        );
    }

    #[test]
    fn axes_from_any_source_stay_in_range() {
        let mut frame = InputFrame::empty(Tick(0));
        frame.axes.insert("MoveForward".to_owned(), 7.0);
        frame.axes.insert("MoveRight".to_owned(), f32::NAN);
        let intent = MoveIntent::from_frame(&frame, 0.0);
        assert_eq!((intent.forward, intent.right), (1.0, 0.0));
        frame.axes.insert("MoveForward".to_owned(), -0.25);
        frame.axes.insert("MoveRight".to_owned(), f32::NEG_INFINITY);
        let intent = MoveIntent::from_frame(&frame, 0.0);
        assert_eq!((intent.forward, intent.right), (-0.25, 0.0));
        assert_eq!(
            MoveIntent::from_frame(&InputFrame::default(), 12.0),
            MoveIntent {
                yaw: 12.0,
                ..MoveIntent::default()
            }
        );
    }

    #[test]
    fn serializes_as_plain_data() {
        let intent = MoveIntent {
            forward: 0.5,
            walk: true,
            yaw: 90.0,
            ..MoveIntent::default()
        };
        let json = serde_json::to_value(intent).expect("json");
        assert_eq!(
            json,
            serde_json::json!({
                "forward": 0.5, "right": 0.0, "jump": false, "crouch": false, "walk": true,
                "yaw": 90.0
            })
        );
        assert_eq!(
            serde_json::from_value::<MoveIntent>(json).expect("json"),
            intent
        );
    }
}
