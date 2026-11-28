//! Input recordings (`recordings/*.input.ron`): a header and sparse per-tick frames (ADR-0051).
//!
//! The same format holds sessions recorded on the player's PC, scripted test input
//! ([`crate::ScriptedInput`]) and bot input; [`crate::ReplaySource`] plays any of them back.

mod check;

use std::path::Path;

use ferro_core::{Diagnostic, Tick, TickRate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bindings::Bindings;
use crate::file::{self, FileError};
use crate::frame::InputFrame;
use crate::locate::FieldIndex;

/// Version of the recording format written by this build.
pub const FORMAT_VERSION: u32 = 1;

/// A recorded, scripted or bot input session.
///
/// `frames` holds only the ticks whose frame differs from the previous frame carried over
/// ([`InputFrame::carried_over`]); [`InputRecording::frame`] rebuilds any tick exactly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputRecording {
    /// Format version ([`FORMAT_VERSION`]).
    pub version: u32,
    /// Ticks per second of the session; a replay must run at the same rate.
    pub tick_rate: TickRate,
    /// [`Bindings::hash`] of the bindings the session was made with.
    pub bindings_hash: String,
    /// Length of the session in ticks: every frame has `tick < ticks`.
    pub ticks: u64,
    /// The stored frames, by strictly increasing tick.
    pub frames: Vec<InputFrame>,
}

impl InputRecording {
    /// An empty session (zero ticks) at `tick_rate`, made with the bindings of `bindings_hash`.
    pub fn new(tick_rate: TickRate, bindings_hash: impl Into<String>) -> Self {
        Self {
            version: FORMAT_VERSION,
            tick_rate,
            bindings_hash: bindings_hash.into(),
            ticks: 0,
            frames: Vec::new(),
        }
    }

    /// Parses and checks the text of a recording; `file` names it in diagnostics. Axis values
    /// of 0 are dropped (frames omit them).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let mut recording: Self = ferro_core::from_ron(text, file).map_err(|d| vec![d])?;
        for frame in &mut recording.frames {
            frame.axes.retain(|_, value| *value != 0.0);
            frame.axes2.retain(|_, value| *value != [0.0; 2]);
        }
        let problems = check::structure(&recording, file, Some(&FieldIndex::scan(text)));
        if problems.is_empty() {
            Ok(recording)
        } else {
            Err(problems)
        }
    }

    /// Reads and checks a recording file.
    pub fn load(path: &Path) -> Result<Self, FileError> {
        let text = file::read(path)?;
        Self::from_ron(&text, &file::label(path)).map_err(|diagnostics| FileError::Invalid {
            path: path.to_owned(),
            diagnostics,
        })
    }

    /// The recording as RON text: header fields, then one frame per line.
    pub fn to_ron(&self) -> Result<String, Diagnostic> {
        crate::ron_text::write(self, "InputRecording", 2)
    }

    /// Writes the recording to `path`, creating its folder if needed.
    pub fn save(&self, path: &Path) -> Result<(), FileError> {
        let text = self.to_ron().map_err(|diagnostic| FileError::Serialize {
            path: path.to_owned(),
            diagnostic,
        })?;
        file::write(path, &text)
    }

    /// Checks a recording built in code the way [`InputRecording::from_ron`] checks a file:
    /// supported version, frames in order and inside `ticks`, sub-tick samples in range,
    /// finite numbers, non-empty action names.
    pub fn validate(&self, file: &str) -> Result<(), Vec<Diagnostic>> {
        let problems = check::structure(self, file, None);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    /// Whether `bindings` at `tick_rate` can replay this recording: errors for a different
    /// tick rate and for actions that are unknown or of another kind; a warning when the
    /// bindings hash differs (recordings hold actions, not keys, so a remap is harmless).
    pub fn check(&self, bindings: &Bindings, tick_rate: TickRate) -> Vec<Diagnostic> {
        check::compatibility(self, bindings, tick_rate)
    }

    /// The input of `tick`: the stored frame, or the last stored frame before it carried over;
    /// `None` at or after the end of the session.
    pub fn frame(&self, tick: Tick) -> Option<InputFrame> {
        if tick.0 >= self.ticks {
            return None;
        }
        Some(
            match self.frames.binary_search_by_key(&tick, |frame| frame.tick) {
                Ok(index) => self.frames[index].clone(),
                Err(0) => InputFrame::empty(tick),
                Err(index) => self.frames[index - 1].carried_over(tick),
            },
        )
    }

    /// Every frame of the session, from tick 0 to `ticks - 1`.
    pub fn all_frames(&self) -> AllFrames<'_> {
        AllFrames {
            recording: self,
            next_tick: 0,
            next_stored: 0,
            last_stored: None,
        }
    }
}

