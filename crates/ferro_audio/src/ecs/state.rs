//! What the audio systems remember between ticks: which voice plays the sound of which
//! `AudioEmitter`, and which problems were already reported. Audio-side state in a resource
//! that is never registered, so it is in no snapshot and no state hash (ADR-0007, ADR-0063).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::math::Vec3;
use ferro_core::{Tick, Transform};
use ferro_ecs::{Entity, Resource};

use super::components::AudioEmitter;
use super::requests::PlaySound;
use crate::engine::{AudioEngine, PlayParams};
use crate::error::AudioError;
use crate::event::{EmitterId, SoundHandle};

/// An entity with an `AudioEmitter` this tick, with its position.
#[derive(Debug, Clone)]
pub(crate) struct EmitterNow {
    /// The entity.
    pub(crate) entity: Entity,
    /// Its component.
    pub(crate) emitter: AudioEmitter,
    /// The translation of its `Transform`, if it has one.
    pub(crate) position: Option<Vec3>,
}

/// The bookkeeping of the audio systems.
#[derive(Debug, Default)]
pub(crate) struct AudioState {
    /// The voices started for `AudioEmitter` components, by entity.
    emitters: BTreeMap<Entity, Started>,
    /// Whether a refused listener transform was reported (until one is accepted again).
    listener_warned: bool,
    /// Sound ids of the play requests already reported as refused.
    refused_sounds: BTreeSet<String>,
}

impl Resource for AudioState {
    const NAME: &'static str = "AudioState";
}

impl AudioState {
    /// The voices of `engine` that play the sound of an emitter (requests must not stop them).
    pub(crate) fn emitter_voices(&self, engine: &AudioEngine) -> BTreeSet<SoundHandle> {
        self.emitters
            .iter()
            .filter_map(|(&entity, started)| started.playing(engine, entity))
            .collect()
    }

    /// Reports a play request the engine refused: a warning the first time for each sound id,
    /// then at debug level, so a request repeated every tick does not flood the log.
    pub(crate) fn refused_play(&mut self, tick: Tick, request: &PlaySound, err: &AudioError) {
        let emitter = request.emitter.map(|entity| entity.to_string());
        if self.refused_sounds.insert(request.sound.clone()) {
            tracing::warn!(
                tick = tick.0,
                sound = request.sound.as_str(),
                emitter,
                error = %err,
                "PlaySound refused, nothing plays; later refusals of this sound are logged at \
                 debug level"
            );
        } else {
            tracing::debug!(
                tick = tick.0,
                sound = request.sound.as_str(),
                emitter,
                error = %err,
                "PlaySound refused"
            );
        }
    }

    /// Makes the transform of `entity` the listener; a refused one (non-finite) is reported
    /// once until a valid one arrives, and the listener stays where it was.
    pub(crate) fn set_listener(
        &mut self,
        engine: &mut AudioEngine,
        entity: Entity,
        transform: &Transform,
    ) {
        match engine.set_listener(transform) {
            Ok(()) => self.listener_warned = false,
            Err(err) => {
                if !self.listener_warned {
                    tracing::warn!(
                        tick = engine.tick().0,
                        entity = %entity,
                        error = %err,
                        "AudioListener transform refused; the listener stays where it was"
                    );
                    self.listener_warned = true;
                }
            }
        }
    }

