//! Events: typed queues filled during a tick and emptied at the start of the next one
//! (ADR-0010).
//!
//! Every event gets a world-wide sequence number when sent, so the event log lists events of
//! all types in the order they were sent. The app keeps the events sent between two ticks
//! (by startup functions or tools) for the next tick with [`World::clear_events_before`].

use std::any::{Any, TypeId};
use std::cell::{Cell, Ref, RefCell};
use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::component::Event;
use crate::entity::Entity;
use crate::error::EcsError;
use crate::world::World;

/// What the world records about an event when it is sent.
struct Meta {
    /// World-wide send order.
    seq: u64,
    /// Name of the event's entity at send time.
    entity_name: Option<String>,
    /// Name of the entity that caused the event, at send time.
    by_name: Option<String>,
}

/// Events of one type sent and not yet cleared, in send order.
struct Queue<E> {
    meta: Vec<Meta>,
    events: Vec<E>,
}

/// Storage of one event type.
struct EventQueue<E> {
    queue: RefCell<Queue<E>>,
}

/// Type-erased operations on a queue.
trait AnyQueue: Any + Send {
    /// Drops the events with a sequence number below `seq`.
    fn clear_before(&mut self, seq: u64);
}

impl<E: Event> AnyQueue for EventQueue<E> {
    fn clear_before(&mut self, seq: u64) {
        let queue = self.queue.get_mut();
        // Sequence numbers increase along a queue, so the events to drop are a prefix.
        let stale = queue.meta.partition_point(|meta| meta.seq < seq);
        queue.meta.drain(..stale);
        queue.events.drain(..stale);
    }
}

/// All event queues, in creation order, and the sequence counter.
#[derive(Default)]
pub(crate) struct EventQueues {
    by_type: BTreeMap<TypeId, usize>,
    queues: Vec<Box<dyn AnyQueue>>,
    next_seq: Cell<u64>,
}

impl EventQueues {
    fn queue<E: Event>(&self) -> Option<&EventQueue<E>> {
        let position = *self.by_type.get(&TypeId::of::<E>())?;
        let queue: &dyn Any = self.queues[position].as_ref();
        queue.downcast_ref()
    }

    /// Sequence number of the next event.
    pub(crate) fn next_seq(&self) -> u64 {
        self.next_seq.get()
    }

    /// Sets the sequence number of the next event (restoring a snapshot, with empty queues).
    pub(crate) fn set_next_seq(&mut self, seq: u64) {
        self.next_seq.set(seq);
    }
}

/// One logged event: what the event log (`events.jsonl`) writes for it, besides the tick.
#[derive(Debug, Clone, PartialEq)]
pub struct EventRecord {
    /// World-wide send order.
    pub seq: u64,
    /// Event name ([`Event::NAME`]).
    pub kind: &'static str,
    /// The entity the event is about (`#[event(entity)]`), if any.
    pub entity: Option<Entity>,
    /// Name of that entity when the event was sent, if it had one.
    pub entity_name: Option<String>,
    /// The entity that caused the event (`#[event(by)]`), if any.
    pub by: Option<Entity>,
    /// Name of that entity when the event was sent, if it had one.
    pub by_name: Option<String>,
    /// The event as JSON.
    pub data: Value,
}

impl World {
    /// Creates the queue of `E` (does nothing if it exists). Events must be added before
    /// they are sent or read; [`World::register_event`] also adds them to the event log.
    pub fn add_event<E: Event>(&mut self) {
        if self.events.by_type.contains_key(&TypeId::of::<E>()) {
            return;
        }
        self.events.queues.push(Box::new(EventQueue::<E> {
            queue: RefCell::new(Queue {
                meta: Vec::new(),
                events: Vec::new(),
            }),
        }));
        let position = self.events.queues.len() - 1;
        self.events.by_type.insert(TypeId::of::<E>(), position);
    }

