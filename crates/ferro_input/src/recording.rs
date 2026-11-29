//! Input recordings (`recordings/*.input.ron`): a header and sparse per-tick frames (ADR-0051).
//!
//! The same format holds sessions recorded on the player's PC, scripted test input
//! ([`crate::ScriptedInput`]) and bot input; [`crate::ReplaySource`] plays any of them back.

mod check;

use std::path::Path;

use ferro_core::{Diagnostic, RonSlice, Tick, TickRate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bindings::Bindings;
use crate::file::{self, FileError};
use crate::frame::InputFrame;
use crate::view::LookSettings;

/// Version of the recording format written by this build.
pub const FORMAT_VERSION: u32 = 1;

/// A recorded, scripted or bot input session.
///
/// `frames` holds only the ticks whose frame differs from the previous frame carried over
/// ([`InputFrame::carried_over`]); [`InputRecording::frame`] rebuilds any tick exactly. The
/// header holds everything else that turns the frames into the same simulation: tick rate,
/// which action followed the mouse and the look settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputRecording {
    /// Format version ([`FORMAT_VERSION`]).
    pub version: u32,
    /// Ticks per second of the session; a replay must run at the same rate.
    pub tick_rate: TickRate,
    /// [`Bindings::hash`] of the bindings the session was made with.
    pub bindings_hash: String,
    /// The `Axis2` action the bindings drove with `MouseMotion` ([`Bindings::mouse_motion_action`]):
    /// its value is the tick's mouse motion, so a tick without motion does not keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_motion_action: Option<String>,
    /// How mouse counts turned the view: a replay must use the same settings.
    pub look: LookSettings,
    /// Length of the session in ticks: every frame has `tick < ticks`.
    pub ticks: u64,
    /// The stored frames, by strictly increasing tick.
    pub frames: Vec<InputFrame>,
}

impl InputRecording {
    /// An empty session (zero ticks) at `tick_rate`, made with `bindings` and `look`.
    pub fn new(tick_rate: TickRate, bindings: &Bindings, look: LookSettings) -> Self {
        Self {
            version: FORMAT_VERSION,
            tick_rate,
            bindings_hash: bindings.hash(),
            mouse_motion_action: bindings.mouse_motion_action().map(str::to_owned),
            look,
            ticks: 0,
            frames: Vec::new(),
        }
    }

