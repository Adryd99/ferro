//! Translation of gilrs gamepad events into [`RawInput`]s (feature `gamepad`, not default).
//!
//! A minimal mapping: buttons and axes by their gilrs names, axis values in [-1, 1] after the
//! default gilrs filters (dead zone, jitter), every connected gamepad merged into one. Analog
//! button values (`ButtonChanged`) are ignored: a trigger is pressed past gilrs' threshold.
//! Bindings decide which actions the buttons, axes and sticks drive.

use gilrs::{Axis, Button, EventType, Gilrs};
use thiserror::Error;

use crate::device::{GamepadAxis, GamepadButton};
use crate::event::RawInput;

/// The raw input of a gilrs event, if it is a button, an axis or a disconnection.
pub fn from_gilrs_event(event: &EventType) -> Option<RawInput> {
    match *event {
        EventType::ButtonPressed(button, _) => {
            button_from_gilrs(button).map(RawInput::gamepad_down)
        }
        EventType::ButtonReleased(button, _) => button_from_gilrs(button).map(RawInput::gamepad_up),
        EventType::AxisChanged(axis, value, _) => {
            axis_from_gilrs(axis).map(|axis| RawInput::GamepadAxis { axis, value })
        }
        EventType::Disconnected => Some(RawInput::GamepadDisconnected),
        _ => None,
    }
}

/// The [`GamepadButton`] of a gilrs button (`None` for `Unknown`).
pub fn button_from_gilrs(button: Button) -> Option<GamepadButton> {
    Some(match button {
        Button::South => GamepadButton::South,
        Button::East => GamepadButton::East,
        Button::North => GamepadButton::North,
        Button::West => GamepadButton::West,
        Button::C => GamepadButton::C,
        Button::Z => GamepadButton::Z,
        Button::LeftTrigger => GamepadButton::LeftTrigger,
        Button::LeftTrigger2 => GamepadButton::LeftTrigger2,
        Button::RightTrigger => GamepadButton::RightTrigger,
        Button::RightTrigger2 => GamepadButton::RightTrigger2,
        Button::Select => GamepadButton::Select,
        Button::Start => GamepadButton::Start,
        Button::Mode => GamepadButton::Mode,
        Button::LeftThumb => GamepadButton::LeftThumb,
        Button::RightThumb => GamepadButton::RightThumb,
        Button::DPadUp => GamepadButton::DPadUp,
        Button::DPadDown => GamepadButton::DPadDown,
        Button::DPadLeft => GamepadButton::DPadLeft,
        Button::DPadRight => GamepadButton::DPadRight,
        Button::Unknown => return None,
    })
}

/// The gilrs button of a [`GamepadButton`].
pub fn button_to_gilrs(button: GamepadButton) -> Button {
    match button {
        GamepadButton::South => Button::South,
        GamepadButton::East => Button::East,
        GamepadButton::North => Button::North,
        GamepadButton::West => Button::West,
        GamepadButton::C => Button::C,
        GamepadButton::Z => Button::Z,
        GamepadButton::LeftTrigger => Button::LeftTrigger,
        GamepadButton::LeftTrigger2 => Button::LeftTrigger2,
        GamepadButton::RightTrigger => Button::RightTrigger,
        GamepadButton::RightTrigger2 => Button::RightTrigger2,
        GamepadButton::Select => Button::Select,
        GamepadButton::Start => Button::Start,
        GamepadButton::Mode => Button::Mode,
        GamepadButton::LeftThumb => Button::LeftThumb,
        GamepadButton::RightThumb => Button::RightThumb,
        GamepadButton::DPadUp => Button::DPadUp,
        GamepadButton::DPadDown => Button::DPadDown,
        GamepadButton::DPadLeft => Button::DPadLeft,
        GamepadButton::DPadRight => Button::DPadRight,
    }
}

/// The [`GamepadAxis`] of a gilrs axis (`None` for `Unknown`).
pub fn axis_from_gilrs(axis: Axis) -> Option<GamepadAxis> {
    Some(match axis {
        Axis::LeftStickX => GamepadAxis::LeftStickX,
        Axis::LeftStickY => GamepadAxis::LeftStickY,
        Axis::LeftZ => GamepadAxis::LeftZ,
        Axis::RightStickX => GamepadAxis::RightStickX,
        Axis::RightStickY => GamepadAxis::RightStickY,
        Axis::RightZ => GamepadAxis::RightZ,
        Axis::DPadX => GamepadAxis::DPadX,
        Axis::DPadY => GamepadAxis::DPadY,
        Axis::Unknown => return None,
    })
}

