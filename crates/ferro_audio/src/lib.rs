//! 3D audio with buses, a null backend for headless runs and a log of sound events (design §8).
//!
//! - **Content** (ADR-0060): sound events are `content/sounds/**/*.ron` files ([`SoundDef`]),
//!   read and validated by [`SoundLibrary::load_dir`]; their id is their content path
//!   (`sounds/rifle_shot.ron`). Every volume is a linear gain (1.0 = unchanged, 0.5 = -6 dB).
//! - **Determinism** (ADR-0061): the random variation of a play is a stable xxh3 hash of
//!   (seed, tick, emitter, sound, play index) ([`variation`]); voices last a whole number of
//!   ticks computed from the decoded files.
//! - **3D** (ADR-0062): Ferro computes attenuation and pan ([`spatial`]); backends only execute.
//! - **Observability**: every play, stop and bus change is a [`SoundEvent`] for
//!   `out/events.jsonl`, identical with a device or with the [`NullBackend`].
//! - **Backends**: [`NullBackend`] always; `KiraBackend` with the `audio-device` feature
//!   (default, ADR-0001). Without it no system audio library is needed.
//! - **ECS** (ADR-0063, [`ecs`]): the engine is a resource that is not registered; gameplay
//!   sends [`PlaySound`] and [`StopSound`] events; [`AudioListener`] and [`AudioEmitter`]
//!   components give the listener and the sounds that follow entities; the systems of
//!   [`SYSTEMS`] run them and keep the engine's records in the [`SoundLog`], which
//!   [`event_records`] merges into the lines the app writes to `out/events.jsonl`. Audio never
//!   writes the simulated state and never changes the state hash.
//!
//! Integration in an app: load `SoundLibrary::load_dir(content)` into [`AudioEngine::null`]
//! (headless) or `AudioEngine::new(device_or_null(), ..)` (windowed) with
//! [`AudioEngine::load`] before building it, insert the engine, add [`register`] as a startup
//! function and every system of [`SYSTEMS`] after the game's own, and write
//! [`event_records`] after every tick (see [`ecs`]). Without the ECS, call
//! [`AudioEngine::update`] at the start of every tick and write [`AudioEngine::take_events`]
//! yourself, as below.
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use ferro_audio::{AudioEngine, AudioSettings, Clip, NullBackend, PlayParams, SoundDef};
//! use ferro_audio::{SoundEvent, SoundLibrary};
//! use ferro_core::math::Vec3;
//! use ferro_core::{AssetPath, Tick};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // Normally `SoundLibrary::load_dir(content_root)` and `engine.load(&library, content_root)`.
//! let shot = SoundDef::from_ron(
//!     r#"SoundDef(files: ["sounds/shot.wav"], volume: (0.9, 1.0), spatial: ())"#,
//!     "sounds/shot.ron",
//! )?;
//! let mut library = SoundLibrary::new();
//! library.insert(AssetPath::parse("sounds/shot.ron")?, shot);
//! let clips = BTreeMap::from([(AssetPath::parse("sounds/shot.wav")?, Clip::from_mono(8000, &[0.1; 800]))]);
//!
//! let mut engine = AudioEngine::new(NullBackend::new(), AudioSettings { seed: 42, ..Default::default() });
//! engine.load_clips(&library, clips)?;
//! engine.update(Tick(120)); // at the start of every tick
//! engine.play("sounds/shot.ron", PlayParams::at(Vec3::new(4.0, 0.0, -3.0)))?;
//!
//! let Some(SoundEvent::SoundPlayed(played)) = engine.take_events().pop() else { unreachable!() };
//! assert_eq!((played.tick, played.distance), (Tick(120), Some(5.0)));
//! assert!(played.pan > 0.0, "the shot is on the right");
//! # Ok(())
//! # }
//! ```

mod backend;
mod bus;
mod clip;
mod definition;
pub mod ecs;
mod engine;
mod error;
mod event;
mod files;
#[cfg(feature = "audio-device")]
mod kira_backend;
mod library;
mod locate;
mod null;
pub mod spatial;
pub mod variation;

/// The kira version this crate is built on, for custom `KiraBackend` settings and clips.
pub use kira;

pub use backend::{AudioBackend, BackendError, device_or_null};
pub use bus::{Bus, BusVolumes, MAX_GAIN, SILENT_GAIN, gain_to_db};
pub use clip::Clip;
pub use definition::{
    AUDIO_EXTENSIONS, MAX_PITCH, MIN_PITCH, Rolloff, SoundDef, Spatial, ValueRange,
};
pub use ecs::{
    AudioEmitter, AudioListener, AudioSystem, PlaySound, SYSTEMS, SoundLine, SoundLog, StopSound,
    event_records, register,
};
pub use engine::{ActiveVoice, AudioEngine, AudioSettings, PlayParams};
pub use error::AudioError;
pub use event::{BusVolumeChanged, EmitterId, SoundEvent, SoundHandle, SoundPlayed, SoundStopped};
#[cfg(feature = "audio-device")]
pub use kira_backend::{KiraBackend, StreamErrors};
pub use library::SoundLibrary;
pub use null::NullBackend;