    /// Brings the voices in line with the emitters of this tick (`now`, in entity order):
    /// first stops the voices of emitters that are gone, then, in entity order, moves the
    /// voices that play, starts again those that ended or were refused and restarts those
    /// whose component changed.
    pub(crate) fn sync_emitters(&mut self, engine: &mut AudioEngine, now: &[EmitterNow]) {
        let gone: Vec<Entity> = self
            .emitters
            .keys()
            .filter(|&entity| {
                now.binary_search_by_key(entity, |current| current.entity)
                    .is_err()
            })
            .copied()
            .collect();
        for entity in gone {
            if let Some(started) = self.emitters.remove(&entity) {
                started.stop(engine, entity);
            }
        }
        for current in now {
            let Some(started) = self.emitters.get_mut(&current.entity) else {
                let started = Started::new(engine, current);
                self.emitters.insert(current.entity, started);
                continue;
            };
            if !started.emitter.same_as(&current.emitter) {
                started.stop(engine, current.entity);
                *started = Started::new(engine, current);
                continue;
            }
            match started.playing(engine, current.entity) {
                Some(handle) => started.follow(engine, handle, current),
                // Ended, refused or from a replaced engine: the entity keeps emitting.
                None => started.start(engine, current),
            }
        }
    }
}

/// What was started for one emitter.
#[derive(Debug, Clone)]
struct Started {
    /// The component value the voice was started for.
    emitter: AudioEmitter,
    /// The voice; `None` while the engine refuses this value.
    handle: Option<SoundHandle>,
    /// Whether the refusal of this value was reported (until it plays).
    refusal_warned: bool,
    /// Whether a refused position was reported (until a valid one arrives).
    position_warned: bool,
}

impl Started {
    /// Plays the sound of `current` and remembers its voice.
    fn new(engine: &mut AudioEngine, current: &EmitterNow) -> Self {
        let mut started = Self {
            emitter: current.emitter.clone(),
            handle: None,
            refusal_warned: false,
            position_warned: false,
        };
        started.start(engine, current);
        started
    }

    /// Plays the sound of `current` from its position. A refusal (unknown sound, invalid
    /// multiplier or position) is reported once per value and tried again every tick, so a
    /// sound loaded later (hot reload) starts as soon as it exists; a refused play changes
    /// nothing in the engine.
    fn start(&mut self, engine: &mut AudioEngine, current: &EmitterNow) {
        let params = PlayParams {
            emitter: Some(EmitterId::from(current.entity)),
            position: current.position,
            volume: current.emitter.volume,
            pitch: current.emitter.pitch,
        };
        match engine.play(&current.emitter.sound, params) {
            Ok(handle) => {
                self.handle = Some(handle);
                self.refusal_warned = false;
            }
            Err(err) => {
                self.handle = None;
                if !self.refusal_warned {
                    tracing::warn!(
                        tick = engine.tick().0,
                        entity = %current.entity,
                        sound = current.emitter.sound.as_str(),
                        error = %err,
                        "AudioEmitter refused; tried again every tick, reported once"
                    );
                    self.refusal_warned = true;
                }
            }
        }
    }

    /// Moves the voice to its entity's position (heard from the next tick); a refused
    /// position is reported once until a valid one arrives.
    fn follow(&mut self, engine: &mut AudioEngine, handle: SoundHandle, current: &EmitterNow) {
        let Some(position) = current.position else {
            return;
        };
        match engine.set_position(handle, position) {
            Ok(_) => self.position_warned = false,
            Err(err) => {
                if !self.position_warned {
                    tracing::warn!(
                        tick = engine.tick().0,
                        entity = %current.entity,
                        error = %err,
                        "AudioEmitter position refused; the sound stays where it was"
                    );
                    self.position_warned = true;
                }
            }
        }
    }

    /// The voice, if it still plays this emitter's sound for `entity`: a handle of an engine
    /// that replaced the previous one never moves or stops another voice.
    fn playing(&self, engine: &AudioEngine, entity: Entity) -> Option<SoundHandle> {
        let handle = self.handle?;
        let voice = engine.voice(handle)?;
        let owned =
            voice.emitter == Some(EmitterId::from(entity)) && voice.sound == self.emitter.sound;
        owned.then_some(handle)
    }

    /// Stops the voice, if it still plays.
    fn stop(&self, engine: &mut AudioEngine, entity: Entity) {
        if let Some(handle) = self.playing(engine, entity) {
            engine.stop(handle);
        }
    }
}
