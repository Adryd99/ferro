//! Snapshots of the simulated state and the state hash (ADR-0011).
//!
//! A snapshot lists the live entities in `(index, generation)` order with their registered
//! components (by name), plus the registered resources. Its canonical JSON (no spaces, keys
//! sorted at every level) is hashed with XXH3-64: that is the state hash compared tick by
//! tick by the determinism tests.

use std::collections::BTreeMap;

use ferro_core::{Hash64, StableHasher};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::component::Component;
use crate::entity::Entity;
use crate::error::EcsError;
use crate::name::Name;
use crate::world::World;

/// The simulated state of a world: entities with their registered components and the
/// registered resources. Events and the command buffer are transient and not included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    /// Live entities in increasing `(index, generation)` order.
    pub entities: Vec<EntitySnapshot>,
    /// Registered resources present in the world, by name.
    pub resources: BTreeMap<String, Value>,
}

/// One entity of a [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntitySnapshot {
    /// Handle of the entity.
    pub id: Entity,
    /// Its [`Name`], if any (not repeated among the components).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Registered components, by name.
    pub components: BTreeMap<String, Value>,
}

impl Snapshot {
    /// The entity called `name`.
    pub fn entity(&self, name: &str) -> Option<&EntitySnapshot> {
        self.entities
            .iter()
            .find(|entity| entity.name.as_deref() == Some(name))
    }

    /// Canonical JSON text: no spaces, object keys sorted by bytes at every level.
    pub fn canonical_json(&self) -> String {
        let mut text = String::new();
        self.write_canonical(&mut text);
        text
    }

    /// XXH3-64 of [`Snapshot::canonical_json`]: the state hash.
    pub fn hash(&self) -> Hash64 {
        let mut hasher = StableHasher::new();
        self.write_canonical(&mut hasher);
        hasher.finish()
    }

    /// Writes the canonical form; the keys are written in sorted order by construction:
    /// `components` < `id` < `name`, `entities` < `resources`.
    fn write_canonical(&self, out: &mut impl Sink) {
        out.put("{\"entities\":[");
        for (i, entity) in self.entities.iter().enumerate() {
            if i > 0 {
                out.put(",");
            }
            out.put("{\"components\":");
            write_map(&entity.components, out);
            out.put(",\"id\":");
            write_string(&entity.id.to_string(), out);
            if let Some(name) = &entity.name {
                out.put(",\"name\":");
                write_string(name, out);
            }
            out.put("}");
        }
        out.put("],\"resources\":");
        write_map(&self.resources, out);
        out.put("}");
    }
}

/// Canonical JSON of any value: no spaces, object keys sorted by bytes at every level,
/// numbers as `serde_json` writes them, minimal string escapes.
pub fn canonical_json(value: &Value) -> String {
    let mut text = String::new();
    write_value(value, &mut text);
    text
}

/// Destination of canonical JSON: a string or a hasher (no buffer needed for hashing).
trait Sink {
    fn put(&mut self, text: &str);
}

impl Sink for String {
    fn put(&mut self, text: &str) {
        self.push_str(text);
    }
}

impl Sink for StableHasher {
    fn put(&mut self, text: &str) {
        self.write(text.as_bytes());
    }
}

fn write_map(map: &BTreeMap<String, Value>, out: &mut impl Sink) {
    out.put("{");
    for (i, (key, value)) in map.iter().enumerate() {
        if i > 0 {
            out.put(",");
        }
        write_string(key, out);
        out.put(":");
        write_value(value, out);
    }
    out.put("}");
}

fn write_value(value: &Value, out: &mut impl Sink) {
    match value {
        Value::Null => out.put("null"),
        Value::Bool(true) => out.put("true"),
        Value::Bool(false) => out.put("false"),
        Value::Number(number) => out.put(&number.to_string()),
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            out.put("[");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.put(",");
                }
                write_value(item, out);
            }
            out.put("]");
        }
        Value::Object(map) => {
            // Sorted here whatever the map type (`preserve_order` keeps insertion order).
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            out.put("{");
            for (i, (key, value)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.put(",");
                }
                write_string(key, out);
                out.put(":");
                write_value(value, out);
            }
            out.put("}");
        }
    }
}

/// A JSON string with the minimal escapes: `"`, `\`, and control characters.
fn write_string(text: &str, out: &mut impl Sink) {
    out.put("\"");
    let mut start = 0;
    for (i, c) in text.char_indices() {
        let escape = match c {
            '"' => "\\\"".to_owned(),
            '\\' => "\\\\".to_owned(),
            '\n' => "\\n".to_owned(),
            '\r' => "\\r".to_owned(),
            '\t' => "\\t".to_owned(),
            '\u{08}' => "\\b".to_owned(),
            '\u{0c}' => "\\f".to_owned(),
            c if u32::from(c) < 0x20 => format!("\\u{:04x}", u32::from(c)),
            _ => continue,
        };
        out.put(&text[start..i]);
        out.put(&escape);
        start = i + c.len_utf8();
    }
    out.put(&text[start..]);
    out.put("\"");
}

