//! Recording the frames a world reads, tick by tick (ADR-0051, ADR-0052).

use ferro_core::{Diagnostic, Tick};
use ferro_ecs::Resource;
use thiserror::Error;

use crate::frame::InputFrame;
use crate::recording::{InputRecorder, InputRecording, RecordError};
use crate::view::LookSettings;

/// Why a recording made in a world stopped before the end of its session: from that tick on it
/// would not replay the session. The ticks before the problem stay recorded.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum RecordingError {
    /// A frame was not the next tick of the session: the recorder was inserted after tick 0,
    /// the input systems ran twice in a tick or the world went back to an earlier tick.
    #[error(
        "{0}; start the recording with ferro_input::start_recording before tick 0 and run \
         input_record once per tick, without restoring snapshots while recording"
    )]
    OutOfOrder(RecordError),
    /// The world's look settings stopped being exactly those of the recording's header.
    #[error(
        "the look settings changed at tick {}: a recording keeps the settings of its header for \
         the whole session (ADR-0051) and even an equivalent value would change the state hashes \
         of the replay; set them before start_recording and keep them while recording",
        tick.0
    )]
    LookChanged {
        /// The first tick read with other settings.
        tick: Tick,
    },
    /// A frame holds values that live input cannot produce, so no recording can hold it.
    #[error(
        "the input frame of tick {} cannot be recorded: record the frames input_read stores \
         and keep the bindings while recording:\n{}",
        tick.0,
        list(diagnostics)
    )]
    InvalidFrame {
        /// The tick of the frame.
        tick: Tick,
        /// What a recording file could not hold, as [`InputRecording::validate`] reports it.
        diagnostics: Vec<Diagnostic>,
    },
}

