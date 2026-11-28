//! Input actions, raw mouse, sensitivity conversion, input recording and replay.
//!
//! Layer 3 of the engine (ADR-0005): it depends only on `ferro_core`. The game never sees
//! keys, only **actions** declared in `input/bindings.ron` (design §8, ADR-0050):
//!
//! 1. the platform layer (feature `window` for winit, `gamepad` for gilrs) turns window and
//!    device events into [`RawEvent`]s, timestamped as a fraction of the open tick;
//! 2. an [`InputAccumulator`] applies the [`Bindings`] and closes each tick into an
//!    [`InputFrame`]: pressed/held/released actions, axis values, raw mouse counts and a
//!    sub-tick sample for every press: when it happened, the mouse motion before it and the
//!    frame on screen ([`Shown`], ADR-0009);
//! 3. the simulation reads the frame through an [`InputSource`], which can also be a replay of
//!    a recording ([`ReplaySource`]) or a script ([`ScriptedInput`]), so a session recorded on
//!    the player's PC replays identically in headless runs: recordings carry the tick rate and
//!    the [`LookSettings`] they were made with (ADR-0051).
//!
//! [`Sensitivity`] converts degrees per count, cm/360 and the Valorant and CS2 presets;
//! [`ViewAngles::rotated`] and [`render_view`] turn mouse counts into yaw and pitch, inside
//! the tick and between ticks. Nothing here reads a clock or iterates a hash map.

#[cfg(feature = "gamepad")]
pub mod gamepad;
#[cfg(feature = "window")]
pub mod window;

mod accumulator;
mod bindings;
mod device;
mod event;
mod file;
#[cfg(test)]
mod fixtures;
mod frame;
mod key;
mod locate;
mod recording;
mod replay;
mod ron_text;
mod script;
mod sensitivity;
mod source;
mod suggest;
mod view;

pub use accumulator::InputAccumulator;
pub use bindings::{
    Action, ActionDecl, ActionKind, Binding, BindingDecl, Bindings, BindingsFile, InputDecl,
};
pub use device::{
    ButtonInput, GamepadAxis, GamepadButton, GamepadStick, Input, MouseButton, WheelDirection,
};
pub use event::{RawEvent, RawInput};
pub use file::FileError;
pub use frame::{InputFrame, Press, Shown};
pub use key::{Key, UnknownKey};
pub use recording::{AllFrames, FORMAT_VERSION, InputRecorder, InputRecording, RecordError};
pub use replay::ReplaySource;
pub use script::{FIRE, ScriptedInput};
pub use sensitivity::{
    CS2_DEGREES_PER_COUNT, Sensitivity, SensitivityError, SensitivitySetting,
    VALORANT_DEGREES_PER_COUNT,
};
pub use source::InputSource;
pub use view::{DEFAULT_MAX_PITCH, LookSettings, ViewAngles, render_view};
