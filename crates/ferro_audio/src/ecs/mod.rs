//! The audio engine in the ECS (ADR-0063): the [`AudioEngine`] resource, the listener and
//! emitter components, the play and stop requests sent by gameplay, the systems that run them
//! and the sound lines of the shared event log.
//!
//! Audio never writes the simulated state (ADR-0007): the engine, the bookkeeping of the
//! systems and the [`SoundLog`] are resources that are not registered; the systems only read
//! `SimTime`, `WorldRng`, `Transform`, [`AudioListener`], [`AudioEmitter`] and the requests,
//! and send no event. The engine's records ([`SoundPlayed`](crate::SoundPlayed),
//! [`SoundStopped`](crate::SoundStopped), [`BusVolumeChanged`](crate::BusVolumeChanged))
//! become lines of the event log through the [`SoundLog`] and [`event_records`] without taking
//! a world sequence number: the state hash is the same with or without audio, with any
//! backend, content, bus volume or engine (ADR-0011).
//!
//! # Wiring (in `ferro_app`)
//!
//! ```text
//! // Before `build()`: the engine with the game's sounds. Content problems are an
//! // `AudioError` whose diagnostics name file, line and field: report them and exit.
//! let library = SoundLibrary::load_dir(content_root)?;
//! // Headless: AudioEngine::null(..); windowed: AudioEngine::new(device_or_null(), ..).
//! let mut engine = AudioEngine::null(AudioSettings::default()); // seed: set every tick
//! engine.load(&library, content_root)?;
//! builder.insert_resource(engine);
//! builder.add_startup("audio", ferro_audio::register);
//! // After the game's own systems, in this order:
//! for system in ferro_audio::SYSTEMS {
//!     let phase = Phase::ALL.into_iter().find(|phase| phase.name() == system.phase);
//!     builder.add_system(phase.expect("an app phase"), system.name, system.run);
//! }
//! // After every tick, `events.jsonl` gets the sound lines too:
//! for record in ferro_audio::event_records(app.world())? {
//!     files.event(&EventLine::new(tick, record))?; // instead of `World::event_records`
//! }
//! ```
//!
//! In a tick: `audio_begin_tick` (end of `Input`) starts the engine's tick; gameplay sends
//! [`PlaySound`] and [`StopSound`]; then, last in `PostUpdate`, the listener follows its entity,
//! the requests run in the order they were sent, the emitters follow theirs and the engine's
//! records of the tick go to the [`SoundLog`], which [`event_records`] merges into the log:
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use ferro_audio::{AudioEngine, AudioSettings, Clip, PlaySound, SYSTEMS, SoundDef};
//! use ferro_audio::{SoundEvent, SoundLibrary, SoundLog};
//! use ferro_core::math::Vec3;
//! use ferro_core::{AssetPath, SimTime, TickRate, Transform};
//! use ferro_ecs::{Name, World};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut world = World::new();
//! ferro_audio::register(&mut world)?;
//! world.insert_resource(SimTime::new(TickRate::DEFAULT));
//! let text = r#"SoundDef(files: ["sounds/shot.wav"], spatial: ())"#;
//! let shot = SoundDef::from_ron(text, "sounds/shot.ron")?;
//! let mut library = SoundLibrary::new();
//! library.insert(AssetPath::parse("sounds/shot.ron")?, shot);
//! let clip = Clip::from_mono(8000, &[0.0; 800]);
//! let clips = BTreeMap::from([(AssetPath::parse("sounds/shot.wav")?, clip)]);
//! let mut engine = AudioEngine::null(AudioSettings::default());
//! engine.load_clips(&library, clips)?;
//! world.insert_resource(engine);
//! let bot = Transform::from_translation(Vec3::new(3.0, 0.0, -4.0));
//! let bot = world.spawn((Name::new("bot_1"), bot))?;
//!
//! // One tick as `ferro_app` runs it (the listener stays at the origin).
//! let run = |world: &mut World, phase: &str| {
//!     for system in SYSTEMS.iter().filter(|system| system.phase == phase) {
//!         (system.run)(world);
//!     }
//! };
//! run(&mut world, "Input");
//! world.send_event(PlaySound::new("sounds/shot.ron").with_emitter(bot)); // gameplay
//! run(&mut world, "PostUpdate");
//!
//! let line = world.resource::<SoundLog>().lines()[0].clone();
//! let SoundEvent::SoundPlayed(played) = line.event else { unreachable!() };
//! assert_eq!(played.distance, Some(5.0));
//! assert_eq!(world.event_seq(), 1, "only the request took a sequence number");
//! let records = ferro_audio::event_records(&world)?; // what `events.jsonl` gets
//! let shot = &records[1];
//! assert_eq!((shot.kind, shot.entity_name.as_deref()), ("SoundPlayed", Some("bot_1")));
//! # Ok(())
//! # }
//! ```

