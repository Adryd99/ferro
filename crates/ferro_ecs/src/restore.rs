//! Restoring a world from a [`Snapshot`] (ADR-0092): same entity handles, allocator, names,
//! registered components and resources, and event counter, so that the restored world
//! continues exactly like the one the snapshot was taken from.

use std::cell::RefCell;
use std::path::Path;

use ferro_core::{Diagnostic, field_path};
use thiserror::Error;

use crate::allocator::Entities;
use crate::command::CommandBuffer;
use crate::component::Component;
use crate::entity::Entity;
use crate::error::EcsError;
use crate::event::EventQueues;
use crate::name::{Name, NameIndex};
use crate::resource::Resources;
use crate::snapshot::Snapshot;
use crate::storage::Columns;
use crate::world::World;

/// Why a snapshot cannot be read or restored.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SnapshotError {
    /// The text is not the JSON of a snapshot.
    #[error("invalid snapshot JSON at line {line}, column {column}: {message}")]
    Json {
        /// 1-based line.
        line: usize,
        /// 1-based column.
        column: usize,
        /// What `serde_json` reported.
        message: String,
    },
    /// The snapshot file cannot be read.
    #[error("cannot read snapshot `{path}`: {message}")]
    Io {
        /// The file.
        path: String,
        /// What the system reported.
        message: String,
    },
    /// The allocator section contradicts itself or the entities.
    #[error("invalid snapshot allocator: {reason}")]
    Allocator {
        /// What does not add up.
        reason: String,
    },
    /// An entity cannot be restored.
    #[error("entity {entity}{}: {error}", named(.name))]
    Entity {
        /// Position of the entity in the snapshot's `entities`.
        index: usize,
        /// Its handle.
        entity: Entity,
        /// Its name, if any.
        name: Option<String>,
        /// What went wrong (unknown component, invalid value, invalid or duplicate name).
        error: EcsError,
    },
    /// An entity lists `Name` among its components.
    #[error(
        "entity {entity}: `Name` goes in the `name` field of the entity, not among its \
         components"
    )]
    NameAmongComponents {
        /// Position of the entity in the snapshot's `entities`.
        index: usize,
        /// Its handle.
        entity: Entity,
    },
    /// A resource cannot be restored.
    #[error("resource `{resource}`: {error}")]
    Resource {
        /// Resource name.
        resource: String,
        /// What went wrong (unknown resource, invalid value).
        error: EcsError,
    },
}

fn named(name: &Option<String>) -> String {
    name.as_ref()
        .map(|name| format!(" (`{name}`)"))
        .unwrap_or_default()
}

impl SnapshotError {
    /// The error as a diagnostic for a snapshot file `file`: the JSON position for syntax
    /// errors, otherwise the field path in the snapshot (`entities[3].components.Health.max`).
    pub fn to_diagnostic(&self, file: &str) -> Diagnostic {
        match self {
            Self::Json { line, column, .. } => Diagnostic::error(self.to_string())
                .in_file(file)
                .at(to_u32(*line), to_u32(*column)),
            Self::Io { .. } => Diagnostic::error(self.to_string()).in_file(file),
            Self::Allocator { .. } => Diagnostic::error(self.to_string())
                .in_file(file)
                .field("allocator"),
            Self::NameAmongComponents { index, .. } => Diagnostic::error(self.to_string())
                .in_file(file)
                .field(format!("entities[{index}].components.Name")),
            Self::Entity { index, error, .. } => {
                let entity = format!("entities[{index}]");
                let field = match error {
                    EcsError::InvalidName { .. } | EcsError::DuplicateName { .. } => {
                        field_path::join_key(&entity, "name")
                    }
                    _ => match error.to_diagnostic().field {
                        Some(field) => field_path::join(&format!("{entity}.components"), &field),
                        None => format!("{entity}.components"),
                    },
                };
                diagnostic_from(error, self.to_string(), file, field)
            }
            Self::Resource { error, resource } => {
                let field = error
                    .to_diagnostic()
                    .field
                    .unwrap_or_else(|| resource.clone());
                diagnostic_from(
                    error,
                    self.to_string(),
                    file,
                    field_path::join("resources", &field),
                )
            }
        }
    }
}

