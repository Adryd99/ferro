//! Raw input events: what the platform reports, before bindings turn it into actions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::device::{ButtonInput, GamepadAxis, GamepadButton, MouseButton};
use crate::key::Key;

/// One raw input event, timestamped within the open tick (ADR-0050).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawEvent {
    /// Fraction of the open tick elapsed when the event happened: 0 at the tick start, 1 at its
    /// end. The caller computes it from its own clock (`ferro_input` never reads the time);
    /// events are pushed in chronological order and the push order is authoritative.
    pub at: f32,
    /// What happened.
    pub input: RawInput,
}

impl RawEvent {
    /// An event at fraction `at` of the open tick.
    pub fn new(at: f32, input: RawInput) -> Self {
        Self { at, input }
    }
}

/// What the platform reported, independent of the window library.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum RawInput {
    /// A key or button went down.
    Pressed(ButtonInput),
    /// A key or button went up.
    Released(ButtonInput),
    /// Raw mouse motion in counts (x to the right, y down), without acceleration or smoothing.
    MouseMotion {
        /// Horizontal counts.
        dx: f32,
        /// Vertical counts.
        dy: f32,
    },
    /// Mouse wheel rotation in notches: positive away from the user (up).
    Wheel {
        /// Notches, possibly fractional on high-resolution wheels.
        notches: f32,
    },
    /// New position of a gamepad axis, in [-1, 1].
    GamepadAxis {
        /// The axis.
        axis: GamepadAxis,
        /// Its new value.
        value: f32,
    },
    /// The window lost focus: every key and button is released and every axis centered.
    FocusLost,
    /// A gamepad was disconnected: gamepad buttons are released and gamepad axes centered.
    GamepadDisconnected,
}

impl RawInput {
    /// A key went down.
    pub fn key_down(key: Key) -> Self {
        Self::Pressed(ButtonInput::Key(key))
    }

    /// A key went up.
    pub fn key_up(key: Key) -> Self {
        Self::Released(ButtonInput::Key(key))
    }

    /// A mouse button went down.
    pub fn mouse_down(button: MouseButton) -> Self {
        Self::Pressed(ButtonInput::Mouse(button))
    }

    /// A mouse button went up.
    pub fn mouse_up(button: MouseButton) -> Self {
        Self::Released(ButtonInput::Mouse(button))
    }

    /// A gamepad button went down.
    pub fn gamepad_down(button: GamepadButton) -> Self {
        Self::Pressed(ButtonInput::Gamepad(button))
    }

    /// A gamepad button went up.
    pub fn gamepad_up(button: GamepadButton) -> Self {
        Self::Released(ButtonInput::Gamepad(button))
    }

    /// Raw mouse motion in counts.
    pub fn motion(dx: f32, dy: f32) -> Self {
        Self::MouseMotion { dx, dy }
    }
}

#[cfg(test)]
mod tests {
    use super::{RawEvent, RawInput};
    use crate::device::{ButtonInput, MouseButton};
    use crate::key::Key;

    #[test]
    fn events_serialize_for_raw_logs() {
        let event = RawEvent::new(0.25, RawInput::key_down(Key::KeyW));
        let json = serde_json::to_string(&event).expect("json");
        assert_eq!(json, r#"{"at":0.25,"input":{"Pressed":{"Key":"KeyW"}}}"#);
        assert_eq!(
            serde_json::from_str::<RawEvent>(&json).expect("parse back"),
            event
        );
        assert_eq!(
            RawInput::mouse_up(MouseButton::Left),
            RawInput::Released(ButtonInput::Mouse(MouseButton::Left))
        );
        assert!(
            serde_json::from_str::<RawInput>(r#"{"MouseMotion":{"dx":1.0,"dy":2.0,"dz":3.0}}"#)
                .is_err(),
            "unknown fields are rejected"
        );
    }
}
