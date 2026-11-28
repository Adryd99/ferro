//! Choosing the input source of a world and recording its sessions (ADR-0052).

use ferro_core::{SimTime, Tick};
use ferro_ecs::World;
use thiserror::Error;

use crate::accumulator::InputAccumulator;
use crate::bindings::Bindings;
use crate::ecs::recorder::{ActiveRecorder, RecordingError};
use crate::ecs::source::ActiveSource;
use crate::recording::{InputRecorder, InputRecording};
use crate::replay::ReplaySource;
use crate::source::InputSource;
use crate::view::LookSettings;

/// What can go wrong when installing a source or recording a session in a world.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum InputSetupError {
    /// A resource the operation needs is not in the world.
    #[error("resource `{resource}` is not in the world: {hint}")]
    MissingResource {
        /// Name of the missing resource.
        resource: &'static str,
        /// How to provide it.
        hint: &'static str,
    },
    /// A recording asked for after the first tick.
    #[error(
        "cannot start an input recording at tick {}: recordings start at tick 0 (ADR-0051); \
         start it before the first tick",
        tick.0
    )]
    RecordingStartsLate {
        /// The next tick of the world (`SimTime.tick`).
        tick: Tick,
    },
    /// A replay at another tick rate than the world's.
    #[error(
        "the recording was made at {recording} Hz but the world runs at {world} Hz: build the app \
         with the tick rate of the recording's header (ADR-0051)"
    )]
    TickRateMismatch {
        /// Tick rate of the recording, in Hz.
        recording: u32,
        /// Tick rate of the world, in Hz.
        world: u32,
    },
    /// No recording to finish.
    #[error("no input recording in progress: call start_recording before the first tick")]
    NotRecording,
    /// The recording stopped at a problem before the end of the session; `recorded` holds the
    /// ticks before it, a valid recording that replays them with the session's state hashes
    /// (`ferro record` saves it and reports the problem).
    #[error("the input recording stopped after {} ticks: {error}", recorded.ticks)]
    Recording {
        /// The first problem.
        error: RecordingError,
        /// Every tick before the problem.
        recorded: Box<InputRecording>,
    },
}

/// Plays the player's devices: inserts the `bindings`, the player's `look` settings and an
/// [`ActiveSource::Live`] accumulator built on the same bindings. Between ticks the window loop
/// pushes the raw events of the next tick into it ([`ActiveSource::live_mut`]).
pub fn install_live(world: &mut World, bindings: Bindings, look: LookSettings) {
    world.insert_resource(ActiveSource::Live(InputAccumulator::new(bindings.clone())));
    world.insert_resource(bindings);
    world.insert_resource(look);
}

/// Plays `recording` back: its look settings (header) become the world's and its frames the
/// input of every tick; past its end nothing changes any more (ADR-0051).
///
/// # Errors
///
/// [`InputSetupError::TickRateMismatch`] if the world does not run at the recording's tick
/// rate, [`InputSetupError::MissingResource`] without `SimTime`. The world is unchanged then.
pub fn install_replay(world: &mut World, recording: InputRecording) -> Result<(), InputSetupError> {
    let rate = sim_time(world)?.rate;
    if rate != recording.tick_rate {
        return Err(InputSetupError::TickRateMismatch {
            recording: recording.tick_rate.hz(),
            world: rate.hz(),
        });
    }
    world.insert_resource(recording.look);
    world.insert_resource(ActiveSource::Replay(ReplaySource::new(recording)));
    Ok(())
}

/// Plays any other `source` (a bot, a test driver) with the `look` settings its mouse counts
/// are meant for. [`crate::input_read`] makes its frames ones live input could produce with the
/// world's [`Bindings`], if any; to record its session, insert the bindings too.
pub fn install_custom(
    world: &mut World,
    source: impl InputSource + Send + Sync + 'static,
    look: LookSettings,
) {
    world.insert_resource(ActiveSource::Custom(Box::new(source)));
    world.insert_resource(look);
}

