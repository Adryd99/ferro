//! The audio systems, in the order of [`SYSTEMS`](super::SYSTEMS) (ADR-0063). Each does
//! nothing without an [`AudioEngine`] resource; none writes a registered component or resource.

use std::collections::BTreeSet;

use ferro_core::{SimTime, Transform};
use ferro_ecs::{Event, With, World};

use super::components::{AudioEmitter, AudioListener};
use super::requests::{PlaySound, StopSound};
use super::state::{AudioState, EmitterNow};
use crate::engine::{AudioEngine, PlayParams};
use crate::event::{
    BusVolumeChanged, EmitterId, SoundEvent, SoundHandle, SoundPlayed, SoundStopped,
};

/// `audio_begin_tick` (phase `Input`): starts the engine's tick with `SimTime.tick`, so plays
/// are stamped with it, ended voices are released and playing 3D voices are re-spatialized.
///
/// # Panics
///
/// If the world has an engine but no `SimTime` (the app always inserts it).
pub fn begin_tick(world: &mut World) {
    let Some(mut engine) = world.get_resource_mut::<AudioEngine>() else {
        return;
    };
    let tick = world.resource::<SimTime>().tick;
    engine.update(tick);
}

/// `audio_listener` (phase `PostUpdate`): the listener is the `Transform` of the first entity
/// with an [`AudioListener`]; without one it stays where it was. A refused transform
/// (non-finite) is reported once and ignored.
pub fn update_listener(world: &mut World) {
    if !world.contains_resource::<AudioEngine>() {
        return;
    }
    ensure_state(world);
    let mut listeners = world.query_filtered::<&Transform, With<AudioListener>>();
    let Some((entity, transform)) = listeners.iter().next() else {
        return;
    };
    let mut engine = world.resource_mut::<AudioEngine>();
    world
        .resource_mut::<AudioState>()
        .set_listener(&mut engine, entity, transform);
}

/// `audio_requests` (phase `PostUpdate`): runs the [`PlaySound`] and [`StopSound`] requests of
/// the tick in the order they were sent. A refused play is a warning in the `tracing` log.
///
/// # Panics
///
/// If the world has an engine but the audio types were not registered with
/// [`register`](super::register).
pub fn process_requests(world: &mut World) {
    if !world.contains_resource::<AudioEngine>() {
        return;
    }
    expect_registered::<PlaySound>(world);
    expect_registered::<StopSound>(world);
    let plays = world.events::<PlaySound>().to_vec();
    let stops = world.events::<StopSound>().to_vec();
    if plays.is_empty() && stops.is_empty() {
        return;
    }
    let order = request_order(world, plays.len(), stops.len());
    let emitter_voices = world
        .get_resource::<AudioState>()
        .map(|state| state.emitter_handles())
        .unwrap_or_default();
    let mut engine = world.resource_mut::<AudioEngine>();
    for request in order {
        match request {
            Request::Play(index) => play(world, &mut engine, &plays[index]),
            Request::Stop(index) => stop(&mut engine, &stops[index], &emitter_voices),
        }
    }
}

/// `audio_emitters` (phase `PostUpdate`): keeps the sound of every [`AudioEmitter`] playing
/// from its entity, in entity order, and stops those whose component or entity is gone.
pub fn update_emitters(world: &mut World) {
    if !world.contains_resource::<AudioEngine>() {
        return;
    }
    ensure_state(world);
    let now: Vec<EmitterNow> = world
        .query::<(&AudioEmitter, Option<&Transform>)>()
        .iter()
        .map(|(entity, (emitter, transform))| EmitterNow {
            entity,
            emitter: emitter.clone(),
            position: transform.map(|transform| transform.translation),
        })
        .collect();
    let mut engine = world.resource_mut::<AudioEngine>();
    world
        .resource_mut::<AudioState>()
        .sync_emitters(&mut engine, &now);
}

