//! The audio systems, in the order of [`SYSTEMS`](super::SYSTEMS) (ADR-0063). Each does
//! nothing without an [`AudioEngine`] resource; none writes a registered component or resource
//! and none sends an event.

use ferro_core::{SimTime, Transform};
use ferro_ecs::{Event, With, Without, World};

use super::components::{AudioEmitter, AudioListener};
use super::log::{SoundLine, SoundLog};
use super::requests::{PlaySound, StopSound};
use super::state::{AudioState, EmitterNow};
use crate::engine::{AudioEngine, AudioSettings, PlayParams};
use crate::event::EmitterId;

/// `audio_begin_tick` (phase `Input`): gives the engine the world's seed and tick rate
/// ([`AudioSettings::for_world`]), so the audio seed is always the world seed (ADR-0063), then
/// starts the engine's tick with `SimTime.tick`: plays are stamped with it, ended voices are
/// released and playing 3D voices are re-spatialized.
///
/// # Panics
///
/// If the world has an engine but no `SimTime` (the app always inserts it).
pub fn begin_tick(world: &mut World) {
    let Some(mut engine) = world.get_resource_mut::<AudioEngine>() else {
        return;
    };
    let tick = world.resource::<SimTime>().tick;
    engine.set_settings(AudioSettings::for_world(world));
    engine.update(tick);
}

/// `audio_listener` (phase `PostUpdate`): the listener is the `Transform` of the first entity,
/// in entity order, with both an [`AudioListener`] and a `Transform`; without one it stays
/// where it was. A refused transform (non-finite) and an `AudioListener` without `Transform`
/// are reported once.
pub fn update_listener(world: &mut World) {
    if !world.contains_resource::<AudioEngine>() {
        return;
    }
    ensure_state(world);
    let unplaced = world
        .query_filtered::<&AudioListener, Without<Transform>>()
        .iter()
        .next()
        .map(|(entity, _)| entity);
    let mut listeners = world.query_filtered::<&Transform, With<AudioListener>>();
    let mut engine = world.resource_mut::<AudioEngine>();
    let mut state = world.resource_mut::<AudioState>();
    state.unplaced_listener(engine.tick(), unplaced);
    if let Some((entity, transform)) = listeners.iter().next() {
        state.set_listener(&mut engine, entity, transform);
    }
}

/// `audio_requests` (phase `PostUpdate`): runs the [`PlaySound`] and [`StopSound`] requests of
/// the tick in the order they were sent. A refused play is a warning in the `tracing` log (once
/// per sound and cause until the sound plays, then at debug level).
///
/// # Panics
///
/// If the world has an engine but the audio types were not registered with
/// [`register`](super::register).
pub fn process_requests(world: &mut World) {
    if !world.contains_resource::<AudioEngine>() {
        if let Some(mut state) = world.get_resource_mut::<AudioState>() {
            state.without_engine();
        }
        return;
    }
    expect_registered::<PlaySound>(world);
    expect_registered::<StopSound>(world);
    ensure_state(world);
    let plays = world.events::<PlaySound>().to_vec();
    let stops = world.events::<StopSound>().to_vec();
    let mut engine = world.resource_mut::<AudioEngine>();
    let mut state = world.resource_mut::<AudioState>();
    state.begin_requests(&engine, plays.len(), stops.len());
    if plays.is_empty() && stops.is_empty() {
        return;
    }
    for request in request_order(world, plays.len(), stops.len()) {
        match request {
            Request::Play(index) => play(world, &mut engine, &mut state, &plays[index]),
            Request::Stop(index) => state.stop(&mut engine, &stops[index]),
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

/// `audio_log` (phase `PostUpdate`, last): moves the records the engine logged since the last
/// call into the [`SoundLog`], in their order, with the emitter's name and as `seq` the number
/// of world events sent so far. It sends no event: the app writes the lines with
/// [`event_records`](super::event_records).
pub fn log_sound_events(world: &mut World) {
    let Some(events) = world
        .get_resource_mut::<AudioEngine>()
        .map(|mut engine| engine.take_events())
    else {
        if let Some(mut log) = world.get_resource_mut::<SoundLog>() {
            log.set(Vec::new());
        }
        return;
    };
    let seq = world.event_seq();
    let lines: Vec<SoundLine> = events
        .into_iter()
        .map(|event| SoundLine {
            seq,
            entity_name: event
                .emitter()
                .and_then(|emitter| world.name_of(emitter.entity()))
                .map(str::to_owned),
            event,
        })
        .collect();
    if !world.contains_resource::<SoundLog>() {
        world.insert_resource(SoundLog::default());
    }
    world.resource_mut::<SoundLog>().set(lines);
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
fn play(world: &World, engine: &mut AudioEngine, state: &mut AudioState, request: &PlaySound) {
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
    match engine.play(&request.sound, params) {
        Ok(handle) => state.played(request, handle),
        Err(err) => state.refused_play(engine.tick(), request, &err),
    }
}