/// Starts recording the session: from now on [`crate::input_record`] stores the frame of every
/// tick. The header takes the world's tick rate, [`Bindings`] (hash and mouse-driven action)
/// and [`LookSettings`]; keep both as they are while recording, since a change ends the
/// recording at that tick ([`finish_recording`] returns the ticks before it).
///
/// # Errors
///
/// [`InputSetupError::RecordingStartsLate`] after the first tick (recordings start at tick 0),
/// [`InputSetupError::MissingResource`] without `SimTime`, `Bindings` or `LookSettings`.
pub fn start_recording(world: &mut World) -> Result<(), InputSetupError> {
    let time = sim_time(world)?;
    if time.tick != Tick(0) {
        return Err(InputSetupError::RecordingStartsLate { tick: time.tick });
    }
    let Some(look) = world.get_resource::<LookSettings>().map(|look| *look) else {
        return Err(missing("LookSettings", NO_LOOK_SETTINGS));
    };
    let recorder = {
        let Some(bindings) = world.get_resource::<Bindings>() else {
            return Err(missing("Bindings", NO_BINDINGS));
        };
        InputRecorder::new(time.rate, &bindings, look)
    };
    world.insert_resource(ActiveRecorder::new(recorder));
    Ok(())
}

/// How to provide each resource the setup functions need.
const NO_SIM_TIME: &str = "the app inserts it; a hand-built world needs SimTime::new(tick_rate)";
const NO_LOOK_SETTINGS: &str = "call ferro_input::register or install a source first";
const NO_BINDINGS: &str =
    "install the live source with ferro_input::install_live, or insert the game's bindings, first";

/// The world's clock, which the app always inserts.
fn sim_time(world: &World) -> Result<SimTime, InputSetupError> {
    match world.get_resource::<SimTime>() {
        Some(time) => Ok(*time),
        None => Err(missing("SimTime", NO_SIM_TIME)),
    }
}

fn missing(resource: &'static str, hint: &'static str) -> InputSetupError {
    InputSetupError::MissingResource { resource, hint }
}