/// The diagnostic of `error` with another message, file and field.
fn diagnostic_from(error: &EcsError, message: String, file: &str, field: String) -> Diagnostic {
    let mut diagnostic = error.to_diagnostic();
    diagnostic.message = message;
    diagnostic.in_file(file).field(field)
}

fn to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

impl Snapshot {
    /// Reads a snapshot from its JSON (canonical or indented).
    pub fn from_json(text: &str) -> Result<Self, SnapshotError> {
        serde_json::from_str(text).map_err(|err| SnapshotError::Json {
            line: err.line(),
            column: err.column(),
            message: err.to_string(),
        })
    }

    /// Reads the snapshot file at `path`.
    pub fn load(path: &Path) -> Result<Self, SnapshotError> {
        let text = std::fs::read_to_string(path).map_err(|err| SnapshotError::Io {
            path: path.display().to_string(),
            message: err.to_string(),
        })?;
        Self::from_json(&text)
    }

    /// Indented JSON with sorted keys and a final newline, for files people read; it reads
    /// back identical with [`Snapshot::from_json`].
    pub fn to_pretty_json(&self) -> String {
        // Through a `Value`, whose maps sort their keys, so the struct field order of
        // `EntitySnapshot` does not show.
        let value = serde_json::to_value(self)
            .expect("a snapshot is plain JSON data: string keys, no custom serializers");
        let mut text =
            serde_json::to_string_pretty(&value).expect("a JSON value always serializes");
        text.push('\n');
        text
    }
}

impl World {
    /// Replaces the simulated state with `snapshot` (ADR-0092): the allocator (so the next
    /// spawns get the same handles), the entities with their names and registered components,
    /// the registered resources (those absent from the snapshot are removed) and the event
    /// counter. Event queues and the command buffer are emptied; unregistered resources stay.
    /// No lifecycle events are sent. On error nothing changes.
    ///
    /// For a snapshot taken with the same registrations, `snapshot()` after `restore` gives the
    /// same canonical bytes and hash.
    pub fn restore(&mut self, snapshot: &Snapshot) -> Result<(), SnapshotError> {
        let live: Vec<Entity> = snapshot.entities.iter().map(|entity| entity.id).collect();
        let entities =
            Entities::from_parts(&live, &snapshot.allocator.free, snapshot.allocator.slots)
                .map_err(|reason| SnapshotError::Allocator { reason })?;
        let mut scratch = World {
            entities,
            columns: Columns::default(),
            names: NameIndex::default(),
            resources: Resources::default(),
            events: EventQueues::default(),
            commands: RefCell::new(CommandBuffer::default()),
            registry: self.registry.clone(),
        };
        for (index, entity) in snapshot.entities.iter().enumerate() {
            let fail = |error: EcsError| SnapshotError::Entity {
                index,
                entity: entity.id,
                name: entity.name.clone(),
                error,
            };
            if let Some(name) = &entity.name {
                scratch
                    .insert(entity.id, Name::new(name.as_str()))
                    .map_err(fail)?;
            }
            for (component, value) in &entity.components {
                if component == Name::NAME {
                    return Err(SnapshotError::NameAmongComponents {
                        index,
                        entity: entity.id,
                    });
                }
                scratch
                    .insert_json(entity.id, component, value.clone())
                    .map_err(fail)?;
            }
        }
        for (resource, value) in &snapshot.resources {
            scratch
                .insert_resource_json(resource, value.clone())
                .map_err(|error| SnapshotError::Resource {
                    resource: resource.clone(),
                    error,
                })?;
        }
        // Nothing can fail from here on.
        self.entities = scratch.entities;
        self.columns = scratch.columns;
        self.names = scratch.names;
        let resource_types: Vec<_> = self
            .registry
            .resources()
            .map(|entry| entry.type_id)
            .collect();
        for type_id in resource_types {
            self.resources.take(type_id);
            if let Some(resource) = scratch.resources.take(type_id) {
                self.resources.put(type_id, resource);
            }
        }
        self.clear_events();
        self.events.set_next_seq(snapshot.next_event_seq);
        self.commands.get_mut().clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, WorldRng};
    use serde_json::json;