mod components;
mod log;
mod requests;
mod state;
mod systems;

use ferro_core::{SimTime, WorldRng};
use ferro_ecs::{EcsError, Resource, World};

pub use self::components::{AudioEmitter, AudioListener};
pub use self::log::{SoundLine, SoundLog, event_records};
pub use self::requests::{PlaySound, StopSound};
use self::state::AudioState;
pub use self::systems::{
    begin_tick, log_sound_events, process_requests, update_emitters, update_listener,
};
use crate::engine::{AudioEngine, AudioSettings};

/// The engine with a boxed backend is the audio resource of a world. It is not registered: it
/// is in no snapshot and no state hash. Only this type is a resource, so an engine on a
/// concrete backend cannot be inserted by mistake where the systems would not find it.
impl Resource for AudioEngine {
    const NAME: &'static str = "AudioEngine";
}

/// One system of the audio integration, for `AppBuilder::add_system`.
#[derive(Debug, Clone, Copy)]
pub struct AudioSystem {
    /// Unique system name, as metrics and logs show it.
    pub name: &'static str,
    /// The `ferro_app` phase it belongs to, as `Phase::name` writes it.
    pub phase: &'static str,
    /// The system.
    pub run: fn(&mut World),
}

/// Every audio system in execution order; add them all, in this order, after the game's own
/// systems, so that `audio_begin_tick` runs before the phases that request sounds and the
/// `PostUpdate` ones see every request of the tick (ADR-0063).
pub const SYSTEMS: [AudioSystem; 5] = [
    AudioSystem {
        name: "audio_begin_tick",
        phase: "Input",
        run: begin_tick,
    },
    AudioSystem {
        name: "audio_listener",
        phase: "PostUpdate",
        run: update_listener,
    },
    AudioSystem {
        name: "audio_requests",
        phase: "PostUpdate",
        run: process_requests,
    },
    AudioSystem {
        name: "audio_emitters",
        phase: "PostUpdate",
        run: update_emitters,
    },
    AudioSystem {
        name: "audio_log",
        phase: "PostUpdate",
        run: log_sound_events,
    },
];

/// Registers the audio components ([`AudioListener`], [`AudioEmitter`]) and the requests
/// ([`PlaySound`], [`StopSound`]), and adds the resources of the audio systems that are never
/// registered (their bookkeeping and the [`SoundLog`]). Has the signature of a startup
/// function; calling it twice changes nothing.
pub fn register(world: &mut World) -> Result<(), EcsError> {
    world.register::<AudioListener>()?;
    world.register::<AudioEmitter>()?;
    world.register_event::<PlaySound>()?;
    world.register_event::<StopSound>()?;
    if !world.contains_resource::<AudioState>() {
        world.insert_resource(AudioState::default());
    }
    if !world.contains_resource::<SoundLog>() {
        world.insert_resource(SoundLog::default());
    }
    Ok(())
}

impl AudioSettings {
    /// The settings of the audio engine of `world`: its tick rate (`SimTime`) and, as audio
    /// seed, the world seed (`WorldRng`, ADR-0063); defaults for a missing resource. The audio
    /// systems give them to the engine at every tick.
    pub fn for_world(world: &World) -> Self {
        let defaults = Self::default();
        Self {
            seed: world
                .get_resource::<WorldRng>()
                .map_or(defaults.seed, |rng| rng.seed()),
            tick_rate: world
                .get_resource::<SimTime>()
                .map_or(defaults.tick_rate, |time| time.rate),
        }
    }
}

#[cfg(test)]
mod tests;