impl World {
    /// The simulated state: live entities in order with their registered components, and the
    /// registered resources (ADR-0011).
    pub fn snapshot(&self) -> Result<Snapshot, EcsError> {
        let mut entities = Vec::with_capacity(self.entity_count());
        for id in self.entities() {
            let mut components = BTreeMap::new();
            for entry in self.registry.components() {
                if entry.name == Name::NAME {
                    continue;
                }
                if let Some(value) = (entry.get_json)(self, id) {
                    components.insert(entry.name.to_owned(), value?);
                }
            }
            entities.push(EntitySnapshot {
                id,
                name: self.name_of(id).map(str::to_owned),
                components,
            });
        }
        let mut resources = BTreeMap::new();
        for entry in self.registry.resources() {
            if let Some(value) = (entry.get_json)(self) {
                resources.insert(entry.name.to_owned(), value?);
            }
        }
        Ok(Snapshot {
            entities,
            resources,
        })
    }

    /// Hash of the simulated state: XXH3-64 of the canonical JSON of [`World::snapshot`].
    pub fn state_hash(&self) -> Result<Hash64, EcsError> {
        Ok(self.snapshot()?.hash())
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Hash64, SimTime, WorldRng};
    use serde_json::json;

    use super::canonical_json;
    use crate::name::Name;
    use crate::test_util::{Health, Position, Tag};
    use crate::world::World;

    fn sample(order: &[usize]) -> World {
        let mut world = World::new();
        world.register::<Health>().expect("register");
        world.register::<Position>().expect("register");
        world.register_resource::<SimTime>().expect("register");
        world.insert_resource(SimTime::default());
        let a = world.spawn(Name::new("a")).expect("spawn");
        let b = world.spawn(()).expect("spawn");
        // Same final state, components inserted in a different order.
        for &step in order {
            match step {
                0 => drop(world.insert(a, Position::new(0.5, 1.0))),
                1 => drop(world.insert(a, Health::new(3))),
                2 => drop(world.insert(b, Position::new(-1.0, 0.1))),
                _ => drop(world.insert(b, Tag)),
            }
        }
        world
    }

    #[test]
    fn canonical_json_is_pinned() {
        let snapshot = sample(&[0, 1, 2, 3]).snapshot().expect("snapshot");
        let expected = concat!(
            r#"{"entities":[{"components":{"Health":{"current":3,"max":3},"#,
            r#""Position":{"x":0.5,"y":1.0}},"id":"0v0","name":"a"},"#,
            r#"{"components":{"Position":{"x":-1.0,"y":0.1}},"id":"1v0"}],"#,
            r#""resources":{"SimTime":{"rate":128,"tick":0}}}"#
        );
        assert_eq!(snapshot.canonical_json(), expected);
        // The hash is XXH3-64 of exactly these bytes, on every platform.
        assert_eq!(snapshot.hash(), Hash64::of(expected.as_bytes()));
        assert_eq!(snapshot.hash().to_string(), "da50d0d9c2a113f8");
    }

    #[test]
    fn snapshots_do_not_depend_on_insertion_order() {
        let first = sample(&[0, 1, 2, 3]);
        let second = sample(&[3, 2, 1, 0]);
        assert_eq!(
            first.snapshot().expect("snapshot"),
            second.snapshot().expect("snapshot")
        );
        assert_eq!(
            first.state_hash().expect("hash"),
            second.state_hash().expect("hash")
        );
    }

    #[test]
    fn any_change_changes_the_hash() {
        let mut world = sample(&[0, 1, 2, 3]);
        let before = world.state_hash().expect("hash");
        let a = world.find_by_name("a").expect("named");
        world.get_mut::<Health>(a).expect("health").current = 2;
        let after_component = world.state_hash().expect("hash");
        assert_ne!(before, after_component);
        world.resource_mut::<SimTime>().advance();
        assert_ne!(after_component, world.state_hash().expect("hash"));
        // Unregistered data is not state.
        let before_tag = world.state_hash().expect("hash");
        world.insert(a, Tag).expect("insert");
        assert_eq!(before_tag, world.state_hash().expect("hash"));
    }

    #[test]
    fn snapshot_lists_names_components_and_resources() {
        let mut world = sample(&[0, 1, 2]);
        world.register_resource::<WorldRng>().expect("register");
        world.insert_resource(WorldRng::new(1));
        world.resource_mut::<WorldRng>().stream("s").next_u64();
        let snapshot = world.snapshot().expect("snapshot");
        let a = snapshot.entity("a").expect("named entity");
        assert_eq!(
            a.components.keys().collect::<Vec<_>>(),
            ["Health", "Position"]
        );
        assert!(
            !a.components.contains_key("Name"),
            "the name is not repeated"
        );
        assert_eq!(snapshot.entities.len(), 2);
        assert_eq!(
            snapshot.resources.keys().collect::<Vec<_>>(),
            ["SimTime", "WorldRng"]
        );
        // The canonical form is the sorted form of the serde JSON.
        let value = serde_json::to_value(&snapshot).expect("json");
        assert_eq!(snapshot.canonical_json(), canonical_json(&value));
        let back: super::Snapshot = serde_json::from_value(value).expect("parse back");
        assert_eq!(back, snapshot);
    }

    #[test]
    fn canonical_strings_and_keys() {
        let value = json!({"b": [1, 2.5, null, true], "a": {"z": "x\"y\\\n\u{1}é", "y": false}});
        assert_eq!(
            canonical_json(&value),
            r#"{"a":{"y":false,"z":"x\"y\\\n\u0001é"},"b":[1,2.5,null,true]}"#
        );
        // Same escapes as serde_json.
        let text = "quote\" back\\ nl\n tab\t bell\u{7} uni ü";
        assert_eq!(
            canonical_json(&json!(text)),
            serde_json::to_string(text).expect("json")
        );
    }
}
