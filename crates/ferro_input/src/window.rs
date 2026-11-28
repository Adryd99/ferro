//! Translation of winit 0.30 events into [`RawInput`]s (feature `window`).
//!
//! Only raw, unfiltered input is used: `DeviceEvent::MouseMotion` for mouse look (no
//! acceleration, no smoothing), `WindowEvent::KeyboardInput` by physical key (layout
//! independent, repeats dropped), `WindowEvent::MouseInput`, `WindowEvent::MouseWheel` and
//! `WindowEvent::Focused(false)`. `DeviceEvent::MouseWheel` is ignored so that the wheel is
//! not counted twice.
//!
//! The caller stamps each input with its time inside the tick ([`crate::RawEvent`]) and passes
//! device events only while the window has focus and the cursor is grabbed: winit delivers
//! them regardless of focus.

use winit::event::{
    DeviceEvent, ElementState, MouseButton as WinitMouseButton, MouseScrollDelta, WindowEvent,
};
use winit::keyboard::{KeyCode, PhysicalKey};

use crate::device::MouseButton;
use crate::event::RawInput;
use crate::key::{Key, with_key_names};

/// Pixels of a touchpad scroll (`MouseScrollDelta::PixelDelta`) that count as one wheel notch.
pub const PIXELS_PER_NOTCH: f64 = 100.0;

/// The raw input of a device event: raw mouse motion in counts, nothing else.
pub fn from_device_event(event: &DeviceEvent) -> Option<RawInput> {
    match event {
        DeviceEvent::MouseMotion { delta: (dx, dy) } => Some(RawInput::MouseMotion {
            dx: *dx as f32,
            dy: *dy as f32,
        }),
        _ => None,
    }
}

/// The raw input of a window event: keys, mouse buttons, wheel and focus loss.
pub fn from_window_event(event: &WindowEvent) -> Option<RawInput> {
    match event {
        WindowEvent::KeyboardInput { event, .. } => {
            from_key(event.physical_key, event.state, event.repeat)
        }
        WindowEvent::MouseInput { state, button, .. } => from_mouse_button(*button, *state),
        WindowEvent::MouseWheel { delta, .. } => from_scroll(*delta),
        WindowEvent::Focused(false) => Some(RawInput::FocusLost),
        _ => None,
    }
}

/// A key event by physical key; repeats and keys winit cannot identify give `None`.
pub fn from_key(key: PhysicalKey, state: ElementState, repeat: bool) -> Option<RawInput> {
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    let key = key_from_winit(code)?;
    match state {
        ElementState::Pressed if repeat => None,
        ElementState::Pressed => Some(RawInput::key_down(key)),
        ElementState::Released => Some(RawInput::key_up(key)),
    }
}

/// A mouse button event; buttons beyond the five named ones give `None`.
pub fn from_mouse_button(button: WinitMouseButton, state: ElementState) -> Option<RawInput> {
    let button = mouse_button_from_winit(button)?;
    Some(match state {
        ElementState::Pressed => RawInput::mouse_down(button),
        ElementState::Released => RawInput::mouse_up(button),
    })
}

/// A vertical scroll in wheel notches (positive away from the user); horizontal scrolling is
/// ignored and touchpad pixels are converted with [`PIXELS_PER_NOTCH`].
pub fn from_scroll(delta: MouseScrollDelta) -> Option<RawInput> {
    let notches = match delta {
        MouseScrollDelta::LineDelta(_, y) => y,
        MouseScrollDelta::PixelDelta(position) => (position.y / PIXELS_PER_NOTCH) as f32,
    };
    (notches != 0.0 && notches.is_finite()).then_some(RawInput::Wheel { notches })
}

/// The [`MouseButton`] of a winit mouse button.
pub fn mouse_button_from_winit(button: WinitMouseButton) -> Option<MouseButton> {
    match button {
        WinitMouseButton::Left => Some(MouseButton::Left),
        WinitMouseButton::Right => Some(MouseButton::Right),
        WinitMouseButton::Middle => Some(MouseButton::Middle),
        WinitMouseButton::Back => Some(MouseButton::Back),
        WinitMouseButton::Forward => Some(MouseButton::Forward),
        WinitMouseButton::Other(_) => None,
    }
}