/// Ends the recording started with [`start_recording`]: removes the recorder and returns the
/// session's recording.
///
/// # Errors
///
/// [`InputSetupError::NotRecording`] without a recording in progress, and
/// [`InputSetupError::Recording`] if the recorder stopped at a problem ([`RecordingError`]):
/// the error carries the problem and the recording of the ticks before it. The recorder is
/// removed either way.
pub fn finish_recording(world: &mut World) -> Result<InputRecording, InputSetupError> {
    let recorder = world
        .remove_resource::<ActiveRecorder>()
        .ok_or(InputSetupError::NotRecording)?;
    match recorder.finish() {
        (recording, None) => Ok(recording),
        (recorded, Some(error)) => Err(InputSetupError::Recording {
            error,
            recorded: Box::new(recorded),
        }),
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, Tick, TickRate};
    use ferro_ecs::World;

    use super::{
        InputSetupError, finish_recording, install_custom, install_live, install_replay,
        start_recording,
    };
    use crate::bindings::Bindings;
    use crate::ecs::recorder::{ActiveRecorder, RecordingError};
    use crate::ecs::source::ActiveSource;
    use crate::ecs::systems::{input_read, input_record};
    use crate::fixtures;
    use crate::frame::InputFrame;
    use crate::recording::InputRecording;
    use crate::script::ScriptedInput;
    use crate::sensitivity::Sensitivity;
    use crate::source::InputSource;
    use crate::view::LookSettings;

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        crate::register(&mut world).expect("register");
        world
    }

    fn tick(world: &mut World) {
        input_read(world);
        input_record(world);
        world.resource_mut::<SimTime>().advance();
    }

    #[test]
    fn live_input_records_from_tick_zero() {
        let mut world = world();
        let cs2 = LookSettings::new(Sensitivity::cs2(1.25).expect("valid"));
        install_live(&mut world, fixtures::bindings(), cs2);
        assert_eq!(*world.resource::<LookSettings>(), cs2);
        assert_eq!(*world.resource::<Bindings>(), fixtures::bindings());
        start_recording(&mut world).expect("at tick 0");
        for _ in 0..3 {
            tick(&mut world);
        }
        let recording = finish_recording(&mut world).expect("recorded");
        assert_eq!(recording.ticks, 3);
        assert_eq!(recording.look, cs2);
        assert_eq!(recording.bindings_hash, fixtures::bindings().hash());
        assert_eq!(recording.mouse_motion_action.as_deref(), Some("Look"));
        assert_eq!(
            finish_recording(&mut world),
            Err(InputSetupError::NotRecording)
        );
    }

    #[test]
    fn recordings_start_at_tick_zero_with_bindings() {
        let mut world = world();
        assert_eq!(
            start_recording(&mut world),
            Err(InputSetupError::MissingResource {
                resource: "Bindings",
                hint: "install the live source with ferro_input::install_live, or insert the \
                       game's bindings, first",
            })
        );
        install_live(&mut world, fixtures::bindings(), fixtures::look());
        tick(&mut world);
        let error = start_recording(&mut world).expect_err("late");
        assert_eq!(
            error,
            InputSetupError::RecordingStartsLate { tick: Tick(1) }
        );
        assert!(
            error
                .to_string()
                .starts_with("cannot start an input recording at tick 1")
        );
        let mut bare = World::new();
        assert!(matches!(
            start_recording(&mut bare),
            Err(InputSetupError::MissingResource {
                resource: "SimTime",
                ..
            })
        ));
    }

    #[test]
    fn a_recording_that_breaks_is_reported_when_finished() {
        let mut world = world();
        install_live(&mut world, fixtures::bindings(), fixtures::look());
        start_recording(&mut world).expect("at tick 0");
        for _ in 0..5 {
            tick(&mut world);
        }
        let before = world.resource::<ActiveRecorder>().recording().clone();
        // The settings menu applies the same preset: equal turn speed, another value.
        world.insert_resource(LookSettings::new(
            Sensitivity::valorant(0.4).expect("valid"),
        ));
        tick(&mut world);
        tick(&mut world);
        let error = finish_recording(&mut world).expect_err("the settings changed");
        let InputSetupError::Recording {
            error: problem,
            recorded,
        } = &error
        else {
            panic!("a recording problem: {error:?}");
        };
        assert_eq!(*problem, RecordingError::LookChanged { tick: Tick(5) });
        assert_eq!(
            **recorded, before,
            "the five ticks before the change are kept"
        );
        assert_eq!(recorded.ticks, 5);
        let text = recorded.to_ron().expect("serialize");
        assert_eq!(
            InputRecording::from_ron(&text, "recordings/a.input.ron").as_ref(),
            Ok(&**recorded),
            "a valid recording"
        );
        assert!(
            error.to_string().starts_with(
                "the input recording stopped after 5 ticks: the look settings changed at tick 5"
            ),
            "{error}"
        );
        assert!(!world.contains_resource::<ActiveRecorder>(), "removed");
        assert_eq!(
            finish_recording(&mut world),
            Err(InputSetupError::NotRecording)
        );
    }

    #[test]
    fn a_replay_brings_its_look_settings_and_tick_rate() {
        let inverted = LookSettings {
            invert_y: true,
            ..fixtures::look()
        };
        let recording = ScriptedInput::new(TickRate::DEFAULT, inverted)
            .press(0, "Walk")
            .build(&fixtures::bindings())
            .expect("valid script");
        let mut world = world();
        install_replay(&mut world, recording.clone()).expect("same tick rate");
        assert_eq!(*world.resource::<LookSettings>(), inverted);
        assert!(world.resource::<ActiveSource>().replay().is_some());

        let mut slow = World::new();
        slow.insert_resource(SimTime::new(TickRate::new(64).expect("valid")));
        crate::register(&mut slow).expect("register");
        let error = install_replay(&mut slow, recording).expect_err("64 Hz world");
        assert_eq!(
            error,
            InputSetupError::TickRateMismatch {
                recording: 128,
                world: 64
            }
        );
        assert!(!slow.contains_resource::<ActiveSource>(), "unchanged");
        assert_eq!(*slow.resource::<LookSettings>(), LookSettings::default());
    }

    /// A bot that holds Walk.
    struct Walker;

    impl InputSource for Walker {
        fn frame(&mut self, tick: Tick) -> InputFrame {
            let mut frame = InputFrame::empty(tick);
            frame.held.insert("Walk".to_owned());
            frame
        }
    }

    #[test]
    fn custom_sources_drive_the_world() {
        let mut world = world();
        install_custom(&mut world, Walker, fixtures::look());
        tick(&mut world);
        assert!(world.resource::<InputFrame>().is_held("Walk"));
        assert_eq!(*world.resource::<LookSettings>(), fixtures::look());
    }
}