/// The diagnostics one per line, indented.
fn list(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(|diagnostic| format!("  {diagnostic}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Records the frame of every tick while it is in the world (an optional resource that is not
/// simulated state); [`crate::start_recording`] inserts it before tick 0 and
/// [`crate::finish_recording`] takes the recording out. It stops at the first problem
/// ([`RecordingError`]): the ticks before it stay recorded, a valid recording that replays them
/// with the same state hashes.
#[derive(Debug, Resource)]
pub struct ActiveRecorder {
    recorder: InputRecorder,
    problem: Option<RecordingError>,
}

impl ActiveRecorder {
    /// Records with `recorder`, whose header (tick rate, bindings hash, look settings) is the
    /// world's.
    pub fn new(recorder: InputRecorder) -> Self {
        Self {
            recorder,
            problem: None,
        }
    }

    /// Adds the frame of the next tick, read with `look`. It stops at a frame out of order,
    /// at look settings that are not exactly those of the header (they are hashed state, so an
    /// equivalent value would change the replay's hashes) and at a frame no recording can hold;
    /// after a problem it records nothing.
    pub fn record(&mut self, frame: &InputFrame, look: &LookSettings) {
        if self.problem.is_none() {
            self.problem = self.try_record(frame, look).err();
        }
    }

    /// Records `frame`, or says why it cannot be recorded.
    fn try_record(
        &mut self,
        frame: &InputFrame,
        look: &LookSettings,
    ) -> Result<(), RecordingError> {
        let recording = self.recorder.recording();
        if !identical(look, &recording.look) {
            return Err(RecordingError::LookChanged { tick: frame.tick });
        }
        let diagnostics = recording.next_frame_problems(frame);
        if !diagnostics.is_empty() {
            return Err(RecordingError::InvalidFrame {
                tick: frame.tick,
                diagnostics,
            });
        }
        self.recorder
            .record(frame)
            .map_err(RecordingError::OutOfOrder)
    }

    /// The recording so far: every tick before the first problem.
    pub fn recording(&self) -> &InputRecording {
        self.recorder.recording()
    }

    /// The first problem, if any.
    pub fn problem(&self) -> Option<&RecordingError> {
        self.problem.as_ref()
    }

    /// Ends the session: its recording, which holds every tick before the first problem, and
    /// that problem, if any. Every frame recorded passed the checks of
    /// [`InputRecording::validate`], so the recording loads back either way.
    pub fn finish(self) -> (InputRecording, Option<RecordingError>) {
        (self.recorder.finish(), self.problem)
    }
}

/// True if `a` and `b` are the same value bit for bit, so the state hash cannot tell them apart
/// (ADR-0052): `==` would equate pitch limits of 0 and -0, which serialize differently.
fn identical(a: &LookSettings, b: &LookSettings) -> bool {
    let LookSettings {
        sensitivity,
        invert_y,
        max_pitch,
    } = *a;
    sensitivity.degrees_per_count_f64().to_bits() == b.sensitivity.degrees_per_count_f64().to_bits()
        && invert_y == b.invert_y
        && max_pitch.to_bits() == b.max_pitch.to_bits()
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::{ActiveRecorder, RecordingError};
    use crate::fixtures;
    use crate::frame::{InputFrame, Press};
    use crate::recording::{InputRecorder, InputRecording, RecordError};
    use crate::sensitivity::Sensitivity;
    use crate::view::LookSettings;

    fn recorder() -> ActiveRecorder {
        ActiveRecorder::new(InputRecorder::new(
            TickRate::DEFAULT,
            &fixtures::bindings(),
            fixtures::look(),
        ))
    }

    /// The recording as written to a file and read back.
    fn reloaded(recording: &InputRecording) -> InputRecording {
        let text = recording.to_ron().expect("serialize");
        InputRecording::from_ron(&text, "recordings/a.input.ron").expect("a valid recording")
    }

    #[test]
    fn records_consecutive_frames() {
        let mut active = recorder();
        let mut frame = InputFrame::empty(Tick(0));
        frame.held.insert("Walk".to_owned());
        active.record(&frame, &fixtures::look());
        active.record(&InputFrame::empty(Tick(1)), &fixtures::look());
        assert_eq!(active.recording().ticks, 2);
        assert!(active.problem().is_none());
        let (recording, problem) = active.finish();
        assert_eq!(problem, None);
        assert_eq!(recording.frames.len(), 2);
        assert_eq!(recording.look, fixtures::look());
    }

    #[test]
    fn stops_at_a_frame_out_of_order() {
        let mut active = recorder();
        active.record(&InputFrame::empty(Tick(5)), &fixtures::look());
        active.record(&InputFrame::empty(Tick(0)), &fixtures::look());
        assert_eq!(active.recording().ticks, 0, "nothing after the problem");
        let (recording, problem) = active.finish();
        assert_eq!(recording.ticks, 0);
        let error = problem.expect("started late");
        assert_eq!(
            error,
            RecordingError::OutOfOrder(RecordError {
                expected: Tick(0),
                found: Tick(5)
            })
        );
        assert_eq!(
            error.to_string(),
            "input frame for tick 5 recorded out of order: expected tick 0; start the recording \
             with ferro_input::start_recording before tick 0 and run input_record once per tick, \
             without restoring snapshots while recording"
        );
    }

    #[test]
    fn stops_when_the_look_settings_are_not_exactly_the_header() {
        // Each turns the view like the header but is another value of the hashed state.
        let equivalent = [
            // -89° clamps like 89°.
            LookSettings {
                max_pitch: -89.0,
                ..fixtures::look()
            },
            // 0.07 × 0.4 in f64 is not 0.028, but it is the same f32.
            LookSettings::new(Sensitivity::valorant(0.4).expect("valid")),
        ];
        for look in equivalent {
            assert!(look.rotates_like(&fixtures::look()) && look != fixtures::look());
            let mut active = recorder();
            active.record(&InputFrame::empty(Tick(0)), &fixtures::look());
            active.record(&InputFrame::empty(Tick(1)), &look);
            active.record(&InputFrame::empty(Tick(2)), &fixtures::look());
            assert_eq!(
                active.recording().ticks,
                1,
                "{look:?}: the tick before stays"
            );
            let (recording, problem) = active.finish();
            assert_eq!(problem, Some(RecordingError::LookChanged { tick: Tick(1) }));
            assert_eq!(recording.ticks, 1);
        }

        let zero = LookSettings {
            max_pitch: 0.0,
            ..fixtures::look()
        };
        let negative_zero = LookSettings {
            max_pitch: -0.0,
            ..zero
        };
        assert_eq!(zero, negative_zero, "equal, but they serialize differently");
        let mut active = ActiveRecorder::new(InputRecorder::new(
            TickRate::DEFAULT,
            &fixtures::bindings(),
            zero,
        ));
        active.record(&InputFrame::empty(Tick(0)), &zero);
        active.record(&InputFrame::empty(Tick(1)), &negative_zero);
        assert_eq!(
            active.problem(),
            Some(&RecordingError::LookChanged { tick: Tick(1) })
        );

        let faster = LookSettings::new(Sensitivity::valorant(0.5).expect("valid"));
        let mut active = recorder();
        active.record(&InputFrame::empty(Tick(0)), &faster);
        let error = active.finish().1.expect("changed");
        assert_eq!(error, RecordingError::LookChanged { tick: Tick(0) });
        assert_eq!(
            error.to_string(),
            "the look settings changed at tick 0: a recording keeps the settings of its header \
             for the whole session (ADR-0051) and even an equivalent value would change the \
             state hashes of the replay; set them before start_recording and keep them while \
             recording"
        );
    }

    #[test]
    fn stops_at_a_frame_no_recording_can_hold() {
        let mut active = recorder();
        let mut walk = InputFrame::empty(Tick(0));
        walk.held.insert("Walk".to_owned());
        active.record(&walk, &fixtures::look());
        let mut broken = InputFrame::empty(Tick(1));
        broken.axes.insert("MoveForward".to_owned(), 7.0);
        broken.presses.push(Press {
            alpha: 2.0,
            ..Press::new("Fire")
        });
        active.record(&broken, &fixtures::look());
        active.record(&InputFrame::empty(Tick(2)), &fixtures::look());
        let (recording, problem) = active.finish();
        let Some(RecordingError::InvalidFrame { tick, diagnostics }) = &problem else {
            panic!("an invalid frame: {problem:?}");
        };
        assert_eq!(*tick, Tick(1));
        let fields: Vec<Option<&str>> = diagnostics.iter().map(|d| d.field.as_deref()).collect();
        assert_eq!(
            fields,
            [
                Some("frames[1].axes.MoveForward"),
                Some("frames[1].presses[0].alpha")
            ]
        );
        let message = problem
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        assert!(
            message.starts_with(
                "the input frame of tick 1 cannot be recorded: record the frames input_read \
                 stores and keep the bindings while recording:\n  error: frame of tick 1: an \
                 Axis1 value is outside [-1, 1] (field `frames[1].axes.MoveForward`"
            ),
            "{message}"
        );
        assert_eq!(recording.ticks, 1, "the tick before the problem stays");
        assert_eq!(reloaded(&recording), recording, "and loads back");
    }

    #[test]
    fn a_frame_that_breaks_the_mouse_action_rule_is_refused() {
        // Bindings swapped while recording: the mouse now drives another action than `Look`.
        let mut active = recorder();
        let mut frame = InputFrame::empty(Tick(0));
        frame.mouse = [4.0, -2.0];
        frame.axes2.insert("Aim".to_owned(), [4.0, -2.0]);
        active.record(&frame, &fixtures::look());
        let (recording, problem) = active.finish();
        assert!(
            matches!(
                problem,
                Some(RecordingError::InvalidFrame { tick: Tick(0), .. })
            ),
            "{problem:?}"
        );
        assert_eq!(recording.ticks, 0);
    }
}
