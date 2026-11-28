//! The reflection registry: name, JSON conversion and JSON Schema of every registered
//! component, resource and event type (design §4, ADR-0011). What is registered is the
//! simulated state: it is what snapshots and state hashes contain.

use std::any::{TypeId, type_name};
use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::component::{Component, Event, Resource};
use crate::entity::Entity;
use crate::error::EcsError;
use crate::event::{EventRecord, collect_records};
use crate::fields;
use crate::reflect;
use crate::world::World;

/// Type-erased operations on one registered component type.
#[derive(Clone, Copy)]
pub(crate) struct ComponentEntry {
    pub(crate) name: &'static str,
    pub(crate) type_name: &'static str,
    pub(crate) has: fn(&World, Entity) -> bool,
    pub(crate) get_json: fn(&World, Entity) -> Option<Result<Value, EcsError>>,
    pub(crate) insert_json: fn(&mut World, Entity, Value) -> Result<(), EcsError>,
    pub(crate) remove: fn(&mut World, Entity) -> bool,
}

/// Type-erased operations on one registered resource type.
#[derive(Clone, Copy)]
pub(crate) struct ResourceEntry {
    pub(crate) name: &'static str,
    pub(crate) type_name: &'static str,
    pub(crate) type_id: TypeId,
    pub(crate) get_json: fn(&World) -> Option<Result<Value, EcsError>>,
    pub(crate) insert_json: fn(&mut World, Value) -> Result<(), EcsError>,
}

/// Type-erased operations on one registered event type.
#[derive(Clone, Copy)]
pub(crate) struct EventEntry {
    pub(crate) type_name: &'static str,
    pub(crate) collect: fn(&World, &mut Vec<EventRecord>) -> Result<(), EcsError>,
}

/// What every registry entry knows: the Rust type behind it.
trait Entry: Copy {
    fn type_name(&self) -> &'static str;
}

impl Entry for ComponentEntry {
    fn type_name(&self) -> &'static str {
        self.type_name
    }
}

impl Entry for ResourceEntry {
    fn type_name(&self) -> &'static str {
        self.type_name
    }
}

impl Entry for EventEntry {
    fn type_name(&self) -> &'static str {
        self.type_name
    }
}

/// Entries of one kind, by name and by type, with the JSON Schema of each (generated once).
#[derive(Clone)]
struct Table<E> {
    kind: &'static str,
    by_name: BTreeMap<&'static str, E>,
    by_type: BTreeMap<TypeId, &'static str>,
    schemas: BTreeMap<&'static str, Schema>,
}

impl<E: Entry> Table<E> {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            by_name: BTreeMap::new(),
            by_type: BTreeMap::new(),
            schemas: BTreeMap::new(),
        }
    }

    /// Adds `entry` named `name` for type `type_id`; registering a type twice does nothing.
    fn add(
        &mut self,
        type_id: TypeId,
        name: &'static str,
        entry: E,
        schema: fn() -> Schema,
    ) -> Result<(), EcsError> {
        if self.by_type.contains_key(&type_id) {
            return Ok(());
        }
        if !is_valid_name(name) {
            return Err(EcsError::InvalidTypeName {
                kind: self.kind,
                name: name.to_owned(),
            });
        }
        if let Some(existing) = self.by_name.get(name) {
            return Err(EcsError::DuplicateTypeName {
                kind: self.kind,
                name: name.to_owned(),
                first: existing.type_name(),
                second: entry.type_name(),
            });
        }
        self.by_name.insert(name, entry);
        self.by_type.insert(type_id, name);
        self.schemas.insert(name, schema());
        Ok(())
    }

    fn get(&self, name: &str) -> Result<E, EcsError> {
        self.by_name
            .get(name)
            .copied()
            .ok_or_else(|| self.unknown(name))
    }

    fn schema(&self, name: &str) -> Result<&Schema, EcsError> {
        self.schemas.get(name).ok_or_else(|| self.unknown(name))
    }

    fn unknown(&self, name: &str) -> EcsError {
        EcsError::Unknown {
            kind: self.kind,
            name: name.to_owned(),
            known: self.names().iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    fn names(&self) -> Vec<&'static str> {
        self.by_name.keys().copied().collect()
    }
}

/// Names must be usable in paths like `Health.current`: `[A-Za-z_][A-Za-z0-9_]*`.
fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Registered component, resource and event types, by name (sorted).
#[derive(Clone)]
pub struct Registry {
    components: Table<ComponentEntry>,
    resources: Table<ResourceEntry>,
    events: Table<EventEntry>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            components: Table::new("component"),
            resources: Table::new("resource"),
            events: Table::new("event"),
        }
    }
}

