//! The reflection registry: name, JSON conversion and JSON Schema of every registered
//! component, resource and event type (design §4, ADR-0011). What is registered is the
//! simulated state: it is what snapshots and state hashes contain.

use std::any::{TypeId, type_name};
use std::collections::BTreeMap;

use std::collections::BTreeSet;

use ferro_core::{AssetPath, Diagnostic, RonShape, RonSlice, SourceMap, field_path, suggest};
use schemars::{JsonSchema, Schema};
use serde::Serialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::{Map, Value};

use crate::component::{Component, Event, Resource};
use crate::entity::Entity;
use crate::error::EcsError;
use crate::event::{EventRecord, collect_records};
use crate::fields;
use crate::merge::{self, Listed};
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
    /// Reads a whole value written in RON into its JSON form (ADR-0091).
    pub(crate) from_ron: fn(&RonSlice<'_>) -> Result<Value, Diagnostic>,
    /// Rebuilds the component from its JSON form with some fields read from RON (ADR-0091).
    pub(crate) merge: MergeFn,
}

/// [`merge::merge`] for one component type: name, current JSON fields, listed RON fields and
/// the whole override.
type MergeFn =
    fn(&str, &Map<String, Value>, &[Listed<'_>], &RonSlice<'_>) -> Result<Value, Diagnostic>;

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

/// The asset paths of `value` under `schema`, parsed (strings that do not parse are left out:
/// deserialization rejects them anyway).
fn parsed_asset_paths(schema: &Value, value: &Value) -> Vec<(String, AssetPath)> {
    fields::asset_paths(schema, value)
        .into_iter()
        .filter_map(|(path, text)| Some((path, AssetPath::parse(&text).ok()?)))
        .collect()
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

    /// Reads the component `name` from its RON value in a content file into its JSON form (the
    /// form of [`World::insert_json`], [`World::get_json`] and snapshots). Errors point into the
    /// file (ADR-0091, ADR-0093); an unknown name lists the registered ones.
    pub fn component_from_ron(
        &self,
        name: &str,
        source: &RonSlice<'_>,
    ) -> Result<Value, Diagnostic> {
        let entry = self.content_component(name, source)?;
        let value = (entry.from_ron)(source)?;
        self.check_ron_fields(entry.name, source)?;
        Ok(value)
    }

    /// Applies an override of the component `name`, written in RON in a content file, to
    /// `current` (its JSON form) and returns the new JSON form (ADR-0091). For a struct with
    /// named fields, an override written as a struct (`(reaction_ms: 220)`) changes only the
    /// listed fields, each replaced whole and read with the field's own type; `()` changes
    /// nothing. Any other override is a whole value. The result is checked by rebuilding the
    /// component with its own deserializer.
    pub fn override_from_ron(
        &self,
        name: &str,
        current: &Value,
        source: &RonSlice<'_>,
    ) -> Result<Value, Diagnostic> {
        let entry = self.content_component(name, source)?;
        // Syntax first: the scanner that finds the fields below is tolerant.
        source.parse::<IgnoredAny>()?;
        let schema = self
            .components
            .schema(entry.name)
            .map_err(|err| err.to_diagnostic())?;
        let map = SourceMap::new(source.source());
        let fields = match (map.root(), current) {
            (Some(node), Value::Object(current)) if fields::is_struct(schema.as_value()) => {
                match &node.shape {
                    RonShape::Struct(fields) => Some((node, current, fields.as_slice())),
                    RonShape::Tuple(items) if items.is_empty() => Some((node, current, &[][..])),
                    _ => None,
                }
            }
            _ => None,
        };
        let Some((node, current, fields)) = fields else {
            return self.component_from_ron(name, source);
        };
        if let Some(written) = node.name.as_deref() {
            let title = schema.as_value().get("title").and_then(Value::as_str);
            if written != entry.name && Some(written) != title {
                let diagnostic = Diagnostic::error(format!(
                    "an override of `{name}` is written `(...)` or `{name}(...)`, not \
                     `{written}(...)`",
                    name = entry.name
                ))
                .expected(format!("`{}`", entry.name))
                .found(format!("`{written}`"));
                return Err(source.place(diagnostic, ""));
            }
        }
        let mut seen = BTreeSet::new();
        for field in fields {
            if !seen.insert(field.name.as_str()) {
                let pos = source.position_of(field.key_start);
                let diagnostic = Diagnostic::error(format!(
                    "field `{}` is written twice in the override of `{}`",
                    field.name, entry.name
                ))
                .in_file(source.file())
                .at(pos.line, pos.column)
                .field(field_path::join_key(source.path(), &field.name))
                .expected("each field at most once".to_owned())
                .found(format!("`{}` twice", field.name));
                return Err(diagnostic);
            }
        }
        self.check_ron_fields(entry.name, source)?;
        let start = source.range().start;
        let listed: Vec<Listed<'_>> = fields
            .iter()
            .filter_map(|field| {
                let value = field.value.as_ref()?;
                let value = RonSlice::new(
                    source.file(),
                    source.document_text(),
                    start + value.start..start + value.end,
                    field_path::join_key(source.path(), &field.name),
                )?;
                Some(Listed {
                    name: field.name.clone(),
                    value,
                })
            })
            .collect();
        (entry.merge)(entry.name, current, &listed, source)
    }

    /// The asset paths in `value`, the JSON form of the component `name`: every string whose
    /// schema is an [`AssetPath`] (ADR-0093), with its field path inside the value
    /// (`material`, `layers[1].texture`), in order. Loaders check that each one exists.
    pub fn asset_paths(
        &self,
        name: &str,
        value: &Value,
    ) -> Result<Vec<(String, AssetPath)>, EcsError> {
        let schema = self.components.schema(name)?;
        Ok(parsed_asset_paths(schema.as_value(), value))
    }

    /// The asset paths in `value`, the JSON form of the resource `name` (as
    /// [`Registry::asset_paths`]).
    pub fn resource_asset_paths(
        &self,
        name: &str,
        value: &Value,
    ) -> Result<Vec<(String, AssetPath)>, EcsError> {
        let schema = self.resources.schema(name)?;
        Ok(parsed_asset_paths(schema.as_value(), value))
    }

    /// Whether an override of the component `name` may list fields (`true`: a struct with
    /// named fields) or is always a whole value (`false`), see ADR-0091.
    pub fn overrides_fields(&self, name: &str) -> Result<bool, EcsError> {
        Ok(fields::is_struct(self.components.schema(name)?.as_value()))
    }

    /// Rejects a struct field written in `source` that the schema of the component `name` does
    /// not declare (serde drops unknown fields of types without `deny_unknown_fields`).
    fn check_ron_fields(&self, name: &str, source: &RonSlice<'_>) -> Result<(), Diagnostic> {
        let map = SourceMap::new(source.source());
        let (Some(node), Ok(schema)) = (map.root(), self.components.schema(name)) else {
            return Ok(());
        };
        fields::check_ron(schema.as_value(), node).map_err(|unknown| {
            let mut diagnostic = EcsError::NoSuchField {
                component: name.to_owned(),
                field: unknown.path.clone(),
                available: unknown.available.clone(),
            }
            .to_diagnostic();
            let candidates = unknown.available.iter().map(String::as_str);
            if let Some(close) = suggest(&unknown.name, candidates) {
                diagnostic.message = format!("{}; did you mean `{close}`?", diagnostic.message);
            }
            source.place(diagnostic, &unknown.path)
        })
    }

    /// The entry of `name`, or a diagnostic at `source` that lists the registered names.
    fn content_component(
        &self,
        name: &str,
        source: &RonSlice<'_>,
    ) -> Result<ComponentEntry, Diagnostic> {
        self.components.get(name).map_err(|err| {
            let mut diagnostic = err.to_diagnostic();
            let names = self.components.names();
            if let Some(close) = suggest(name, names.iter().copied()) {
                diagnostic.message = format!("{}; did you mean `{close}`?", diagnostic.message);
            }
            source.place(diagnostic, "")
        })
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
            from_ron: |source| {
                let component: C = source.parse()?;
                reflect::to_json(&component, C::NAME)
                    .map_err(|err| source.place(err.to_diagnostic(), ""))
            },
            merge: merge::merge::<C>,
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
