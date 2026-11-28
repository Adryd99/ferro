//! Structural differences between two snapshots (ADR-0092), for `ferro diff` and for
//! explaining where two runs of a determinism test part.

use std::collections::BTreeSet;
use std::fmt;

use ferro_core::field_path;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::component::Component;
use crate::entity::Entity;
use crate::name::Name;
use crate::snapshot::{EntitySnapshot, Snapshot, canonical_json};

/// What a [`Change`] is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum ChangeScope {
    /// The entity allocator (`free` or `slots`).
    Allocator,
    /// One entity, matched by handle.
    Entity {
        /// Its handle.
        entity: Entity,
        /// Its name (on the side that has one; the newer name if it changed).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// The event sequence counter.
    NextEventSeq,
    /// One registered resource.
    Resource,
}

/// One difference: where, and the value on each side (`None`: absent on that side; a JSON
/// `null` is a value). In JSON an absent side has no key, and `"before": null` reads back as
/// `Some(Value::Null)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Change {
    /// What the change is about.
    #[serde(flatten)]
    pub scope: ChangeScope,
    /// Field path inside it (ADR-0093): `Health.current` (component first) or `Name` for an
    /// entity, `WorldRng.streams.ai` for a resource, `free` or `slots` for the allocator,
    /// empty for a whole entity or the event counter.
    pub path: String,
    /// The value in the first snapshot.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub before: Option<Value>,
    /// The value in the second snapshot.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub after: Option<Value>,
}

/// Reads a side of a [`Change`] that is written: any value, `null` included (an absent key is
/// `None` through `#[serde(default)]`).
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

impl Change {
    /// True if the thing exists only in the second snapshot.
    pub fn is_added(&self) -> bool {
        self.before.is_none() && self.after.is_some()
    }

    /// True if the thing exists only in the first snapshot.
    pub fn is_removed(&self) -> bool {
        self.before.is_some() && self.after.is_none()
    }
}

/// The differences between two snapshots, in a fixed order: allocator, entities by handle
/// (`Name` first, then components by name), event counter, resources by name; inside a value,
/// keys in byte order and indices in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotDiff {
    /// Every difference.
    pub changes: Vec<Change>,
}

impl SnapshotDiff {
    /// True when the snapshots are identical.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Number of differences.
    pub fn len(&self) -> usize {
        self.changes.len()
    }
}

impl Snapshot {
    /// What changed from `self` to `other` (ADR-0092).
    pub fn diff(&self, other: &Snapshot) -> SnapshotDiff {
        let mut out = Vec::new();
        let (a, b) = (&self.allocator, &other.allocator);
        if a.free != b.free {
            out.push(Change {
                scope: ChangeScope::Allocator,
                path: "free".to_owned(),
                before: Some(handles(&a.free)),
                after: Some(handles(&b.free)),
            });
        }
        if a.slots != b.slots {
            out.push(Change {
                scope: ChangeScope::Allocator,
                path: "slots".to_owned(),
                before: Some(Value::from(a.slots)),
                after: Some(Value::from(b.slots)),
            });
        }
        diff_entities(&self.entities, &other.entities, &mut out);
        if self.next_event_seq != other.next_event_seq {
            out.push(Change {
                scope: ChangeScope::NextEventSeq,
                path: String::new(),
                before: Some(Value::from(self.next_event_seq)),
                after: Some(Value::from(other.next_event_seq)),
            });
        }
        let names: BTreeSet<&String> = self
            .resources
            .keys()
            .chain(other.resources.keys())
            .collect();
        for name in names {
            diff_value(
                &ChangeScope::Resource,
                field_path::join_key("", name),
                self.resources.get(name),
                other.resources.get(name),
                &mut out,
            );
        }
        SnapshotDiff { changes: out }
    }
}

fn handles(list: &[Entity]) -> Value {
    Value::Array(list.iter().map(|e| Value::String(e.to_string())).collect())
}

/// Entities matched by handle; both lists are in increasing handle order in a snapshot, but
/// any order is accepted.
fn diff_entities(before: &[EntitySnapshot], after: &[EntitySnapshot], out: &mut Vec<Change>) {
    let ids: BTreeSet<Entity> = before.iter().chain(after).map(|e| e.id).collect();
    for id in ids {
        let old = before.iter().find(|e| e.id == id);
        let new = after.iter().find(|e| e.id == id);
        let name = new.or(old).and_then(|e| e.name.clone());
        let scope = ChangeScope::Entity { entity: id, name };
        match (old, new) {
            (Some(old), Some(new)) => {
                if old.name != new.name {
                    out.push(Change {
                        scope: scope.clone(),
                        path: Name::NAME.to_owned(),
                        before: old.name.clone().map(Value::String),
                        after: new.name.clone().map(Value::String),
                    });
                }
                let components: BTreeSet<&String> =
                    old.components.keys().chain(new.components.keys()).collect();
                for component in components {
                    diff_value(
                        &scope,
                        field_path::join_key("", component),
                        old.components.get(component),
                        new.components.get(component),
                        out,
                    );
                }
            }
            (old, new) => out.push(Change {
                scope,
                path: String::new(),
                before: old.map(entity_value),
                after: new.map(entity_value),
            }),
        }
    }
}

