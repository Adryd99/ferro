//! The sound lines of the shared event log (ADR-0063): the engine's records of a tick, kept in a
//! resource that is never registered instead of being sent as world events. They take no world
//! sequence number, so the state hash never depends on audio (ADR-0011), and gameplay cannot
//! read them (ADR-0007).

use ferro_ecs::{EcsError, EventRecord, Resource, World};
use serde::Serialize;
use serde_json::Value;

use super::requests::{PlaySound, StopSound};
use super::state::AudioState;
use crate::event::{EmitterId, SoundEvent};

/// One sound line of the event log: a record of the engine and its place in the log.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundLine {
    /// Its `seq` in the log: the number of world events sent before it (`World::event_seq` when
    /// `audio_log` ran). The sound lines of a tick share it and come before the world event
    /// that has it.
    pub seq: u64,
    /// Name of the emitter's entity when the record was logged, if it had one.
    pub entity_name: Option<String>,
    /// The record.
    pub event: SoundEvent,
}

impl SoundLine {
    /// The line as a record of the event log (ADR-0014): `kind` = [`SoundEvent::name`], entity
    /// = the emitter's ([`EmitterId::entity`]), `data` = the record without `kind`, written
    /// like the data of world events.
    pub fn to_record(&self) -> Result<EventRecord, EcsError> {
        let kind = self.event.name();
        let data = match &self.event {
            SoundEvent::SoundPlayed(record) => to_json(record, kind)?,
            SoundEvent::SoundStopped(record) => to_json(record, kind)?,
            SoundEvent::BusVolumeChanged(record) => to_json(record, kind)?,
        };
        Ok(EventRecord {
            seq: self.seq,
            kind,
            entity: self.event.emitter().map(EmitterId::entity),
            entity_name: self.entity_name.clone(),
            by: None,
            by_name: None,
            data,
        })
    }
}

/// The sound lines of the last tick: the records `audio_log` took from the engine, in log
/// order. A resource that is never registered (in no snapshot and no state hash), added by
/// [`register`](super::register); `audio_log` replaces its lines at every run, so read it after
/// the tick, like the events of the tick.
#[derive(Debug, Default)]
pub struct SoundLog {
    lines: Vec<SoundLine>,
}

impl Resource for SoundLog {
    const NAME: &'static str = "SoundLog";
}

impl SoundLog {
    /// The sound lines of the last tick, in log order.
    pub fn lines(&self) -> &[SoundLine] {
        &self.lines
    }

    /// The lines as records of the event log.
    pub fn records(&self) -> Result<Vec<EventRecord>, EcsError> {
        self.lines.iter().map(SoundLine::to_record).collect()
    }

    /// Replaces the lines with those of this tick.
    pub(crate) fn set(&mut self, lines: Vec<SoundLine>) {
        self.lines = lines;
    }
}

/// The event log of the last tick with its sound lines: [`World::event_records`] with the
/// lines of the [`SoundLog`] merged in by `seq` (a sound line comes before the world events
/// with its number or a higher one). The app writes this to `out/events.jsonl` after every
/// tick instead of `World::event_records` (ADR-0063).
///
/// Call it after a tick. It also reports, once, the play and stop requests sent after
/// `audio_requests` ran in that tick: they were dropped, a sign that a game system runs after
/// the audio systems.
pub fn event_records(world: &World) -> Result<Vec<EventRecord>, EcsError> {
    report_late_requests(world);
    let events = world.event_records()?;
    match world.get_resource::<SoundLog>() {
        Some(log) => Ok(merge(events, log.records()?)),
        None => Ok(events),
    }
}

/// `events` and `sounds`, each in log order, merged by `seq`: a sound comes before the events
/// with its number or a higher one.
fn merge(events: Vec<EventRecord>, sounds: Vec<EventRecord>) -> Vec<EventRecord> {
    if sounds.is_empty() {
        return events;
    }
    let mut merged = Vec::with_capacity(events.len() + sounds.len());
    let mut events = events.into_iter().peekable();
    for sound in sounds {
        while let Some(event) = events.next_if(|event| event.seq < sound.seq) {
            merged.push(event);
        }
        merged.push(sound);
    }
    merged.extend(events);
    merged
}

