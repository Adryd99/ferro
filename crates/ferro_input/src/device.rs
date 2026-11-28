//! Mouse and gamepad elements, and the typed inputs a binding can listen to.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::key::Key;

/// A mouse button (names as in winit).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum MouseButton {
    /// Primary button.
    Left,
    /// Secondary button.
    Right,
    /// Wheel button.
    Middle,
    /// Side button "back" (often mouse 4).
    Back,
    /// Side button "forward" (often mouse 5).
    Forward,
}

/// A direction of the mouse wheel.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum WheelDirection {
    /// Wheel rotated away from the user (scroll up).
    Up,
    /// Wheel rotated towards the user (scroll down).
    Down,
}

/// A gamepad button (names as in gilrs).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum GamepadButton {
    /// Bottom face button (A on Xbox, cross on PlayStation).
    South,
    /// Right face button (B, circle).
    East,
    /// Top face button (Y, triangle).
    North,
    /// Left face button (X, square).
    West,
    /// Extra face button C, on gamepads that have one.
    C,
    /// Extra face button Z, on gamepads that have one.
    Z,
    /// Left shoulder button (LB, L1).
    LeftTrigger,
    /// Left trigger (LT, L2), as a button.
    LeftTrigger2,
    /// Right shoulder button (RB, R1).
    RightTrigger,
    /// Right trigger (RT, R2), as a button.
    RightTrigger2,
    /// Select, back or share button.
    Select,
    /// Start, menu or options button.
    Start,
    /// Guide or home button.
    Mode,
    /// Left stick pressed.
    LeftThumb,
    /// Right stick pressed.
    RightThumb,
    /// D-pad up.
    DPadUp,
    /// D-pad down.
    DPadDown,
    /// D-pad left.
    DPadLeft,
    /// D-pad right.
    DPadRight,
}

/// A gamepad axis (names as in gilrs), with values in [-1, 1]; stick up is positive Y.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum GamepadAxis {
    /// Left stick, horizontal (right is positive).
    LeftStickX,
    /// Left stick, vertical (up is positive).
    LeftStickY,
    /// Left analog trigger or third axis of the left stick.
    LeftZ,
    /// Right stick, horizontal (right is positive).
    RightStickX,
    /// Right stick, vertical (up is positive).
    RightStickY,
    /// Right analog trigger or third axis of the right stick.
    RightZ,
    /// D-pad as an axis, horizontal.
    DPadX,
    /// D-pad as an axis, vertical.
    DPadY,
}

/// A gamepad stick, read as two axes at once.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum GamepadStick {
    /// The left stick.
    Left,
    /// The right stick.
    Right,
}

impl GamepadStick {
    /// The horizontal and vertical axes of this stick.
    pub fn axes(self) -> (GamepadAxis, GamepadAxis) {
        match self {
            Self::Left => (GamepadAxis::LeftStickX, GamepadAxis::LeftStickY),
            Self::Right => (GamepadAxis::RightStickX, GamepadAxis::RightStickY),
        }
    }
}

/// An input that is either down or up: a key, a mouse button or a gamepad button.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum ButtonInput {
    /// A keyboard key.
    Key(Key),
    /// A mouse button.
    Mouse(MouseButton),
    /// A gamepad button.
    Gamepad(GamepadButton),
}

impl ButtonInput {
    /// True for gamepad buttons.
    pub fn is_gamepad(self) -> bool {
        matches!(self, Self::Gamepad(_))
    }
}

/// What a binding listens to, after validation (the file form is [`crate::InputDecl`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Input {
    /// A keyboard key.
    Key(Key),
    /// A mouse button.
    MouseButton(MouseButton),
    /// Raw mouse motion, in counts.
    MouseMotion,
    /// One direction of the mouse wheel: each notch is a press and a release.
    Wheel(WheelDirection),
    /// A gamepad button.
    GamepadButton(GamepadButton),
    /// A gamepad axis.
    GamepadAxis(GamepadAxis),
    /// A gamepad stick (both of its axes).
    GamepadStick(GamepadStick),
}

impl Input {
    /// The button this input is, for keys, mouse buttons and gamepad buttons.
    pub fn as_button(self) -> Option<ButtonInput> {
        match self {
            Self::Key(key) => Some(ButtonInput::Key(key)),
            Self::MouseButton(button) => Some(ButtonInput::Mouse(button)),
            Self::GamepadButton(button) => Some(ButtonInput::Gamepad(button)),
            Self::MouseMotion | Self::Wheel(_) | Self::GamepadAxis(_) | Self::GamepadStick(_) => {
                None
            }
        }
    }
}

impl From<ButtonInput> for Input {
    fn from(button: ButtonInput) -> Self {
        match button {
            ButtonInput::Key(key) => Self::Key(key),
            ButtonInput::Mouse(button) => Self::MouseButton(button),
            ButtonInput::Gamepad(button) => Self::GamepadButton(button),
        }
    }
}

impl fmt::Display for Input {
    /// The input as written in `bindings.ron`: `Key("KeyW")`, `MouseButton(Left)`, ...
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(key) => write!(f, "Key(\"{key}\")"),
            Self::MouseButton(button) => write!(f, "MouseButton({button:?})"),
            Self::MouseMotion => f.write_str("MouseMotion"),
            Self::Wheel(direction) => write!(f, "Wheel({direction:?})"),
            Self::GamepadButton(button) => write!(f, "GamepadButton({button:?})"),
            Self::GamepadAxis(axis) => write!(f, "GamepadAxis({axis:?})"),
            Self::GamepadStick(stick) => write!(f, "GamepadStick({stick:?})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ButtonInput, GamepadAxis, GamepadStick, Input, MouseButton, WheelDirection};
    use crate::key::Key;

    #[test]
    fn inputs_print_in_file_syntax() {
        assert_eq!(Input::Key(Key::KeyW).to_string(), "Key(\"KeyW\")");
        assert_eq!(
            Input::MouseButton(MouseButton::Left).to_string(),
            "MouseButton(Left)"
        );
        assert_eq!(Input::MouseMotion.to_string(), "MouseMotion");
        assert_eq!(
            Input::Wheel(WheelDirection::Down).to_string(),
            "Wheel(Down)"
        );
        assert_eq!(
            Input::GamepadStick(GamepadStick::Right).to_string(),
            "GamepadStick(Right)"
        );
    }

    #[test]
    fn buttons_convert_both_ways() {
        let button = ButtonInput::Key(Key::Space);
        assert_eq!(Input::from(button).as_button(), Some(button));
        assert_eq!(Input::MouseMotion.as_button(), None);
        assert_eq!(
            GamepadStick::Left.axes(),
            (GamepadAxis::LeftStickX, GamepadAxis::LeftStickY)
        );
        assert!(ButtonInput::Gamepad(super::GamepadButton::South).is_gamepad());
    }
}