/// Iterator over every tick of a recording, rebuilding the frames that are not stored.
#[derive(Debug, Clone)]
pub struct AllFrames<'a> {
    recording: &'a InputRecording,
    next_tick: u64,
    next_stored: usize,
    last_stored: Option<&'a InputFrame>,
}

impl Iterator for AllFrames<'_> {
    type Item = InputFrame;

    fn next(&mut self) -> Option<InputFrame> {
        if self.next_tick >= self.recording.ticks {
            return None;
        }
        let tick = Tick(self.next_tick);
        self.next_tick += 1;
        match self.recording.frames.get(self.next_stored) {
            Some(stored) if stored.tick == tick => {
                self.next_stored += 1;
                self.last_stored = Some(stored);
                Some(stored.clone())
            }
            _ => Some(match self.last_stored {
                Some(stored) => stored.carried_over(tick),
                None => InputFrame::empty(tick),
            }),
        }
    }
}

/// A frame given to [`InputRecorder::record`] out of order.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("input frame for tick {} recorded out of order: expected tick {}", found.0, expected.0)]
pub struct RecordError {
    /// The tick the recorder expected next.
    pub expected: Tick,
    /// The tick of the frame it was given.
    pub found: Tick,
}

/// Builds a sparse [`InputRecording`] from the frames of a session, one tick after the other
/// from tick 0, keeping only the frames that differ from the previous one carried over.
#[derive(Debug, Clone)]
pub struct InputRecorder {
    recording: InputRecording,
}

impl InputRecorder {
    /// A recorder for a session at `tick_rate` with `bindings`.
    pub fn new(tick_rate: TickRate, bindings: &Bindings) -> Self {
        Self::with_hash(tick_rate, bindings.hash())
    }

    /// A recorder for a session whose bindings hash is already known.
    pub fn with_hash(tick_rate: TickRate, bindings_hash: impl Into<String>) -> Self {
        Self {
            recording: InputRecording::new(tick_rate, bindings_hash),
        }
    }

    /// Adds the frame of the next tick.
    pub fn record(&mut self, frame: &InputFrame) -> Result<(), RecordError> {
        let expected = Tick(self.recording.ticks);
        if frame.tick != expected {
            return Err(RecordError {
                expected,
                found: frame.tick,
            });
        }
        // A frame that is not stored carries the state of the last stored one, so the last
        // stored frame is always the state of the previous tick.
        let empty = InputFrame::default();
        let previous = self.recording.frames.last().unwrap_or(&empty);
        if !frame.continues(previous) {
            self.recording.frames.push(frame.clone());
        }
        self.recording.ticks += 1;
        Ok(())
    }

    /// Number of ticks recorded so far.
    pub fn ticks(&self) -> u64 {
        self.recording.ticks
    }

    /// The recording so far.
    pub fn recording(&self) -> &InputRecording {
        &self.recording
    }