    /// Whether the queue of `E` exists (added with [`World::add_event`] or registered).
    pub fn contains_event<E: Event>(&self) -> bool {
        self.events.by_type.contains_key(&TypeId::of::<E>())
    }

    /// Sends `event`: systems that run later in this tick read it with [`World::events`].
    ///
    /// # Panics
    ///
    /// If `E` was not added with [`World::add_event`], or its queue is being read.
    pub fn send_event<E: Event>(&self, event: E) {
        let queue = self.events.queue::<E>().unwrap_or_else(|| not_added::<E>());
        let mut queue = queue.queue.try_borrow_mut().unwrap_or_else(|_| {
            panic!(
                "cannot send event `{}` while its events are being read (a World::events \
                 guard is still alive)",
                E::NAME
            )
        });
        let seq = self.events.next_seq.get();
        self.events.next_seq.set(seq + 1);
        let name_of = |entity: Option<Entity>| {
            entity
                .and_then(|entity| self.names.name_of(entity))
                .map(str::to_owned)
        };
        queue.meta.push(Meta {
            seq,
            entity_name: name_of(event.entity()),
            by_name: name_of(event.by()),
        });
        queue.events.push(event);
    }

    /// The events of type `E` sent and not yet cleared (in a tick: those of this tick), in
    /// send order.
    ///
    /// # Panics
    ///
    /// If `E` was not added with [`World::add_event`], or an event `E` is being sent.
    pub fn events<E: Event>(&self) -> Ref<'_, [E]> {
        let queue = self.events.queue::<E>().unwrap_or_else(|| not_added::<E>());
        let queue = queue
            .queue
            .try_borrow()
            .unwrap_or_else(|_| panic!("cannot read events `{}` while one is being sent", E::NAME));
        Ref::map(queue, |queue| queue.events.as_slice())
    }

    /// Sequence number the next event will get: the number of events sent so far.
    pub fn event_seq(&self) -> u64 {
        self.events.next_seq()
    }

    /// Empties every event queue.
    pub fn clear_events(&mut self) {
        self.clear_events_before(self.event_seq());
    }

    /// Drops the events sent before sequence number `seq` and keeps the later ones. At the
    /// start of each tick the app drops the events of the previous tick (`seq` is
    /// [`World::event_seq`] at its end), so events sent between two ticks, e.g. by startup
    /// functions, belong to the next tick.
    pub fn clear_events_before(&mut self, seq: u64) {
        for queue in &mut self.events.queues {
            queue.clear_before(seq);
        }
    }

    /// The events of every registered event type, in send order, as the event log writes
    /// them (events added with [`World::add_event`] only are not logged).
    pub fn event_records(&self) -> Result<Vec<EventRecord>, EcsError> {
        let mut records = Vec::new();
        for entry in self.registry.events() {
            (entry.collect)(self, &mut records)?;
        }
        records.sort_by_key(|record| record.seq);
        Ok(records)
    }
}

/// Appends the records of the events `E` (registry hook).
pub(crate) fn collect_records<E: Event + Serialize>(
    world: &World,
    out: &mut Vec<EventRecord>,
) -> Result<(), EcsError> {
    let Some(queue) = world.events.queue::<E>() else {
        return Ok(());
    };
    let queue = queue
        .queue
        .try_borrow()
        .unwrap_or_else(|_| panic!("cannot log events `{}` while one is being sent", E::NAME));
    for (meta, event) in queue.meta.iter().zip(&queue.events) {
        out.push(EventRecord {
            seq: meta.seq,
            kind: E::NAME,
            entity: event.entity(),
            entity_name: meta.entity_name.clone(),
            by: event.by(),
            by_name: meta.by_name.clone(),
            data: crate::reflect::to_json(event, E::NAME)?,
        });
    }
    Ok(())
}