    /// Parses and checks the text of a recording; `file` names it in diagnostics, which have
    /// the line, the column and the field path (`frames[2].presses[0].at`, ADR-0093). Axis values
    /// of 0 are dropped (frames omit them).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let text = file::without_bom(text);
        let document = RonSlice::document(file, text);
        let mut recording: Self = document.parse().map_err(|d| vec![d])?;
        for frame in &mut recording.frames {
            frame.axes.retain(|_, value| *value != 0.0);
            frame.axes2.retain(|_, value| *value != [0.0; 2]);
        }
        let problems = check::structure(&recording, file, Some(&document));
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
    /// axis values in range, the mouse-driven action equal to the mouse motion, finite numbers,
    /// non-empty action names.
    pub fn validate(&self, file: &str) -> Result<(), Vec<Diagnostic>> {
        let problems = check::structure(self, file, None);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    /// The problems [`InputRecording::validate`] would find in `frame` as the next frame of
    /// this recording, apart from its tick (the recorder checks the order): values live input
    /// cannot produce.
    pub(crate) fn next_frame_problems(&self, frame: &InputFrame) -> Vec<Diagnostic> {
        let mouse_action = self.mouse_motion_action.as_deref();
        check::frame_alone(frame, self.frames.len(), mouse_action)
    }

    /// Whether a simulation at `tick_rate` with `bindings` and `look` replays this recording
    /// identically; `file` names the recording in the diagnostics. Errors for a different tick
    /// rate, other look settings, another action driven by the mouse, and actions that are
    /// unknown or of another kind; a warning when the bindings hash differs (recordings hold
    /// actions, not keys, so a remap is harmless).
    pub fn check(
        &self,
        bindings: &Bindings,
        tick_rate: TickRate,
        look: &LookSettings,
        file: &str,
    ) -> Vec<Diagnostic> {
        check::compatibility(self, bindings, tick_rate, look, file)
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
                Err(index) => self.carry(&self.frames[index - 1], tick),
            },
        )
    }

    /// `frame` carried over to the later `tick` with this recording's mouse-driven action.
    pub fn carry(&self, frame: &InputFrame, tick: Tick) -> InputFrame {
        frame.carried_over(tick, self.mouse_motion_action.as_deref())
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
                Some(stored) => self.recording.carry(stored, tick),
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
    /// A recorder for a session at `tick_rate` with `bindings` and `look`.
    pub fn new(tick_rate: TickRate, bindings: &Bindings, look: LookSettings) -> Self {
        Self {
            recording: InputRecording::new(tick_rate, bindings, look),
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
        // A tick that is not stored is the last stored frame carried over, and carrying over
        // twice is carrying over once: comparing with the last stored frame is enough.
        let empty = InputFrame::default();
        let previous = self.recording.frames.last().unwrap_or(&empty);
        let mouse_motion_action = self.recording.mouse_motion_action.as_deref();
        if !frame.continues(previous, mouse_motion_action) {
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
    use ferro_core::math::Vec2;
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
                        input.set_shown(Tick(59), 1.0 / 3.0);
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
        let mut recorder =
            InputRecorder::new(TickRate::DEFAULT, &fixtures::bindings(), fixtures::look());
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
        expected.extend(40..=80); // Mouse motion: Look lasts one tick, so 81 is idle.
        expected.extend([120, 150, 200]);
        assert_eq!(stored, expected);
        assert_eq!(recording.ticks, 300);
        assert_eq!(recording.mouse_motion_action.as_deref(), Some("Look"));
        let shot = recording
            .frames
            .iter()
            .find(|frame| frame.tick == Tick(60))
            .expect("the shot is stored");
        assert_eq!(
            (shot.presses[0].ticks_behind, shot.presses[0].alpha),
            (2, 1.0 / 3.0),
            "the frame drawn when tick 59 was next showed ticks 57→58"
        );
    }

    #[test]
    fn a_gap_after_mouse_motion_does_not_repeat_it() {
        // Hand-written or bot files may omit the tick after a motion frame: Look is that
        // tick's delta, not a state, so the gap has no Look (and no view turn).
        let text = r#"InputRecording(
    version: 1,
    tick_rate: 128,
    bindings_hash: "x",
    mouse_motion_action: "Look",
    look: (sensitivity: 0.028),
    ticks: 4,
    frames: [
        (tick: 1, held: ["Walk"], axes2: {"Look": (12.0, -3.0), "LookStick": (0.5, 0.0)}, mouse: (12.0, -3.0)),
    ],
)
"#;
        let recording = InputRecording::from_ron(text, "recordings/bot.input.ron").expect("valid");
        for tick in [2, 3] {
            let frame = recording.frame(Tick(tick)).expect("inside");
            assert_eq!(frame.axis2("Look"), Vec2::ZERO, "tick {tick}");
            assert_eq!(frame.mouse_delta(), Vec2::ZERO);
            assert_eq!(
                frame.axis2("LookStick"),
                Vec2::new(0.5, 0.0),
                "a stick stays where it was"
            );
            assert!(frame.is_held("Walk"));
        }
        let all: Vec<InputFrame> = recording.all_frames().collect();
        assert_eq!(all[2], recording.frame(Tick(2)).expect("inside"));
        assert_eq!(all[3].axis2("Look"), Vec2::ZERO);
    }

    #[test]
    fn round_trips_through_text_exactly() {
        let frames = session();
        let recording = record(&frames);
        let text = recording.to_ron().expect("serialize");
        assert!(
            text.starts_with(&format!(
                "InputRecording(\n    version: 1,\n    tick_rate: 128,\n    bindings_hash: \"{}\",\n    mouse_motion_action: \"Look\",\n    look: (\n        sensitivity: 0.028,\n        invert_y: false,\n        max_pitch: 89.0,\n    ),\n    ticks: 300,\n",
                fixtures::bindings().hash()
            )),
            "{}",
            &text[..300.min(text.len())]
        );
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
        // Axis1 values live in [-1, 1]; mouse counts can be any finite number.
        let values = [
            0.1_f32,
            1.0 / 3.0,
            1.0e-7,
            -2.5e-38,
            0.999_999_94,
            -1.0,
            -0.0,
        ];
        for (i, value) in values.iter().enumerate() {
            frame.axes.insert(format!("A{i}"), *value);
        }
        frame.axes.retain(|_, v| *v != 0.0);
        frame.mouse = [f32::MIN_POSITIVE, -16_777_216.0];
        frame.axes2.insert("Look".into(), frame.mouse);
        frame.presses.push(crate::frame::Press {
            at: 1.0 / 3.0,
            mouse: [123_456.79, f32::MAX],
            alpha: 0.1,
            ..crate::frame::Press::new("Fire")
        });
        let recording = record(&[frame.clone()]);
        let parsed =
            InputRecording::from_ron(&recording.to_ron().expect("ron"), "a.ron").expect("valid");
        let back = &parsed.frames[0];
        for (name, value) in &frame.axes {
            assert_eq!(back.axes[name].to_bits(), value.to_bits(), "{name}");
        }
        assert_eq!(back.mouse.map(f32::to_bits), frame.mouse.map(f32::to_bits));
        assert_eq!(
            back.axes2["Look"].map(f32::to_bits),
            frame.mouse.map(f32::to_bits)
        );
        let (press, original) = (&back.presses[0], &frame.presses[0]);
        assert_eq!(
            press.mouse.map(f32::to_bits),
            original.mouse.map(f32::to_bits)
        );
        assert_eq!(press.at.to_bits(), original.at.to_bits());
        assert_eq!(press.alpha.to_bits(), original.alpha.to_bits());
    }

    #[test]
    fn recorder_requires_consecutive_ticks() {
        let mut recorder =
            InputRecorder::new(TickRate::DEFAULT, &fixtures::bindings(), fixtures::look());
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
