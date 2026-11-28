//! Playing a recording back tick by tick (ADR-0051).

use ferro_core::Tick;

use crate::frame::InputFrame;
use crate::recording::InputRecording;
use crate::source::InputSource;

/// Plays an [`InputRecording`] back: the frame of any tick, rebuilt exactly as it was recorded.
/// Asking for ticks in any order is fine: there is no hidden cursor.
#[derive(Debug, Clone)]
pub struct ReplaySource {
    recording: InputRecording,
}

impl ReplaySource {
    /// A source that plays `recording`.
    pub fn new(recording: InputRecording) -> Self {
        Self { recording }
    }

    /// The recording being played.
    pub fn recording(&self) -> &InputRecording {
        &self.recording
    }

    /// Length of the session in ticks.
    pub fn ticks(&self) -> u64 {
        self.recording.ticks
    }

    /// True at or after the end of the session.
    pub fn is_finished(&self, tick: Tick) -> bool {
        tick.0 >= self.recording.ticks
    }

    /// The recorded frame of `tick`, or `None` at or after the end of the session.
    pub fn frame_at(&self, tick: Tick) -> Option<InputFrame> {
        self.recording.frame(tick)
    }
}

impl InputSource for ReplaySource {
    /// The recorded frame; after the end of the session nothing changes any more (the last
    /// frame carried over, as for ticks the recording does not store): held buttons, axes and
    /// sticks stay, presses and mouse motion (with the mouse-driven `Look`) stop.
    fn frame(&mut self, tick: Tick) -> InputFrame {
        if let Some(frame) = self.recording.frame(tick) {
            return frame;
        }
        match self.recording.frames.last() {
            Some(last) => self.recording.carry(last, tick),
            None => InputFrame::empty(tick),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec2;
    use ferro_core::{Tick, TickRate};

    use super::ReplaySource;
    use crate::fixtures;
    use crate::frame::InputFrame;
    use crate::script::ScriptedInput;
    use crate::source::InputSource;

    #[test]
    fn yields_frames_by_tick_and_holds_still_after_the_end() {
        let bindings = fixtures::bindings();
        let recording = ScriptedInput::new(TickRate::DEFAULT, fixtures::look())
            .press(2, "Walk")
            .axis(3, "MoveForward", 1.0)
            .fire(4, 0.5, 0.5)
            .length(6)
            .build(&bindings)
            .expect("valid script");
        let mut replay = ReplaySource::new(recording);
        assert_eq!(replay.ticks(), 6);
        assert_eq!(replay.frame(Tick(0)), InputFrame::empty(Tick(0)));
        assert!(replay.frame(Tick(2)).is_pressed("Walk"));
        let shot = replay.frame(Tick(4));
        assert!(shot.is_pressed("Fire") && shot.is_released("Fire") && shot.is_held("Walk"));
        // Out of order is fine.
        assert!(replay.frame(Tick(3)).axis("MoveForward") == 1.0);
        assert!(!replay.is_finished(Tick(5)) && replay.is_finished(Tick(6)));
        assert_eq!(replay.frame_at(Tick(6)), None);
        let after = replay.frame(Tick(50));
        assert_eq!(after.tick, Tick(50));
        assert!(after.is_held("Walk") && after.axis("MoveForward") == 1.0);
        assert!(after.presses.is_empty() && after.released.is_empty());
        assert_eq!(replay.recording().frames.len(), 3);
    }

    #[test]
    fn mouse_motion_on_the_last_tick_stops_at_the_end() {
        let bindings = fixtures::bindings();
        let recording = ScriptedInput::new(TickRate::DEFAULT, fixtures::look())
            .press(1, "Walk")
            .mouse(3, 4.0, -2.0)
            .build(&bindings)
            .expect("valid script");
        assert_eq!(recording.ticks, 4);
        let mut replay = ReplaySource::new(recording);
        assert_eq!(replay.frame(Tick(3)).axis2("Look"), Vec2::new(4.0, -2.0));
        for n in [4, 5, 50] {
            let after = replay.frame(Tick(n));
            assert_eq!(
                after.axis2("Look"),
                Vec2::ZERO,
                "tick {n}: the view stops turning"
            );
            assert_eq!(after.mouse_delta(), Vec2::ZERO);
            assert!(after.is_held("Walk"), "held buttons stay held");
        }
    }

    #[test]
    fn an_empty_recording_replays_nothing() {
        let mut replay = ReplaySource::new(crate::recording::InputRecording::new(
            TickRate::DEFAULT,
            &fixtures::bindings(),
            fixtures::look(),
        ));
        assert_eq!(replay.frame(Tick(7)), InputFrame::empty(Tick(7)));
    }
}