/// An entity as a value: its name and components.
fn entity_value(entity: &EntitySnapshot) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(name) = &entity.name {
        map.insert("name".to_owned(), Value::String(name.clone()));
    }
    let components = entity
        .components
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    map.insert("components".to_owned(), Value::Object(components));
    Value::Object(map)
}

/// Pushes the differences between two values at `path`: objects key by key, arrays of the same
/// length element by element, anything else as a whole.
fn diff_value(
    scope: &ChangeScope,
    path: String,
    before: Option<&Value>,
    after: Option<&Value>,
    out: &mut Vec<Change>,
) {
    match (before, after) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys {
                diff_value(
                    scope,
                    field_path::join_key(&path, key),
                    a.get(key),
                    b.get(key),
                    out,
                );
            }
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) if a.len() == b.len() => {
            for (index, (x, y)) in a.iter().zip(b).enumerate() {
                diff_value(
                    scope,
                    field_path::join_index(&path, index),
                    Some(x),
                    Some(y),
                    out,
                );
            }
        }
        (a, b) if a != b => out.push(Change {
            scope: scope.clone(),
            path,
            before: a.cloned(),
            after: b.cloned(),
        }),
        _ => {}
    }
}

impl fmt::Display for Change {
    /// `entity 3v0 (bot_1) Health.current: 150 -> 120`, `resource WorldRng.seed: 1 -> 2`,
    /// `entity 5v0 (bot_2): removed {...}`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let place = match &self.scope {
            ChangeScope::Allocator => format!("allocator.{}", self.path),
            ChangeScope::NextEventSeq => "next_event_seq".to_owned(),
            ChangeScope::Resource => format!("resource {}", self.path),
            ChangeScope::Entity { entity, name } => {
                let mut text = format!("entity {entity}");
                if let Some(name) = name {
                    text.push_str(&format!(" ({name})"));
                }
                if !self.path.is_empty() {
                    text.push(' ');
                    text.push_str(&self.path);
                }
                text
            }
        };
        let show = |value: &Value| canonical_json(value);
        match (&self.before, &self.after) {
            (Some(a), Some(b)) => write!(f, "{place}: {} -> {}", show(a), show(b)),
            (None, Some(b)) => write!(f, "{place}: added {}", show(b)),
            (Some(a), None) => write!(f, "{place}: removed {}", show(a)),
            (None, None) => write!(f, "{place}: unchanged"),
        }
    }
}