/// Reports the requests the queues hold beyond those `audio_requests` ran in the last tick.
fn report_late_requests(world: &World) {
    let Some(mut state) = world.get_resource_mut::<AudioState>() else {
        return;
    };
    let Some(handled) = state.handled() else {
        return;
    };
    if !(world.contains_event::<PlaySound>() && world.contains_event::<StopSound>()) {
        return;
    }
    let plays = world.events::<PlaySound>();
    let late: Vec<&str> = plays
        .iter()
        .skip(handled.plays)
        .map(|request| request.sound.as_str())
        .collect();
    let late_stops = world
        .events::<StopSound>()
        .len()
        .saturating_sub(handled.stops);
    if !late.is_empty() || late_stops > 0 {
        state.late_requests(handled.tick, &late, late_stops);
    }
}

/// `value` as JSON the way the world writes the data of its events: through text, so that an
/// `f32` keeps its shortest form (`0.1`, not `0.10000000149011612`, ADR-0011).
fn to_json<T: Serialize>(value: &T, name: &str) -> Result<Value, EcsError> {
    let serialize_error = |err: serde_json::Error| EcsError::Serialize {
        name: name.to_owned(),
        message: err.to_string(),
    };
    let text = serde_json::to_vec(value).map_err(serialize_error)?;
    serde_json::from_slice(&text).map_err(serialize_error)
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_ecs::{Entity, EventRecord};
    use serde_json::json;

    use super::{SoundLine, merge};
    use crate::bus::Bus;
    use crate::event::{BusVolumeChanged, EmitterId, SoundEvent, SoundHandle, SoundStopped};

    fn record(seq: u64, kind: &'static str) -> EventRecord {
        EventRecord {
            seq,
            kind,
            entity: None,
            entity_name: None,
            by: None,
            by_name: None,
            data: json!({}),
        }
    }

    fn order(records: &[EventRecord]) -> Vec<(u64, &'static str)> {
        records
            .iter()
            .map(|record| (record.seq, record.kind))
            .collect()
    }

    #[test]
    fn sound_lines_come_before_the_world_events_with_their_number() {
        let events = vec![record(4, "A"), record(5, "B"), record(6, "C")];
        let sounds = vec![record(5, "s1"), record(5, "s2"), record(9, "s3")];
        assert_eq!(
            order(&merge(events.clone(), sounds)),
            [
                (4, "A"),
                (5, "s1"),
                (5, "s2"),
                (5, "B"),
                (6, "C"),
                (9, "s3")
            ]
        );
        assert_eq!(merge(events.clone(), Vec::new()), events);
        assert_eq!(order(&merge(Vec::new(), vec![record(0, "s")])), [(0, "s")]);
    }

    #[test]
    fn a_line_is_a_record_about_the_emitter_with_the_record_as_data() {
        let stopped = SoundLine {
            seq: 12,
            entity_name: Some("bot_1".into()),
            event: SoundEvent::SoundStopped(SoundStopped {
                tick: Tick(7),
                handle: SoundHandle(3),
                sound: "sounds/hum.ron".into(),
                emitter: Some(EmitterId::from_entity(4, 1)),
            }),
        };
        let record = stopped.to_record().expect("record");
        assert_eq!((record.seq, record.kind), (12, "SoundStopped"));
        assert_eq!(record.entity, Some(Entity::from_raw(4, 1)));
        assert_eq!(record.entity_name.as_deref(), Some("bot_1"));
        assert_eq!((record.by, record.by_name), (None, None));
        assert_eq!(
            record.data,
            json!({"tick": 7, "handle": 3, "sound": "sounds/hum.ron", "emitter": 0x1_0000_0004u64})
        );

        let changed = SoundLine {
            seq: 0,
            entity_name: None,
            event: SoundEvent::BusVolumeChanged(BusVolumeChanged {
                tick: Tick(1),
                bus: Bus::Music,
                volume: 0.1,
            }),
        };
        let record = changed.to_record().expect("record");
        assert_eq!((record.kind, record.entity), ("BusVolumeChanged", None));
        // Through JSON text, like world events: the `f32` keeps its shortest form.
        assert_eq!(record.data["volume"].to_string(), "0.1");
    }
}