macro_rules! winit_key_map {
    ($($name:ident),+ $(,)?) => {
        /// The [`Key`] of a winit key code (`None` for codes the table does not know).
        pub fn key_from_winit(code: KeyCode) -> Option<Key> {
            match code {
                $(KeyCode::$name => Some(Key::$name),)+
                _ => None,
            }
        }

        /// The winit key code of a [`Key`].
        pub fn key_to_winit(key: Key) -> KeyCode {
            match key {
                $(Key::$name => KeyCode::$name,)+
            }
        }
    };
}

with_key_names!(winit_key_map);

#[cfg(test)]
mod tests {
    use winit::dpi::PhysicalPosition;
    use winit::event::{
        DeviceEvent, DeviceId, ElementState, MouseButton as WinitMouseButton, MouseScrollDelta,
        TouchPhase, WindowEvent,
    };
    use winit::keyboard::{KeyCode, NativeKeyCode, PhysicalKey};

    use super::{
        from_device_event, from_key, from_scroll, from_window_event, key_from_winit, key_to_winit,
    };
    use crate::device::MouseButton;
    use crate::event::RawInput;
    use crate::key::Key;

    #[test]
    fn key_table_matches_winit_name_by_name() {
        for key in Key::ALL {
            let code = key_to_winit(*key);
            assert_eq!(format!("{code:?}"), key.name());
            assert_eq!(key_from_winit(code), Some(*key));
        }
    }

    #[test]
    fn keys_by_physical_position_without_repeats() {
        let w = PhysicalKey::Code(KeyCode::KeyW);
        assert_eq!(
            from_key(w, ElementState::Pressed, false),
            Some(RawInput::key_down(Key::KeyW))
        );
        assert_eq!(from_key(w, ElementState::Pressed, true), None, "repeat");
        assert_eq!(
            from_key(w, ElementState::Released, false),
            Some(RawInput::key_up(Key::KeyW))
        );
        let unknown = PhysicalKey::Unidentified(NativeKeyCode::Windows(0x1234));
        assert_eq!(from_key(unknown, ElementState::Pressed, false), None);
    }

    #[test]
    fn mouse_buttons_wheel_and_focus() {
        let device_id = DeviceId::dummy();
        let click = WindowEvent::MouseInput {
            device_id,
            state: ElementState::Pressed,
            button: WinitMouseButton::Left,
        };
        assert_eq!(
            from_window_event(&click),
            Some(RawInput::mouse_down(MouseButton::Left))
        );
        let release = WindowEvent::MouseInput {
            device_id,
            state: ElementState::Released,
            button: WinitMouseButton::Forward,
        };
        assert_eq!(
            from_window_event(&release),
            Some(RawInput::mouse_up(MouseButton::Forward))
        );
        let other = WindowEvent::MouseInput {
            device_id,
            state: ElementState::Pressed,
            button: WinitMouseButton::Other(9),
        };
        assert_eq!(from_window_event(&other), None);

        let wheel = WindowEvent::MouseWheel {
            device_id,
            delta: MouseScrollDelta::LineDelta(0.0, -1.0),
            phase: TouchPhase::Moved,
        };
        assert_eq!(
            from_window_event(&wheel),
            Some(RawInput::Wheel { notches: -1.0 })
        );
        assert_eq!(
            from_scroll(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
                0.0, 250.0
            ))),
            Some(RawInput::Wheel { notches: 2.5 })
        );
        assert_eq!(from_scroll(MouseScrollDelta::LineDelta(3.0, 0.0)), None);

        assert_eq!(
            from_window_event(&WindowEvent::Focused(false)),
            Some(RawInput::FocusLost)
        );
        assert_eq!(from_window_event(&WindowEvent::Focused(true)), None);
        assert_eq!(from_window_event(&WindowEvent::CloseRequested), None);
    }

    #[test]
    fn raw_mouse_motion_in_counts() {
        let motion = DeviceEvent::MouseMotion { delta: (3.0, -2.0) };
        assert_eq!(
            from_device_event(&motion),
            Some(RawInput::motion(3.0, -2.0))
        );
        let wheel = DeviceEvent::MouseWheel {
            delta: MouseScrollDelta::LineDelta(0.0, 1.0),
        };
        assert_eq!(
            from_device_event(&wheel),
            None,
            "the window event counts the wheel"
        );
    }
}