/// `audio_log` (phase `PostUpdate`): sends the events the engine logged since the last call
/// ([`SoundPlayed`], [`SoundStopped`], [`BusVolumeChanged`]) as ECS events, in their order, so
/// that the app writes them to `out/events.jsonl` with their tick, entity and sequence number.
///
/// # Panics
///
/// If the world has an engine but the audio types were not registered with
/// [`register`](super::register).
pub fn log_sound_events(world: &mut World) {
    let events = match world.get_resource_mut::<AudioEngine>() {
        Some(mut engine) => engine.take_events(),
        None => return,
    };
    if events.is_empty() {
        return;
    }
    expect_registered::<SoundPlayed>(world);
    expect_registered::<SoundStopped>(world);
    expect_registered::<BusVolumeChanged>(world);
    for event in events {
        match event {
            SoundEvent::SoundPlayed(event) => world.send_event(event),
            SoundEvent::SoundStopped(event) => world.send_event(event),
            SoundEvent::BusVolumeChanged(event) => world.send_event(event),
        }
    }
}

/// Adds the bookkeeping of the audio systems if [`register`](super::register) did not.
fn ensure_state(world: &mut World) {
    if !world.contains_resource::<AudioState>() {
        world.insert_resource(AudioState::default());
    }
}

/// Panics with the fix when the event `E` is not in the world.
fn expect_registered<E: Event>(world: &World) {
    assert!(
        world.contains_event::<E>(),
        "event `{}` is not in the world: call ferro_audio::register(world) during setup \
         (ADR-0063)",
        E::NAME
    );
}

/// One request of the tick: the index in its queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    /// A [`PlaySound`].
    Play(usize),
    /// A [`StopSound`].
    Stop(usize),
}

/// The requests of the tick in the order they were sent. The queues keep the order of each
/// type; when both have requests, their world sequence numbers come from the event records
/// (`ferro_ecs` has no per-type accessor for them).
fn request_order(world: &World, plays: usize, stops: usize) -> Vec<Request> {
    let queued = || {
        (0..plays)
            .map(Request::Play)
            .chain((0..stops).map(Request::Stop))
            .collect::<Vec<_>>()
    };
    if plays == 0 || stops == 0 {
        return queued();
    }
    let records = match world.event_records() {
        Ok(records) => records,
        Err(err) => {
            tracing::warn!(
                error = %err,
                "cannot read the order of the audio requests; plays run before stops"
            );
            return queued();
        }
    };
    let (mut play, mut stop) = (0, 0);
    let mut order = Vec::with_capacity(plays + stops);
    for record in &records {
        if record.kind == PlaySound::NAME {
            order.push(Request::Play(play));
            play += 1;
        } else if record.kind == StopSound::NAME {
            order.push(Request::Stop(stop));
            stop += 1;
        }
    }
    // The records list the same queues; anything else would be a bug of the ECS.
    if (play, stop) == (plays, stops) {
        order
    } else {
        queued()
    }
}

/// Plays one request: from the emitter's position when the request gives none.
fn play(world: &World, engine: &mut AudioEngine, request: &PlaySound) {
    let position = request.position.or_else(|| {
        let emitter = request.emitter?;
        world
            .get::<Transform>(emitter)
            .map(|transform| transform.translation)
    });
    let params = PlayParams {
        emitter: request.emitter.map(EmitterId::from),
        position,
        volume: request.volume,
        pitch: request.pitch,
    };
    if let Err(err) = engine.play(&request.sound, params) {
        tracing::warn!(
            tick = engine.tick().0,
            sound = request.sound.as_str(),
            emitter = request.emitter.map(|entity| entity.to_string()),
            error = %err,
            "PlaySound refused; nothing plays"
        );
    }
}

/// Stops the voices of requests that match `request`, in play order; the voices of emitters
/// (`emitter_voices`) are left alone.
fn stop(engine: &mut AudioEngine, request: &StopSound, emitter_voices: &BTreeSet<SoundHandle>) {
    let emitter = request.emitter.map(EmitterId::from);
    let matching: Vec<SoundHandle> = engine
        .voices()
        .filter(|voice| {
            !emitter_voices.contains(&voice.handle)
                && emitter.is_none_or(|emitter| voice.emitter == Some(emitter))
                && request
                    .sound
                    .as_deref()
                    .is_none_or(|sound| voice.sound == sound)
        })
        .map(|voice| voice.handle)
        .collect();
    for handle in matching {
        engine.stop(handle);
    }
}
