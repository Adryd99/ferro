//! The active input source of a world (ADR-0052).

use std::fmt;

use ferro_core::Tick;
use ferro_ecs::Resource;

use crate::accumulator::InputAccumulator;
use crate::frame::InputFrame;
use crate::replay::ReplaySource;
use crate::source::InputSource;

/// Where the input of each tick comes from: a resource that is not simulated state (the frames
/// it produces are). [`crate::input_read`] asks it for the frame of every tick; without it every
/// tick has an empty frame.
#[derive(Resource)]
pub enum ActiveSource {
    /// The player's devices: between ticks the window loop pushes the raw events of the next
    /// tick into the accumulator ([`ActiveSource::live_mut`]), and the tick closes it.
    Live(InputAccumulator),
    /// A recording played back: a session recorded on a PC or scripted input. Past its end
    /// nothing changes any more (held buttons stay held, the view stops turning).
    Replay(ReplaySource),
    /// Any other source, such as a bot.
    Custom(Box<dyn InputSource + Send + Sync>),
}

impl ActiveSource {
    /// The live accumulator, to push raw events and report the frame on screen.
    pub fn live_mut(&mut self) -> Option<&mut InputAccumulator> {
        match self {
            Self::Live(accumulator) => Some(accumulator),
            Self::Replay(_) | Self::Custom(_) => None,
        }
    }

    /// The live accumulator, to read the mouse motion no tick has consumed yet.
    pub fn live(&self) -> Option<&InputAccumulator> {
        match self {
            Self::Live(accumulator) => Some(accumulator),
            Self::Replay(_) | Self::Custom(_) => None,
        }
    }

    /// The replay being played.
    pub fn replay(&self) -> Option<&ReplaySource> {
        match self {
            Self::Replay(replay) => Some(replay),
            Self::Live(_) | Self::Custom(_) => None,
        }
    }

    /// True for a replay at or after the end of its session (`tick` is the next tick to
    /// simulate, `SimTime.tick`); live and custom sources never finish.
    pub fn is_finished(&self, tick: Tick) -> bool {
        self.replay().is_some_and(|replay| replay.is_finished(tick))
    }
}

impl InputSource for ActiveSource {
    /// The frame of `tick` from whichever source is active.
    fn frame(&mut self, tick: Tick) -> InputFrame {
        match self {
            Self::Live(accumulator) => accumulator.frame(tick),
            Self::Replay(replay) => replay.frame(tick),
            Self::Custom(source) => source.frame(tick),
        }
    }
}

impl fmt::Debug for ActiveSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Live(accumulator) => f.debug_tuple("Live").field(accumulator).finish(),
            Self::Replay(replay) => f.debug_tuple("Replay").field(replay).finish(),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::ActiveSource;
    use crate::accumulator::InputAccumulator;
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::InputFrame;
    use crate::key::Key;
    use crate::replay::ReplaySource;
    use crate::script::ScriptedInput;
    use crate::source::InputSource;

    /// A bot that walks forward on every even tick.
    struct Stepper;

    impl InputSource for Stepper {
        fn frame(&mut self, tick: Tick) -> InputFrame {
            let mut frame = InputFrame::empty(tick);
            if tick.0.is_multiple_of(2) {
                frame.axes.insert("MoveForward".to_owned(), 1.0);
            }
            frame
        }
    }

    #[test]
    fn every_variant_produces_frames() {
        let mut live = ActiveSource::Live(InputAccumulator::new(fixtures::bindings()));
        live.live_mut()
            .expect("live")
            .push(RawEvent::new(0.5, RawInput::key_down(Key::KeyR)));
        assert!(live.frame(Tick(0)).is_pressed("Reload"));
        assert!(live.live().is_some() && live.replay().is_none());
        assert!(!live.is_finished(Tick(1_000_000)));

        let recording = ScriptedInput::new(TickRate::DEFAULT, fixtures::look())
            .press(1, "Walk")
            .build(&fixtures::bindings())
            .expect("valid script");
        let mut replay = ActiveSource::Replay(ReplaySource::new(recording));
        assert!(replay.frame(Tick(1)).is_pressed("Walk"));
        assert!(replay.live_mut().is_none());
        assert!(!replay.is_finished(Tick(1)) && replay.is_finished(Tick(2)));

        let mut bot = ActiveSource::Custom(Box::new(Stepper));
        assert_eq!(bot.frame(Tick(4)).axis("MoveForward"), 1.0);
        assert_eq!(bot.frame(Tick(5)).axis("MoveForward"), 0.0);
        assert!(bot.live().is_none() && bot.replay().is_none());
        assert_eq!(format!("{bot:?}"), "Custom(..)");
        assert!(format!("{replay:?}").starts_with("Replay("));
    }
}