impl fmt::Display for SnapshotDiff {
    /// One line per change, or `identical`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.changes.is_empty() {
            return f.write_str("identical");
        }
        for (i, change) in self.changes.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{change}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::SimTime;
    use serde_json::json;

    use super::{Change, ChangeScope, SnapshotDiff};
    use crate::entity::Entity;
    use crate::name::Name;
    use crate::test_util::{Health, Loadout, Position};
    use crate::world::World;

    fn world() -> World {
        let mut world = World::new();
        world.register::<Health>().expect("register");
        world.register::<Position>().expect("register");
        world.register::<Loadout>().expect("register");
        world.register_resource::<SimTime>().expect("register");
        world.insert_resource(SimTime::default());
        world
            .spawn((
                Name::new("bot_1"),
                Health::new(150),
                Position::new(1.0, 2.0),
            ))
            .expect("spawn");
        world
            .spawn((Name::new("bot_2"), Loadout::default()))
            .expect("spawn");
        world.spawn(Position::new(0.0, 0.0)).expect("spawn");
        world
    }

    fn entity(index: u32, name: Option<&str>) -> ChangeScope {
        ChangeScope::Entity {
            entity: Entity::from_raw(index, 0),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn identical_snapshots_have_no_changes() {
        let a = world().snapshot().expect("snapshot");
        let diff = a.diff(&a.clone());
        assert!(diff.is_empty());
        assert_eq!(diff.to_string(), "identical");
    }

    #[test]
    fn changes_are_listed_in_canonical_order_with_paths_and_values() {
        let mut first = world();
        let a = first.snapshot().expect("snapshot");
        let bot_1 = first.find_by_name("bot_1").expect("bot_1");
        let bot_2 = first.find_by_name("bot_2").expect("bot_2");
        first
            .set_field(bot_1, "Health.current", json!(120))
            .expect("set");
        first
            .set_field(bot_1, "Position.y", json!(2.5))
            .expect("set");
        first.remove::<Health>(bot_2);
        first
            .set_field(bot_2, "Loadout.slots[2]", json!(7))
            .expect("set");
        first
            .set_field(bot_2, "Loadout.label", json!("rifle"))
            .expect("set");
        first.insert(bot_2, Health::new(10)).expect("insert");
        first
            .insert(bot_2, Name::new("bot_2/renamed"))
            .expect("rename");
        first.despawn(Entity::from_raw(2, 0));
        first.spawn(Name::new("new")).expect("spawn reuses slot 2");
        let extra = first.spawn_empty();
        first.despawn(extra);
        first.resource_mut::<SimTime>().advance();
        let b = first.snapshot().expect("snapshot");
        let diff = a.diff(&b);
        let lines: Vec<String> = diff.changes.iter().map(ToString::to_string).collect();
        assert_eq!(
            lines,
            [
                "allocator.free: [] -> [\"3v1\"]",
                "allocator.slots: 3 -> 4",
                "entity 0v0 (bot_1) Health.current: 150 -> 120",
                "entity 0v0 (bot_1) Position.y: 2.0 -> 2.5",
                "entity 1v0 (bot_2/renamed) Name: \"bot_2\" -> \"bot_2/renamed\"",
                "entity 1v0 (bot_2/renamed) Health: added {\"current\":10,\"max\":10}",
                "entity 1v0 (bot_2/renamed) Loadout.label: added \"rifle\"",
                "entity 1v0 (bot_2/renamed) Loadout.slots[2]: 0 -> 7",
                "entity 2v0: removed {\"components\":{\"Position\":{\"x\":0.0,\"y\":0.0}}}",
                "entity 2v1 (new): added {\"components\":{},\"name\":\"new\"}",
                "resource SimTime.tick: 0 -> 1",
            ]
        );
        assert_eq!(diff.len(), 11);
        assert!(diff.changes[5].is_added());
        assert!(diff.changes[8].is_removed());
        assert_eq!(diff.changes[2].scope, entity(0, Some("bot_1")));
        // The reverse diff swaps every pair.
        let back = b.diff(&a);
        assert_eq!(back.len(), diff.len());
        assert_eq!(back.changes[2].before, Some(json!(120)));
    }

    #[test]
    fn arrays_that_change_length_are_one_change() {
        let a = world().snapshot().expect("snapshot");
        let mut b = a.clone();
        b.resources
            .insert("Extra".to_owned(), json!({"list": [1, 2, 3], "null": null}));
        let mut c = b.clone();
        c.resources
            .insert("Extra".to_owned(), json!({"list": [1, 2], "null": 0}));
        let diff = b.diff(&c);
        let lines: Vec<String> = diff.changes.iter().map(ToString::to_string).collect();
        assert_eq!(
            lines,
            [
                "resource Extra.list: [1,2,3] -> [1,2]",
                "resource Extra.null: null -> 0"
            ]
        );
        assert_eq!(
            diff.changes[1].before,
            Some(serde_json::Value::Null),
            "null is a value"
        );
        assert_eq!(a.diff(&b).changes.len(), 1, "a resource added whole");
        let mut d = a.clone();
        d.next_event_seq = 9;
        assert_eq!(a.diff(&d).to_string(), "next_event_seq: 0 -> 9");
    }

    #[test]
    fn the_json_form_is_flat_and_reads_back() {
        let a = world().snapshot().expect("snapshot");
        let mut b = a.clone();
        b.entities[0]
            .components
            .insert("Health".to_owned(), json!({"current": 1, "max": 150}));
        b.resources.insert("Odd key".to_owned(), json!({"x y": 1}));
        let diff = a.diff(&b);
        let json = serde_json::to_value(&diff).expect("json");
        assert_eq!(
            json,
            json!({"changes": [
                {"scope": "entity", "entity": "0v0", "name": "bot_1", "path": "Health.current",
                 "before": 150, "after": 1},
                {"scope": "resource", "path": "[\"Odd key\"]", "after": {"x y": 1}},
            ]})
        );
        let back: SnapshotDiff = serde_json::from_value(json).expect("parse back");
        assert_eq!(back, diff);
        // `null` is a value, an absent side has no key: both read back as they were.
        let mut c = a.clone();
        c.resources.insert("Extra".to_owned(), json!({"x": null}));
        let mut d = c.clone();
        d.resources.insert("Extra".to_owned(), json!({"x": 0}));
        let nulls = SnapshotDiff {
            changes: [c.diff(&d).changes, d.diff(&c).changes, a.diff(&c).changes].concat(),
        };
        let json = serde_json::to_value(&nulls).expect("json");
        assert_eq!(
            json["changes"],
            json!([
                {"scope": "resource", "path": "Extra.x", "before": null, "after": 0},
                {"scope": "resource", "path": "Extra.x", "before": 0, "after": null},
                {"scope": "resource", "path": "Extra", "after": {"x": null}},
            ])
        );
        let back: SnapshotDiff = serde_json::from_str(&json.to_string()).expect("parse back");
        assert_eq!(back, nulls);
        assert!(!back.changes[0].is_added(), "a null before is not absent");
        assert!(!back.changes[1].is_removed(), "a null after is not absent");
        assert!(back.changes[2].is_added());
        let allocator = Change {
            scope: ChangeScope::Allocator,
            path: "slots".to_owned(),
            before: Some(json!(1)),
            after: Some(json!(2)),
        };
        assert_eq!(
            serde_json::to_value(&allocator).expect("json"),
            json!({"scope": "allocator", "path": "slots", "before": 1, "after": 2})
        );
    }
}
