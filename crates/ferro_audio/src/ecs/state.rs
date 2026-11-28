//! What the audio systems remember between ticks: the engine they work with, the voices they
//! started for `AudioEmitter` components and for requests, the requests they ran in this tick
//! and the problems already reported. Audio-side state in a resource that is never registered,
//! so it is in no snapshot and no state hash (ADR-0007, ADR-0063).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::math::Vec3;
use ferro_core::{Tick, Transform};
use ferro_ecs::{Entity, Resource};

use super::components::AudioEmitter;
use super::requests::{PlaySound, StopSound};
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

/// The requests `audio_requests` ran in one tick: the first ones of each queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Handled {
    /// The tick.
    pub(crate) tick: Tick,
    /// [`PlaySound`] requests run.
    pub(crate) plays: usize,
    /// [`StopSound`] requests run.
    pub(crate) stops: usize,
}

/// The bookkeeping of the audio systems.
#[derive(Debug, Default)]
pub(crate) struct AudioState {
    /// [`AudioEngine::instance`] of the engine the voices below belong to.
    engine: Option<u64>,
    /// The voices started for `AudioEmitter` components, by entity.
    emitters: BTreeMap<Entity, Started>,
    /// The voices started by [`PlaySound`] requests that may still play: what [`StopSound`]
    /// stops.
    requested: BTreeSet<SoundHandle>,
    /// The requests run in the last tick; `None` when it had no engine.
    handled: Option<Handled>,
    /// Whether requests sent after `audio_requests` were reported.
    late_warned: bool,
    /// Whether a refused listener transform was reported (until one is accepted again).
    listener_warned: bool,
    /// Whether an `AudioListener` without `Transform` was reported (until there is none).
    unplaced_listener_warned: bool,
    /// The causes already reported for refused play requests, by sound id, until it plays.
    refused: BTreeMap<String, BTreeSet<&'static str>>,
}

impl Resource for AudioState {
    const NAME: &'static str = "AudioState";
}

impl AudioState {
    /// Forgets the voices of a previous engine when `engine` replaced it: its emitters start
    /// again and stop requests never reach a voice of the old engine (handles restart at 1).
    pub(crate) fn track(&mut self, engine: &AudioEngine) {
        if self.engine != Some(engine.instance()) {
            self.engine = Some(engine.instance());
            self.emitters.clear();
            self.requested.clear();
        }
    }

    /// Starts the requests of a tick on `engine`: `plays` and `stops` are the lengths of the
    /// queues it runs. Forgets the requested voices that ended.
    pub(crate) fn begin_requests(&mut self, engine: &AudioEngine, plays: usize, stops: usize) {
        self.track(engine);
        self.requested.retain(|&handle| engine.is_playing(handle));
        self.handled = Some(Handled {
            tick: engine.tick(),
            plays,
            stops,
        });
    }

    /// Records that the last tick ran no request because there was no engine.
    pub(crate) fn without_engine(&mut self) {
        self.handled = None;
    }

    /// The requests run in the last tick.
    pub(crate) fn handled(&self) -> Option<Handled> {
        self.handled
    }

    /// Remembers a voice started by a request (stop requests may stop it) and that its sound
    /// plays again, so a new refusal of it is reported.
    pub(crate) fn played(&mut self, request: &PlaySound, handle: SoundHandle) {
        self.requested.insert(handle);
        self.refused.remove(request.sound.as_str());
    }