impl Registry {
    /// Names of the registered components, sorted.
    pub fn names(&self) -> Vec<&'static str> {
        self.components.names()
    }

    /// Whether a component called `name` is registered.
    pub fn contains(&self, name: &str) -> bool {
        self.components.by_name.contains_key(name)
    }

    /// JSON Schema of the component called `name`.
    pub fn schema(&self, name: &str) -> Result<Schema, EcsError> {
        self.components.schema(name).cloned()
    }

    /// Rust type behind the component called `name` (for tools and messages).
    pub fn type_name(&self, name: &str) -> Result<&'static str, EcsError> {
        Ok(self.components.get(name)?.type_name)
    }

    /// Names of the registered resources, sorted.
    pub fn resource_names(&self) -> Vec<&'static str> {
        self.resources.names()
    }

    /// JSON Schema of the resource called `name`.
    pub fn resource_schema(&self, name: &str) -> Result<Schema, EcsError> {
        self.resources.schema(name).cloned()
    }

    /// Names of the registered events, sorted.
    pub fn event_names(&self) -> Vec<&'static str> {
        self.events.names()
    }

    /// JSON Schema of the event called `name`.
    pub fn event_schema(&self, name: &str) -> Result<Schema, EcsError> {
        self.events.schema(name).cloned()
    }

    pub(crate) fn component(&self, name: &str) -> Result<ComponentEntry, EcsError> {
        self.components.get(name)
    }

    pub(crate) fn components(&self) -> impl Iterator<Item = &ComponentEntry> {
        self.components.by_name.values()
    }

    pub(crate) fn resource(&self, name: &str) -> Result<ResourceEntry, EcsError> {
        self.resources.get(name)
    }

    pub(crate) fn resources(&self) -> impl Iterator<Item = &ResourceEntry> {
        self.resources.by_name.values()
    }

    pub(crate) fn events(&self) -> impl Iterator<Item = &EventEntry> {
        self.events.by_name.values()
    }

    /// Rejects fields of `value` that the component `name` does not declare (at any depth).
    pub(crate) fn check_component_fields(&self, name: &str, value: &Value) -> Result<(), EcsError> {
        fields::check(name, self.components.schema(name)?.as_value(), value)
    }

    /// Rejects fields of `value` that the resource `name` does not declare (at any depth).
    pub(crate) fn check_resource_fields(&self, name: &str, value: &Value) -> Result<(), EcsError> {
        fields::check(name, self.resources.schema(name)?.as_value(), value)
    }
}

impl World {
    /// Registers the component `C` for reflection: by-name access, snapshots, state hash and
    /// schema. Registering a type twice does nothing; two types with one name is an error.
    pub fn register<C>(&mut self) -> Result<(), EcsError>
    where
        C: Component + Serialize + DeserializeOwned + JsonSchema,
    {
        let entry = ComponentEntry {
            name: C::NAME,
            type_name: type_name::<C>(),
            has: |world, entity| world.contains::<C>(entity),
            get_json: |world, entity| {
                world
                    .get::<C>(entity)
                    .map(|component| reflect::to_json(&*component, C::NAME))
            },
            insert_json: |world, entity, value| {
                let component: C = reflect::from_json(value, C::NAME)?;
                world.insert(entity, component).map(|_| ())
            },
            remove: |world, entity| world.remove::<C>(entity).is_some(),
        };
        self.registry
            .components
            .add(TypeId::of::<C>(), C::NAME, entry, || {
                schemars::schema_for!(C)
            })
    }

    /// Registers the resource `R` for reflection; registered resources are part of the
    /// snapshot and of the state hash.
    pub fn register_resource<R>(&mut self) -> Result<(), EcsError>
    where
        R: Resource + Serialize + DeserializeOwned + JsonSchema,
    {
        let entry = ResourceEntry {
            name: R::NAME,
            type_name: type_name::<R>(),
            type_id: TypeId::of::<R>(),
            get_json: |world| {
                world
                    .get_resource::<R>()
                    .map(|resource| reflect::to_json(&*resource, R::NAME))
            },
            insert_json: |world, value| {
                let resource: R = reflect::from_json(value, R::NAME)?;
                world.insert_resource(resource);
                Ok(())
            },
        };
        self.registry
            .resources
            .add(TypeId::of::<R>(), R::NAME, entry, || {
                schemars::schema_for!(R)
            })
    }

    /// Adds the event `E` (as [`World::add_event`]) and registers it for the event log.
    pub fn register_event<E>(&mut self) -> Result<(), EcsError>
    where
        E: Event + Serialize + JsonSchema,
    {
        let entry = EventEntry {
            type_name: type_name::<E>(),
            collect: collect_records::<E>,
        };
        self.registry
            .events
            .add(TypeId::of::<E>(), E::NAME, entry, || {
                schemars::schema_for!(E)
            })?;
        self.add_event::<E>();
        Ok(())
    }

    /// The reflection registry (names and schemas of the registered types).
    pub fn registry(&self) -> &Registry {
        &self.registry
    }
}

#[cfg(test)]
mod tests {
    use crate::error::EcsError;
    use crate::test_util::{Health, OtherHealth, Position};
    use crate::world::World;

    #[test]
    fn names_are_sorted_and_registration_is_idempotent() {
        let mut world = World::new();
        world.register::<Position>().expect("register");
        world.register::<Health>().expect("register");
        world.register::<Health>().expect("twice is fine");
        assert_eq!(world.registry().names(), ["Health", "Name", "Position"]);
        assert!(world.registry().contains("Health"));
        assert!(!world.registry().contains("Helth"));
        assert!(
            world
                .registry()
                .type_name("Health")
                .expect("registered")
                .ends_with("test_util::Health")
        );
    }

    #[test]
    fn two_types_with_one_name_are_rejected() {
        let mut world = World::new();
        world.register::<Health>().expect("register");
        match world.register::<OtherHealth>() {
            Err(EcsError::DuplicateTypeName {
                kind,
                name,
                first,
                second,
            }) => {
                assert_eq!((kind, name.as_str()), ("component", "Health"));
                assert!(first.ends_with("::Health"), "{first}");
                assert!(second.ends_with("::OtherHealth"), "{second}");
            }
            other => panic!("expected a duplicate name error, got {other:?}"),
        }
    }

    #[test]
    fn schemas_come_from_schemars() {
        let mut world = World::new();
        world.register::<Health>().expect("register");
        let schema = world.registry().schema("Health").expect("schema");
        let value = schema.as_value();
        assert_eq!(value["title"], "Health");
        assert_eq!(value["properties"]["current"]["type"], "integer");
        let err = world.registry().schema("Helth").expect_err("unknown");
        assert_eq!(
            err.to_string(),
            "unknown component `Helth`; registered: `Health`, `Name`"
        );
        assert!(world.registry().resource_schema("Nope").is_err());
    }
}