    /// Ends the session and returns its recording.
    pub fn finish(self) -> InputRecording {
        self.recording
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::{InputRecorder, InputRecording, RecordError};
    use crate::accumulator::InputAccumulator;
    use crate::device::{GamepadAxis, MouseButton};
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::InputFrame;
    use crate::key::Key;

    /// A short session driven through the accumulator: walk, look around, click twice.
    fn session() -> Vec<InputFrame> {
        let mut input = InputAccumulator::new(fixtures::bindings());
        let mut frames = Vec::new();
        for tick in 0..300_u64 {
            let t = tick as f32;
            match tick {
                5 => input.push(RawEvent::new(0.3, RawInput::key_down(Key::KeyW))),
                40..=80 => {
                    input.push(RawEvent::new(0.1, RawInput::motion(t * 0.37, -(t % 7.0))));
                    if tick == 60 {
                        input.set_render_alpha(1.0 / 3.0);
                        input.push(RawEvent::new(0.45, RawInput::mouse_down(MouseButton::Left)));
                        input.push(RawEvent::new(0.5, RawInput::motion(0.1, 0.2)));
                        input.push(RawEvent::new(0.9, RawInput::mouse_up(MouseButton::Left)));
                    }
                }
                120 => input.push(RawEvent::new(0.0, RawInput::key_up(Key::KeyW))),
                150 => input.push(RawEvent::new(
                    0.7,
                    RawInput::GamepadAxis {
                        axis: GamepadAxis::RightStickX,
                        value: 0.123_456_7,
                    },
                )),
                200 => input.push(RawEvent::new(0.2, RawInput::Wheel { notches: -1.0 })),
                _ => {}
            }
            frames.push(input.finish_tick(Tick(tick)));
        }
        frames
    }

    fn record(frames: &[InputFrame]) -> InputRecording {
        let mut recorder = InputRecorder::new(TickRate::DEFAULT, &fixtures::bindings());
        for frame in frames {
            recorder.record(frame).expect("in order");
        }
        recorder.finish()
    }

    #[test]
    fn stores_only_the_ticks_that_change() {
        let recording = record(&session());
        let stored: Vec<u64> = recording.frames.iter().map(|f| f.tick.0).collect();
        let mut expected = vec![5];
        expected.extend(40..=81); // Mouse motion every tick, then Look returns to zero.
        expected.extend([120, 150, 200]);
        assert_eq!(stored, expected);
        assert_eq!(recording.ticks, 300);
    }

    #[test]
    fn round_trips_through_text_exactly() {
        let frames = session();
        let recording = record(&frames);
        let text = recording.to_ron().expect("serialize");
        assert!(text.starts_with("InputRecording(\n    version: 1,\n    tick_rate: 128,\n"));
        assert!(
            text.contains("\n        (tick: 5, axes: {\"MoveForward\": 1.0}),\n"),
            "one frame per line:\n{}",
            &text[..400.min(text.len())]
        );
        let parsed = InputRecording::from_ron(&text, "recordings/a.input.ron").expect("valid");
        assert_eq!(parsed, recording);
        let replayed: Vec<InputFrame> = parsed.all_frames().collect();
        assert_eq!(replayed, frames, "every tick rebuilt exactly");
        for frame in &frames {
            assert_eq!(parsed.frame(frame.tick).as_ref(), Some(frame));
        }
        assert_eq!(parsed.frame(Tick(300)), None);
        assert_eq!(parsed.to_ron().expect("serialize"), text, "stable text");
    }

    #[test]
    fn floats_round_trip_bit_for_bit() {
        let mut frame = InputFrame::empty(Tick(0));
        let values = [
            0.1_f32,
            1.0 / 3.0,
            1.0e-7,
            123_456.79,
            -2.5e-38,
            f32::MAX,
            -0.0,
        ];
        for (i, value) in values.iter().enumerate() {
            frame.axes.insert(format!("A{i}"), *value);
        }
        frame.axes.retain(|_, v| *v != 0.0);
        frame.mouse = [f32::MIN_POSITIVE, -16_777_216.0];
        let recording = record(&[frame.clone()]);
        let parsed =
            InputRecording::from_ron(&recording.to_ron().expect("ron"), "a.ron").expect("valid");
        let back = &parsed.frames[0];
        for (name, value) in &frame.axes {
            assert_eq!(back.axes[name].to_bits(), value.to_bits(), "{name}");
        }
        assert_eq!(back.mouse.map(f32::to_bits), frame.mouse.map(f32::to_bits));
    }

    #[test]
    fn recorder_requires_consecutive_ticks() {
        let mut recorder = InputRecorder::with_hash(TickRate::DEFAULT, "0000000000000000");
        recorder.record(&InputFrame::empty(Tick(0))).expect("first");
        let err = recorder
            .record(&InputFrame::empty(Tick(2)))
            .expect_err("gap");
        assert_eq!(
            err,
            RecordError {
                expected: Tick(1),
                found: Tick(2)
            }
        );
        assert_eq!(
            err.to_string(),
            "input frame for tick 2 recorded out of order: expected tick 1"
        );
        assert_eq!(recorder.ticks(), 1);
        assert!(
            recorder.recording().frames.is_empty(),
            "an idle tick is not stored"
        );
    }

    #[test]
    fn save_and_load() {
        let recording = record(&session());
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("recordings").join("session.input.ron");
        recording.save(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(!text.contains('\r'), "LF line endings on every platform");
        assert_eq!(InputRecording::load(&path).expect("load"), recording);
    }
}