fn not_added<E: Event>() -> ! {
    panic!(
        "event `{}` is not in the world; add it with World::add_event or World::register_event \
         during setup",
        E::NAME
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::name::Name;
    use crate::test_util::{Damage, Health, Ping};
    use crate::world::World;

    fn world() -> World {
        let mut world = World::new();
        world.register_event::<Damage>().expect("register");
        world.add_event::<Ping>();
        world
    }

    #[test]
    fn events_are_readable_in_send_order_until_cleared() {
        let mut world = world();
        let bot = world
            .spawn((Name::new("bot"), Health::new(10)))
            .expect("spawn");
        assert!(world.events::<Damage>().is_empty());
        world.send_event(Damage {
            target: bot,
            source: None,
            amount: 3,
        });
        world.send_event(Ping(1));
        world.send_event(Damage {
            target: bot,
            source: None,
            amount: 4,
        });
        let amounts: Vec<i32> = world.events::<Damage>().iter().map(|d| d.amount).collect();
        assert_eq!(amounts, [3, 4]);
        assert_eq!(world.events::<Ping>().len(), 1);
        assert_eq!(world.event_seq(), 3);

        world.clear_events();
        assert!(world.events::<Damage>().is_empty());
        assert!(world.events::<Ping>().is_empty());
        assert_eq!(world.event_seq(), 3, "sequence numbers never restart");
    }

    #[test]
    fn clearing_before_a_sequence_number_keeps_the_later_events() {
        let mut world = world();
        world.send_event(Ping(0));
        world.send_event(Ping(1));
        let end_of_tick = world.event_seq();
        // Sent between two ticks: it belongs to the next one.
        world.send_event(Ping(2));
        world.clear_events_before(end_of_tick);
        let left: Vec<i32> = world.events::<Ping>().iter().map(|p| p.0).collect();
        assert_eq!(left, [2]);
        world.clear_events_before(end_of_tick);
        assert_eq!(world.events::<Ping>().len(), 1, "nothing more to drop");
    }

    #[test]
    fn registered_events_are_logged_with_entities_and_names() {
        let mut world = world();
        let bot = world
            .spawn((Name::new("bot"), Health::new(10)))
            .expect("spawn");
        let shooter = world
            .spawn((Name::new("player"), Health::new(10)))
            .expect("spawn");
        world.send_event(Damage {
            target: bot,
            source: Some(shooter),
            amount: 3,
        });
        world.send_event(Ping(9));
        // The names are the ones at send time, even if the entity is gone afterwards.
        world.despawn(bot);
        let records = world.event_records().expect("records");
        assert_eq!(records.len(), 1, "Ping is not registered, so not logged");
        let record = &records[0];
        assert_eq!(record.seq, 0);
        assert_eq!(record.kind, "Damage");
        assert_eq!(record.entity, Some(bot));
        assert_eq!(record.entity_name.as_deref(), Some("bot"));
        assert_eq!(record.by, Some(shooter));
        assert_eq!(record.by_name.as_deref(), Some("player"));
        assert_eq!(
            record.data,
            json!({"target": "0v0", "source": "1v0", "amount": 3})
        );
    }

    #[test]
    fn a_system_can_read_one_event_type_and_send_another() {
        let world = world();
        world.send_event(Ping(1));
        for ping in world.events::<Ping>().iter() {
            world.send_event(Damage {
                target: crate::entity::Entity::from_raw(0, 0),
                source: None,
                amount: ping.0,
            });
        }
        assert_eq!(world.events::<Damage>().len(), 1);
    }

    #[test]
    #[should_panic(expected = "event `Ping` is not in the world")]
    fn sending_an_unknown_event_panics_with_a_hint() {
        World::new().send_event(Ping(0));
    }

    #[test]
    #[should_panic(expected = "cannot send event `Ping` while its events are being read")]
    fn sending_while_reading_the_same_type_panics() {
        let world = world();
        world.send_event(Ping(0));
        let _reading = world.events::<Ping>();
        world.send_event(Ping(1));
    }
}
