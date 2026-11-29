//! The audio of a game's app (ADR-0063, ADR-0140): the engine loaded with the game's sounds,
//! and the lines the event log gets after every tick.

use ferro_audio::{AudioEngine, AudioSettings, SoundLibrary};
use ferro_core::{ContentRoot, Tick};
use ferro_ecs::{EcsError, World};

use super::EngineError;
use crate::output::EventLine;

/// Where the sounds of a game's app go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AudioOutput {
    /// No device: the null backend, which plays nothing; every sound is still in the event
    /// log. The default, and what headless runs use.
    #[default]
    Null,
    /// The default output device (`ferro_audio::device_or_null`) when the build has the
    /// `audio-device` feature and the device opens; otherwise the null backend: with a warning
    /// when the device does not open, with only a debug log line in a build without the
    /// feature.
    Device,
}

/// The audio engine of the game whose content folder is `root`, on the backend `output`, with
/// every sound definition under `sounds/` loaded (none when the folder does not exist). Seed
/// and tick rate are the defaults: `audio_begin_tick` gives the engine the world's at every
/// tick (ADR-0063).
///
/// # Errors
///
/// [`EngineError::Sounds`] with every problem of the definitions and of the audio files they
/// use (file, line, field).
pub fn load_audio(root: &ContentRoot, output: AudioOutput) -> Result<AudioEngine, EngineError> {
    let sounds = |error: ferro_audio::AudioError| EngineError::Sounds(error.into_diagnostics());
    let library = SoundLibrary::load_dir(root.path()).map_err(sounds)?;
    let settings = AudioSettings::default();
    let mut engine = match output {
        AudioOutput::Null => AudioEngine::null(settings),
        AudioOutput::Device => AudioEngine::new(ferro_audio::device_or_null(), settings),
    };
    engine.load(&library, root.path()).map_err(sounds)?;
    Ok(engine)
}

/// The lines of `events.jsonl` for `tick`, the tick that just ran (ADR-0014): the world's
/// events with the sound lines of the tick merged in by `seq` (`ferro_audio::event_records`,
/// ADR-0063). Every runner writes these after each tick; without audio they are the world's
/// events alone.
///
/// # Errors
///
/// If an event or a sound record cannot be serialized.
pub fn event_lines(world: &World, tick: Tick) -> Result<Vec<EventLine>, EcsError> {
    Ok(ferro_audio::event_records(world)?
        .into_iter()
        .map(|record| EventLine::new(tick, record))
        .collect())
}
