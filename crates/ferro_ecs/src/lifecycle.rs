//! Lifecycle events: [`Spawned`] and [`Despawned`], sent by the world for every spawn and
//! despawn (direct or through the command buffer) when their event types are in the world
//! (ADR-0013). The app registers them, so the event log lists every spawn and despawn with
//! the entity's name.

use schemars::JsonSchema;
use serde::Serialize;

use crate::Event;
use crate::entity::Entity;
use crate::world::World;

/// An entity was spawned; sent once it has all the components of its bundle.
#[derive(Event, Serialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spawned {
    /// The new entity.
    #[event(entity)]
    pub entity: Entity,
}

/// An entity is being despawned; sent just before its components are removed, so the event
/// log still knows its name. The handle is stale once the despawn completes.
#[derive(Event, Serialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Despawned {
    /// The entity being removed.
    #[event(entity)]
    pub entity: Entity,
}

impl World {
    /// Sends [`Spawned`] for `entity` if the event type is in the world.
    pub(crate) fn notify_spawned(&self, entity: Entity) {
        if self.contains_event::<Spawned>() {
            self.send_event(Spawned { entity });
        }
    }

    /// Sends [`Despawned`] for `entity` (still alive) if the event type is in the world.
    pub(crate) fn notify_despawned(&self, entity: Entity) {
        if self.contains_event::<Despawned>() {
            self.send_event(Despawned { entity });
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Despawned, Spawned};
    use crate::entity::Entity;
    use crate::name::Name;
    use crate::test_util::Health;
    use crate::world::World;

    fn world() -> World {
        let mut world = World::new();
        world.register_event::<Spawned>().expect("register");
        world.register_event::<Despawned>().expect("register");
        world
    }

    #[test]
    fn direct_spawns_and_despawns_send_events_with_names() {
        let mut world = world();
        let bot = world
            .spawn((Name::new("bot"), Health::new(5)))
            .expect("spawn");
        let empty = world.spawn_empty();
        assert!(world.despawn(bot));
        assert!(!world.despawn(bot), "a dead entity sends nothing");
        let spawned: Vec<Entity> = world.events::<Spawned>().iter().map(|e| e.entity).collect();
        assert_eq!(spawned, [bot, empty]);
        assert_eq!(world.events::<Despawned>().len(), 1);

        let records = world.event_records().expect("records");
        let summary: Vec<(&str, Option<&str>)> = records
            .iter()
            .map(|r| (r.kind, r.entity_name.as_deref()))
            .collect();
        // The despawn record still has the name: it is sent before the removal.
        assert_eq!(
            summary,
            [
                ("Spawned", Some("bot")),
                ("Spawned", None),
                ("Despawned", Some("bot"))
            ]
        );
        assert_eq!(records[2].data, json!({"entity": "0v0"}));
    }

    #[test]
    fn commands_send_events_in_submission_order() {
        let mut world = world();
        let old = world.spawn(Name::new("old")).expect("spawn");
        world.clear_events();
        {
            let mut commands = world.commands();
            commands.despawn(old);
            commands.spawn((Name::new("new"), Health::new(1)));
        }
        let report = world.apply_commands();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let records = world.event_records().expect("records");
        let summary: Vec<(&str, Option<&str>)> = records
            .iter()
            .map(|r| (r.kind, r.entity_name.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [("Despawned", Some("old")), ("Spawned", Some("new"))],
            "the spawned entity already has its name when the event is sent"
        );
    }

    #[test]
    fn nothing_is_sent_unless_the_event_types_are_in_the_world() {
        let mut world = World::new();
        let entity = world.spawn(Health::new(1)).expect("spawn");
        world.despawn(entity);
        assert!(!world.contains_event::<Spawned>());
        assert!(world.event_records().expect("records").is_empty());
    }
}
