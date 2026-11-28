//! Recording the frames a world reads, tick by tick (ADR-0051, ADR-0052).

use ferro_core::Tick;
use ferro_ecs::Resource;
use thiserror::Error;

use crate::frame::InputFrame;
use crate::recording::{InputRecorder, InputRecording, RecordError};
use crate::view::LookSettings;

/// Why a recording made in a world would not replay its session.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum RecordingError {
    /// A frame was not the next tick of the session: the recorder was inserted after tick 0
    /// or the world went back to an earlier tick.
    #[error(transparent)]
    OutOfOrder(#[from] RecordError),
    /// The look settings stopped turning the view like those of the recording's header.
    #[error(
        "the look settings changed at tick {}: a recording keeps one set for the whole session \
         (ADR-0051); finish the recording before changing them and start a new one",
        tick.0
    )]
    LookChanged {
        /// The first tick read with the new settings.
        tick: Tick,
    },
}

/// Records the frame of every tick while it is in the world (an optional resource that is not
/// simulated state); [`crate::start_recording`] inserts it before tick 0 and
/// [`crate::finish_recording`] takes the recording out. It stops at the first problem and
/// reports it when finished; the ticks before the problem stay readable in
/// [`ActiveRecorder::recording`].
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

    /// Adds the frame of the next tick, read with `look`; after a problem it records nothing.
    pub fn record(&mut self, frame: &InputFrame, look: &LookSettings) {
        if self.problem.is_some() {
            return;
        }
        if !look.rotates_like(&self.recorder.recording().look) {
            self.problem = Some(RecordingError::LookChanged { tick: frame.tick });
            return;
        }
        if let Err(error) = self.recorder.record(frame) {
            self.problem = Some(error.into());
        }
    }

    /// The recording so far (up to the first problem).
    pub fn recording(&self) -> &InputRecording {
        self.recorder.recording()
    }

    /// The first problem, if any.
    pub fn problem(&self) -> Option<&RecordingError> {
        self.problem.as_ref()
    }

    /// Ends the session: its recording, or the first problem found.
    pub fn finish(self) -> Result<InputRecording, RecordingError> {
        match self.problem {
            Some(problem) => Err(problem),
            None => Ok(self.recorder.finish()),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::{ActiveRecorder, RecordingError};
    use crate::fixtures;
    use crate::frame::InputFrame;
    use crate::recording::{InputRecorder, RecordError};
    use crate::sensitivity::Sensitivity;
    use crate::view::LookSettings;

    fn recorder() -> ActiveRecorder {
        ActiveRecorder::new(InputRecorder::new(
            TickRate::DEFAULT,
            &fixtures::bindings(),
            fixtures::look(),
        ))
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
        let recording = active.finish().expect("no problem");
        assert_eq!(recording.frames.len(), 2);
        assert_eq!(recording.look, fixtures::look());
    }

    #[test]
    fn stops_at_a_frame_out_of_order() {
        let mut active = recorder();
        active.record(&InputFrame::empty(Tick(5)), &fixtures::look());
        active.record(&InputFrame::empty(Tick(0)), &fixtures::look());
        assert_eq!(active.recording().ticks, 0, "nothing after the problem");
        let error = active.finish().expect_err("started late");
        assert_eq!(
            error,
            RecordingError::OutOfOrder(RecordError {
                expected: Tick(0),
                found: Tick(5)
            })
        );
        assert_eq!(
            error.to_string(),
            "input frame for tick 5 recorded out of order: expected tick 0"
        );
    }

    #[test]
    fn stops_when_the_look_settings_change() {
        let mut active = recorder();
        active.record(&InputFrame::empty(Tick(0)), &fixtures::look());
        let mirrored = LookSettings {
            max_pitch: -89.0,
            ..fixtures::look()
        };
        assert_ne!(mirrored, fixtures::look());
        active.record(&InputFrame::empty(Tick(1)), &mirrored);
        assert!(active.problem().is_none(), "-89° clamps like 89°");
        let faster = LookSettings::new(Sensitivity::valorant(0.5).expect("valid"));
        active.record(&InputFrame::empty(Tick(2)), &faster);
        active.record(&InputFrame::empty(Tick(3)), &fixtures::look());
        assert_eq!(
            active.recording().ticks,
            2,
            "the ticks before the change stay"
        );
        let error = active.finish().expect_err("changed");
        assert_eq!(error, RecordingError::LookChanged { tick: Tick(2) });
        assert!(
            error
                .to_string()
                .starts_with("the look settings changed at tick 2")
        );
    }
}