    /// Reports a play request the engine refused: a warning the first time for a sound and a
    /// cause until the sound plays, then at debug level, so a request repeated every tick does
    /// not flood the log.
    pub(crate) fn refused_play(&mut self, tick: Tick, request: &PlaySound, err: &AudioError) {
        let cause = cause(err);
        let first = match self.refused.get_mut(request.sound.as_str()) {
            Some(causes) => causes.insert(cause),
            None => {
                let causes = BTreeSet::from([cause]);
                self.refused.insert(request.sound.clone(), causes);
                true
            }
        };
        let emitter = request.emitter.map(|entity| entity.to_string());
        if first {
            tracing::warn!(
                tick = tick.0,
                sound = request.sound.as_str(),
                emitter,
                error = %err,
                "PlaySound refused, nothing plays; the same refusal is logged at debug level \
                 until the sound plays"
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

    /// Stops, in play order, the voices started by requests that match both filters of
    /// `request`; voices of emitters and voices played directly on the engine are left alone.
    pub(crate) fn stop(&mut self, engine: &mut AudioEngine, request: &StopSound) {
        let emitter = request.emitter.map(EmitterId::from);
        let sound = request.sound.as_deref();
        let matching: Vec<SoundHandle> = self
            .requested
            .iter()
            .copied()
            .filter(|&handle| {
                engine.voice(handle).is_some_and(|voice| {
                    emitter.is_none_or(|emitter| voice.emitter == Some(emitter))
                        && sound.is_none_or(|sound| voice.sound == sound)
                })
            })
            .collect();
        for handle in matching {
            engine.stop(handle);
            self.requested.remove(&handle);
        }
    }

    /// Reports requests sent after `audio_requests` ran in their tick (they never run): a
    /// warning the first time, then at debug level.
    pub(crate) fn late_requests(&mut self, tick: Tick, sounds: &[&str], stops: usize) {
        if self.late_warned {
            tracing::debug!(
                tick = tick.0,
                plays = ?sounds,
                stops,
                "audio requests sent after audio_requests were dropped"
            );
            return;
        }
        self.late_warned = true;
        tracing::warn!(
            tick = tick.0,
            plays = ?sounds,
            stops,
            "audio requests sent after the audio_requests system of their tick were dropped: \
             add every audio system after the game's systems (ADR-0063); later drops are \
             logged at debug level"
        );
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

    /// Reports, once until there is none, an entity with `AudioListener` but no `Transform`:
    /// it cannot be the listener.
    pub(crate) fn unplaced_listener(&mut self, tick: Tick, unplaced: Option<Entity>) {
        let Some(entity) = unplaced else {
            self.unplaced_listener_warned = false;
            return;
        };
        if !self.unplaced_listener_warned {
            tracing::warn!(
                tick = tick.0,
                entity = %entity,
                "entity has AudioListener but no Transform, so it is not the listener: give it \
                 a Transform"
            );
            self.unplaced_listener_warned = true;
        }
    }

    /// Brings the voices in line with the emitters of this tick (`now`, in entity order):
    /// first stops the voices of emitters that are gone, then, in entity order, moves the
    /// voices that play, starts again those that ended or were refused and restarts those
    /// whose component changed.
    pub(crate) fn sync_emitters(&mut self, engine: &mut AudioEngine, now: &[EmitterNow]) {
        self.track(engine);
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
                started.stop(engine);
            }
        }
        for current in now {
            let Some(started) = self.emitters.get_mut(&current.entity) else {
                let started = Started::new(engine, current);
                self.emitters.insert(current.entity, started);
                continue;
            };
            if !started.emitter.same_as(&current.emitter) {
                started.stop(engine);
                *started = Started::new(engine, current);
                continue;
            }
            match started.playing(engine) {
                Some(handle) => started.follow(engine, handle, current),
                // Ended or refused: the entity keeps emitting.
                None => started.start(engine, current),
            }
        }
    }
}

/// The kind of a refusal, for reporting it once.
fn cause(err: &AudioError) -> &'static str {
    match err {
        AudioError::Content(_) => "content",
        AudioError::UnknownSound(_) => "unknown sound",
        AudioError::InvalidValue { what, .. } => what,
        AudioError::Backend(_) => "backend",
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

    /// The voice, while it plays. The engine is the one that started it: [`AudioState::track`]
    /// forgets every voice of a replaced engine.
    fn playing(&self, engine: &AudioEngine) -> Option<SoundHandle> {
        self.handle.filter(|&handle| engine.is_playing(handle))
    }

    /// Stops the voice, if it still plays.
    fn stop(&self, engine: &mut AudioEngine) {
        if let Some(handle) = self.playing(engine) {
            engine.stop(handle);
        }
    }
}