    use super::SnapshotError;
    use crate::entity::Entity;
    use crate::name::Name;
    use crate::snapshot::Snapshot;
    use crate::test_util::{Health, Ping, Position, Tag};
    use crate::world::World;

    /// Configuration that is not registered, so not state.
    #[derive(crate::Resource, Debug, PartialEq)]
    struct Config(&'static str);

    /// A world with the test types registered, like an app before its scene is loaded.
    fn registered() -> World {
        let mut world = World::new();
        world.register::<Health>().expect("register");
        world.register::<Position>().expect("register");
        world.register_resource::<SimTime>().expect("register");
        world.register_resource::<WorldRng>().expect("register");
        world.add_event::<Ping>();
        world
    }

    /// A world with history: despawns (a free list), a retired slot, events, RNG use.
    fn played() -> World {
        let mut world = registered();
        world.insert_resource(SimTime::default());
        world.insert_resource(WorldRng::new(42));
        let a = world
            .spawn((
                Name::new("bot_1"),
                Health::new(150),
                Position::new(0.1, -2.5),
            ))
            .expect("spawn");
        let b = world.spawn(Position::new(1.0, 2.0)).expect("spawn");
        world.spawn(Name::new("bot_1/weapon")).expect("spawn");
        let d = world.spawn(()).expect("spawn");
        let retired = world.spawn_empty();
        world.despawn(d);
        world.despawn(b);
        world.entities.set_generation(retired.index(), u32::MAX);
        world.despawn(Entity::from_raw(retired.index(), u32::MAX));
        world.spawn_empty();
        world.send_event(Ping(1));
        world.resource_mut::<WorldRng>().stream("ai").next_u64();
        world.resource_mut::<SimTime>().advance();
        world.insert(a, Tag).expect("unregistered component");
        world
    }

    #[test]
    fn restore_then_snapshot_gives_the_same_bytes_and_the_same_future() {
        let mut original = played();
        let snapshot = original.snapshot().expect("snapshot");
        let mut restored = registered();
        restored.spawn(Name::new("stale")).expect("spawn");
        restored.insert_resource(SimTime::default());
        restored.restore(&snapshot).expect("restore");
        let again = restored.snapshot().expect("snapshot");
        assert_eq!(again.canonical_json(), snapshot.canonical_json());
        assert_eq!(again.hash(), snapshot.hash());
        assert_eq!(restored.find_by_name("stale"), None);
        assert_eq!(
            restored.find_by_name("bot_1"),
            original.find_by_name("bot_1")
        );
        // The same future: handles, event numbers and random numbers.
        for _ in 0..3 {
            assert_eq!(restored.spawn_empty(), original.spawn_empty());
        }
        assert_eq!(restored.event_seq(), original.event_seq());
        let next = |world: &World| world.resource_mut::<WorldRng>().stream("ai").next_u64();
        assert_eq!(next(&restored), next(&original));
        assert_eq!(
            restored.state_hash().expect("hash"),
            original.state_hash().expect("hash")
        );
    }

    #[test]
    fn transient_and_unregistered_state() {
        let original = played();
        let snapshot = original.snapshot().expect("snapshot");
        let mut world = registered();
        world.add_event::<Ping>();
        world.send_event(Ping(9));
        world.commands().spawn(Name::new("later"));
        world.insert_resource(SimTime::default());
        world.insert_resource(Config("config"));
        world.restore(&snapshot).expect("restore");
        assert!(world.events::<Ping>().is_empty(), "queues are emptied");
        assert!(world.commands().is_empty(), "the command buffer is emptied");
        assert_eq!(world.event_seq(), snapshot.next_event_seq);
        assert_eq!(
            world.get_resource::<Config>().as_deref(),
            Some(&Config("config")),
            "unregistered resources are not state"
        );
        let bot = world.find_by_name("bot_1").expect("restored");
        assert!(
            !world.contains::<Tag>(bot),
            "unregistered components are not state"
        );
        // A registered resource absent from the snapshot is removed.
        let mut without = snapshot.clone();
        without.resources.remove("WorldRng");
        world.restore(&without).expect("restore");
        assert!(!world.contains_resource::<WorldRng>());
    }

    #[test]
    fn errors_name_the_entity_the_component_and_the_field_and_change_nothing() {
        let snapshot = played().snapshot().expect("snapshot");
        let mut world = registered();
        let before = world.state_hash().expect("hash");
        let mut bad = snapshot.clone();
        bad.entities[0]
            .components
            .insert("Health".to_owned(), json!({"current": "full", "max": 1}));
        let err = world.restore(&bad).expect_err("invalid value");
        assert_eq!(
            err.to_string(),
            "entity 0v0 (`bot_1`): invalid value for `Health.current`: invalid type: string \
             \"full\", expected i32"
        );
        let diagnostic = err.to_diagnostic("out/state.json");
        assert_eq!(
            diagnostic.field.as_deref(),
            Some("entities[0].components.Health.current")
        );
        assert_eq!(diagnostic.expected.as_deref(), Some("i32"));
        assert_eq!(world.state_hash().expect("hash"), before, "nothing changed");

        let mut unknown = snapshot.clone();
        unknown.entities[0]
            .components
            .insert("Helth".to_owned(), json!({}));
        let err = world.restore(&unknown).expect_err("unknown component");
        assert!(
            err.to_string().contains("unknown component `Helth`"),
            "{err}"
        );

        let mut typo = snapshot.clone();
        typo.entities[0].components.insert(
            "Health".to_owned(),
            json!({"current": 1, "max": 1, "regen": 2}),
        );
        let err = world.restore(&typo).expect_err("unknown field");
        assert_eq!(
            err.to_diagnostic("s.json").field.as_deref(),
            Some("entities[0].components.Health.regen")
        );

        let mut named = snapshot.clone();
        named.entities[1].name = Some("bot_1".to_owned());
        let err = world.restore(&named).expect_err("duplicate name");
        assert!(
            matches!(err, SnapshotError::Entity { index: 1, .. }),
            "{err:?}"
        );
        assert_eq!(
            err.to_diagnostic("s.json").field.as_deref(),
            Some("entities[1].name")
        );

        let mut with_name = snapshot.clone();
        with_name.entities[0]
            .components
            .insert("Name".to_owned(), json!("x"));
        assert!(matches!(
            world.restore(&with_name),
            Err(SnapshotError::NameAmongComponents { index: 0, .. })
        ));

        let mut resource = snapshot.clone();
        resource
            .resources
            .insert("SimTime".to_owned(), json!({"tick": -1, "rate": 128}));
        let err = world.restore(&resource).expect_err("invalid resource");
        assert_eq!(
            err.to_diagnostic("s.json").field.as_deref(),
            Some("resources.SimTime.tick")
        );
        assert_eq!(
            world.state_hash().expect("hash"),
            before,
            "still nothing changed"
        );
    }

    #[test]
    fn inconsistent_allocators_are_rejected() {
        let snapshot = played().snapshot().expect("snapshot");
        let mut world = registered();
        let cases = [
            (
                vec![Entity::from_raw(0, 1)],
                5,
                "names the slot of a live entity",
            ),
            (vec![Entity::from_raw(9, 0)], 5, "beyond the 5 slots"),
            (
                vec![Entity::from_raw(1, 1), Entity::from_raw(1, 2)],
                5,
                "listed twice",
            ),
            (vec![], 2, "beyond the 2 slots"),
            (vec![], u64::MAX, "more than the"),
        ];
        for (free, slots, reason) in cases {
            let mut bad = snapshot.clone();
            bad.allocator.free = free;
            bad.allocator.slots = slots;
            let err = world.restore(&bad).expect_err("inconsistent");
            assert!(
                matches!(&err, SnapshotError::Allocator { reason: r } if r.contains(reason)),
                "{err}"
            );
        }
        let mut twice = snapshot.clone();
        let first = twice.entities[0].clone();
        twice.entities.push(first);
        let err = world.restore(&twice).expect_err("two entities in a slot");
        assert!(err.to_string().contains("holds two live entities"), "{err}");
    }

    #[test]
    fn snapshots_read_back_from_canonical_and_pretty_json() {
        let snapshot = played().snapshot().expect("snapshot");
        let canonical = Snapshot::from_json(&snapshot.canonical_json()).expect("canonical");
        assert_eq!(canonical, snapshot);
        let pretty = snapshot.to_pretty_json();
        assert!(pretty.ends_with("}\n"));
        assert!(!pretty.contains('\r'));
        assert_eq!(Snapshot::from_json(&pretty).expect("pretty"), snapshot);
        let err = Snapshot::from_json("{\n  \"allocator\": 3\n}").expect_err("not a snapshot");
        assert!(
            matches!(err, SnapshotError::Json { line: 2, .. }),
            "{err:?}"
        );
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("state.json");
        std::fs::write(&file, &pretty).expect("write");
        assert_eq!(Snapshot::load(&file).expect("load"), snapshot);
        assert!(matches!(
            Snapshot::load(&dir.path().join("missing.json")),
            Err(SnapshotError::Io { .. })
        ));
    }

    /// One tick of a toy simulation: random damage, spawns, despawns, events, time.
    fn step(world: &mut World, tick: u64) {
        let damage: i32 = world
            .resource_mut::<WorldRng>()
            .stream("damage")
            .range(0..10);
        for (_, health) in &mut world.query::<&mut Health>() {
            health.current -= damage;
        }
        if tick.is_multiple_of(3) {
            world
                .spawn((Health::new(10), Position::new(tick as f32 * 0.1, 0.5)))
                .expect("spawn");
        }
        let first = world.entities().next();
        if tick.is_multiple_of(5)
            && let Some(first) = first
        {
            world.despawn(first);
        }
        world.send_event(Ping(i32::try_from(tick).unwrap_or(i32::MAX)));
        world.clear_events();
        world.resource_mut::<SimTime>().advance();
    }

    #[test]
    fn a_restored_world_continues_with_the_same_hashes_at_every_tick() {
        let mut original = played();
        for tick in 0..10 {
            step(&mut original, tick);
        }
        let snapshot = original.snapshot().expect("snapshot");
        let mut restored = registered();
        restored.restore(&snapshot).expect("restore");
        for tick in 10..60 {
            step(&mut original, tick);
            step(&mut restored, tick);
            assert_eq!(
                restored.state_hash().expect("hash"),
                original.state_hash().expect("hash"),
                "tick {tick}"
            );
        }
        assert!(original.entity_count() > 3, "the run spawns and despawns");
    }

    #[test]
    fn floats_survive_the_round_trip() {
        let mut world = registered();
        let values = [
            0.1_f32,
            -2.5,
            f32::MAX,
            f32::MIN_POSITIVE,
            1e-45,
            16_777_217.0,
            0.3,
            1.0 / 3.0,
            -0.0,
            123_456.79,
        ];
        for pair in values.chunks(2) {
            world.spawn(Position::new(pair[0], pair[1])).expect("spawn");
            world.spawn(Position::new(pair[1], pair[0])).expect("spawn");
        }
        let snapshot = world.snapshot().expect("snapshot");
        let text = snapshot.to_pretty_json();
        let mut restored = registered();
        restored
            .restore(&Snapshot::from_json(&text).expect("parse"))
            .expect("restore");
        assert_eq!(
            restored.snapshot().expect("snapshot").canonical_json(),
            snapshot.canonical_json()
        );
        let positions: Vec<(u32, u32)> = restored
            .query::<&Position>()
            .into_iter()
            .map(|(_, p)| (p.x.to_bits(), p.y.to_bits()))
            .collect();
        let expected: Vec<(u32, u32)> = world
            .query::<&Position>()
            .into_iter()
            .map(|(_, p)| (p.x.to_bits(), p.y.to_bits()))
            .collect();
        assert_eq!(positions, expected, "bit for bit");
    }
}