/// The gilrs axis of a [`GamepadAxis`].
pub fn axis_to_gilrs(axis: GamepadAxis) -> Axis {
    match axis {
        GamepadAxis::LeftStickX => Axis::LeftStickX,
        GamepadAxis::LeftStickY => Axis::LeftStickY,
        GamepadAxis::LeftZ => Axis::LeftZ,
        GamepadAxis::RightStickX => Axis::RightStickX,
        GamepadAxis::RightStickY => Axis::RightStickY,
        GamepadAxis::RightZ => Axis::RightZ,
        GamepadAxis::DPadX => Axis::DPadX,
        GamepadAxis::DPadY => Axis::DPadY,
    }
}

/// Why the gamepad backend could not start.
#[derive(Debug, Error)]
pub enum GamepadError {
    /// gilrs has no backend for this platform.
    #[error("gamepads are not supported on this platform")]
    Unsupported,
    /// The platform backend failed to start.
    #[error("cannot start the gamepad backend: {0}")]
    Backend(String),
}

/// The gamepads attached to the machine, read through gilrs.
#[derive(Debug)]
pub struct Gamepads {
    gilrs: Gilrs,
}

impl Gamepads {
    /// Starts the gamepad backend.
    pub fn new() -> Result<Self, GamepadError> {
        match Gilrs::new() {
            Ok(gilrs) => Ok(Self { gilrs }),
            Err(gilrs::Error::NotImplemented(_)) => Err(GamepadError::Unsupported),
            Err(err) => Err(GamepadError::Backend(err.to_string())),
        }
    }

    /// The next gamepad input waiting, if any; never blocks. Events that are not buttons,
    /// axes or disconnections are skipped.
    pub fn next_input(&mut self) -> Option<RawInput> {
        while let Some(event) = self.gilrs.next_event() {
            if let Some(input) = from_gilrs_event(&event.event) {
                return Some(input);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use gilrs::{Axis, Button, EventType};

    use super::{
        axis_from_gilrs, axis_to_gilrs, button_from_gilrs, button_to_gilrs, from_gilrs_event,
    };
    use crate::device::{GamepadAxis, GamepadButton};
    use crate::event::RawInput;

    #[test]
    fn buttons_and_axes_keep_gilrs_names() {
        let buttons = [
            GamepadButton::South,
            GamepadButton::East,
            GamepadButton::North,
            GamepadButton::West,
            GamepadButton::C,
            GamepadButton::Z,
            GamepadButton::LeftTrigger,
            GamepadButton::LeftTrigger2,
            GamepadButton::RightTrigger,
            GamepadButton::RightTrigger2,
            GamepadButton::Select,
            GamepadButton::Start,
            GamepadButton::Mode,
            GamepadButton::LeftThumb,
            GamepadButton::RightThumb,
            GamepadButton::DPadUp,
            GamepadButton::DPadDown,
            GamepadButton::DPadLeft,
            GamepadButton::DPadRight,
        ];
        for button in buttons {
            let gilrs = button_to_gilrs(button);
            assert_eq!(format!("{gilrs:?}"), format!("{button:?}"));
            assert_eq!(button_from_gilrs(gilrs), Some(button));
        }
        assert_eq!(button_from_gilrs(Button::Unknown), None);
        let axes = [
            GamepadAxis::LeftStickX,
            GamepadAxis::LeftStickY,
            GamepadAxis::LeftZ,
            GamepadAxis::RightStickX,
            GamepadAxis::RightStickY,
            GamepadAxis::RightZ,
            GamepadAxis::DPadX,
            GamepadAxis::DPadY,
        ];
        for axis in axes {
            let gilrs = axis_to_gilrs(axis);
            assert_eq!(format!("{gilrs:?}"), format!("{axis:?}"));
            assert_eq!(axis_from_gilrs(gilrs), Some(axis));
        }
        assert_eq!(axis_from_gilrs(Axis::Unknown), None);
    }

    #[test]
    fn only_buttons_axes_and_disconnections_matter() {
        assert_eq!(
            from_gilrs_event(&EventType::Disconnected),
            Some(RawInput::GamepadDisconnected)
        );
        for event in [
            EventType::Connected,
            EventType::Dropped,
            EventType::ForceFeedbackEffectCompleted,
        ] {
            assert_eq!(from_gilrs_event(&event), None, "{event:?}");
        }
    }
}
