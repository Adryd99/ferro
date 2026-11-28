//! Access to components and resources by name, as JSON (ADR-0011): what scene files, the CLI
//! (`inspect`, `--set Health.current=50`) and snapshots use.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::entity::Entity;
use crate::error::EcsError;
use crate::world::World;

/// `value` as JSON. It goes through text so that an `f32` keeps its shortest form (`0.1`, not
/// `0.10000000149011612`) and parses back to the same value.
pub(crate) fn to_json<T: Serialize + ?Sized>(value: &T, name: &str) -> Result<Value, EcsError> {
    let serialize_error = |err: serde_json::Error| EcsError::Serialize {
        name: name.to_owned(),
        message: err.to_string(),
    };
    let text = serde_json::to_vec(value).map_err(serialize_error)?;
    serde_json::from_slice(&text).map_err(serialize_error)
}

/// Deserializes `value`, reporting the path of the offending field.
pub(crate) fn from_json<T: DeserializeOwned>(value: Value, name: &str) -> Result<T, EcsError> {
    serde_path_to_error::deserialize(value).map_err(|err| {
        let path = err.path().to_string();
        EcsError::InvalidValue {
            component: name.to_owned(),
            field: (path != ".").then_some(path),
            message: err.into_inner().to_string(),
        }
    })
}

/// One step of a field path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Segment {
    /// An object key.
    Key(String),
    /// An array index (or a numeric object key).
    Index(usize),
}

/// Splits `Health.current` / `Transform.translation[1]` / `Transform.translation.1` into the
/// type name and the field segments.
fn parse_path(path: &str) -> Result<(&str, Vec<Segment>), EcsError> {
    let invalid = |reason: &str| EcsError::InvalidPath {
        path: path.to_owned(),
        reason: reason.to_owned(),
    };
    let mut parts = path.split('.');
    let name = parts.next().unwrap_or_default();
    if name.is_empty() || name.contains('[') {
        return Err(invalid(
            "it must start with a component name, e.g. `Health.current`",
        ));
    }
    let mut segments = Vec::new();
    for part in parts {
        let (key, mut rest) = match part.find('[') {
            Some(open) => part.split_at(open),
            None => (part, ""),
        };
        if key.is_empty() && rest.is_empty() {
            return Err(invalid("empty field name between dots"));
        }
        if !key.is_empty() {
            segments.push(match key.parse::<usize>() {
                Ok(index) if key.bytes().all(|b| b.is_ascii_digit()) => Segment::Index(index),
                _ => Segment::Key(key.to_owned()),
            });
        }
        while let Some(inner) = rest.strip_prefix('[') {
            let close = inner.find(']').ok_or_else(|| invalid("unclosed `[`"))?;
            let index = inner[..close]
                .parse::<usize>()
                .map_err(|_| invalid("an index in `[...]` must be a non-negative integer"))?;
            segments.push(Segment::Index(index));
            rest = &inner[close + 1..];
        }
        if !rest.is_empty() {
            return Err(invalid("unexpected text after `]`"));
        }
    }
    Ok((name, segments))
}

/// `translation[1].x`: segments as text.
pub(crate) fn display(segments: &[Segment]) -> String {
    let mut text = String::new();
    for segment in segments {
        match segment {
            Segment::Key(key) => {
                if !text.is_empty() {
                    text.push('.');
                }
                text.push_str(key);
            }
            Segment::Index(index) => text.push_str(&format!("[{index}]")),
        }
    }
    text
}

/// What exists at one level of a value, for "no such field" messages.
fn available(value: &Value) -> Vec<String> {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort();
            keys
        }
        Value::Array(items) if items.is_empty() => Vec::new(),
        Value::Array(items) => vec![format!("[0]..[{}]", items.len() - 1)],
        _ => Vec::new(),
    }
}

fn child_mut<'v>(node: &'v mut Value, segment: &Segment) -> Option<&'v mut Value> {
    match (node, segment) {
        (Value::Object(map), Segment::Key(key)) => map.get_mut(key),
        (Value::Object(map), Segment::Index(index)) => map.get_mut(&index.to_string()),
        (Value::Array(items), Segment::Index(index)) => items.get_mut(*index),
        _ => None,
    }
}

fn child<'v>(node: &'v Value, segment: &Segment) -> Option<&'v Value> {
    match (node, segment) {
        (Value::Object(map), Segment::Key(key)) => map.get(key),
        (Value::Object(map), Segment::Index(index)) => map.get(&index.to_string()),
        (Value::Array(items), Segment::Index(index)) => items.get(*index),
        _ => None,
    }
}

fn lookup_mut<'v>(root: &'v mut Value, segments: &[Segment]) -> Option<&'v mut Value> {
    segments
        .iter()
        .try_fold(root, |node, segment| child_mut(node, segment))
}

fn no_such_field_in(owner: &str, segments: &[Segment], available: Vec<String>) -> EcsError {
    EcsError::NoSuchField {
        component: owner.to_owned(),
        field: display(segments),
        available,
    }
}

/// Sets the field at `segments` of `current` to `value` (no segment: the whole value).
///
/// Every intermediate field must exist in the JSON, and an array index must be in range. The
/// last object key may be absent (an optional field skipped when serialized, or a new map
/// key): the schema check that follows rejects names the type does not declare.
fn edit(
    mut current: Value,
    segments: &[Segment],
    value: Value,
    owner: &str,
) -> Result<Value, EcsError> {
    let Some((last, parents)) = segments.split_last() else {
        return Ok(value);
    };
    let mut parent = &current;
    for (depth, segment) in parents.iter().enumerate() {
        parent = child(parent, segment)
            .ok_or_else(|| no_such_field_in(owner, &segments[..=depth], available(parent)))?;
    }
    match (parent, last) {
        (Value::Object(_), _) => {}
        (Value::Array(items), Segment::Index(index)) if *index < items.len() => {}
        _ => return Err(no_such_field_in(owner, segments, available(parent))),
    }
    match (lookup_mut(&mut current, parents), last) {
        (Some(Value::Object(map)), Segment::Key(key)) => {
            map.insert(key.clone(), value);
        }
        (Some(Value::Object(map)), Segment::Index(index)) => {
            map.insert(index.to_string(), value);
        }
        (Some(Value::Array(items)), Segment::Index(index)) => {
            if let Some(slot) = items.get_mut(*index) {
                *slot = value;
            }
        }
        // Unreachable: the parent was checked above.
        _ => return Err(no_such_field_in(owner, segments, Vec::new())),
    }
    Ok(current)
}

impl World {
    /// Inserts (or replaces) the component called `component` from its JSON value. A field
    /// the component does not declare is an error (`NoSuchField`), even for a type without
    /// `#[serde(deny_unknown_fields)]`.
    pub fn insert_json(
        &mut self,
        entity: Entity,
        component: &str,
        value: Value,
    ) -> Result<(), EcsError> {
        let entry = self.registry.component(component)?;
        self.ensure_alive(entity)?;
        self.registry.check_component_fields(entry.name, &value)?;
        (entry.insert_json)(self, entity, value)
    }

    /// The component called `component` of `entity`, as JSON.
    pub fn get_json(&self, entity: Entity, component: &str) -> Result<Value, EcsError> {
        let entry = self.registry.component(component)?;
        self.ensure_alive(entity)?;
        (entry.get_json)(self, entity).unwrap_or_else(|| {
            Err(EcsError::MissingComponent {
                entity,
                component: entry.name.to_owned(),
            })
        })
    }

    /// Removes the component called `component`; false if the entity did not have it.
    pub fn remove_by_name(&mut self, entity: Entity, component: &str) -> Result<bool, EcsError> {
        let entry = self.registry.component(component)?;
        self.ensure_alive(entity)?;
        Ok((entry.remove)(self, entity))
    }

    /// Whether `entity` has the component called `component`.
    pub fn has_component(&self, entity: Entity, component: &str) -> Result<bool, EcsError> {
        let entry = self.registry.component(component)?;
        self.ensure_alive(entity)?;
        Ok((entry.has)(self, entity))
    }

    /// Sets one field of a component from JSON: `path` is `Component.field.sub` with numeric
    /// segments or `[n]` for array elements (just `Component` replaces the whole value). The
    /// edited JSON is checked against the component's schema (unknown fields are reported
    /// with the declared ones) and deserialized again, so type errors name the field and the
    /// expected type.
    pub fn set_field(&mut self, entity: Entity, path: &str, value: Value) -> Result<(), EcsError> {
        let (component, segments) = parse_path(path)?;
        let entry = self.registry.component(component)?;
        let current = self.get_json(entity, component)?;
        let edited = edit(current, &segments, value, entry.name)?;
        self.registry.check_component_fields(entry.name, &edited)?;
        (entry.insert_json)(self, entity, edited)
    }

    /// The resource called `resource`, as JSON.
    pub fn resource_json(&self, resource: &str) -> Result<Value, EcsError> {
        let entry = self.registry.resource(resource)?;
        (entry.get_json)(self).unwrap_or_else(|| {
            Err(EcsError::MissingResource {
                resource: entry.name.to_owned(),
            })
        })
    }

    /// Inserts (or replaces) the resource called `resource` from its JSON value (unknown
    /// fields are errors, as for [`World::insert_json`]).
    pub fn insert_resource_json(&mut self, resource: &str, value: Value) -> Result<(), EcsError> {
        let entry = self.registry.resource(resource)?;
        self.registry.check_resource_fields(entry.name, &value)?;
        (entry.insert_json)(self, value)
    }

    /// Sets one field of a resource from JSON (`WorldRng.seed`, same rules as
    /// [`World::set_field`]).
    pub fn set_resource_field(&mut self, path: &str, value: Value) -> Result<(), EcsError> {
        let (resource, segments) = parse_path(path)?;
        let entry = self.registry.resource(resource)?;
        let current = self.resource_json(resource)?;
        let edited = edit(current, &segments, value, entry.name)?;
        self.registry.check_resource_fields(entry.name, &edited)?;
        (entry.insert_json)(self, edited)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use serde_json::json;

    use super::{Segment, parse_path};
    use crate::entity::Entity;
    use crate::error::EcsError;
    use crate::name::Name;
    use crate::test_util::{Health, Loadout, Loose, Position};
    use crate::world::World;

    fn world() -> (World, Entity) {
        let mut world = World::new();
        world.register::<Health>().expect("register");
        world.register::<Position>().expect("register");
        world.register::<Loadout>().expect("register");
        let entity = world
            .spawn((
                Name::new("bot_1"),
                Health::new(100),
                Position::new(0.1, -2.5),
            ))
            .expect("spawn");
        (world, entity)
    }

    #[test]
    fn json_round_trip_keeps_short_floats() {
        let (mut world, bot) = world();
        let position = world.get_json(bot, "Position").expect("json");
        assert_eq!(position, json!({"x": 0.1, "y": -2.5}));
        assert_eq!(position.to_string(), r#"{"x":0.1,"y":-2.5}"#);
        world
            .insert_json(bot, "Position", json!({"x": 3.25, "y": 0.1}))
            .expect("insert");
        assert_eq!(
            world.get::<Position>(bot).map(|p| (p.x, p.y)),
            Some((3.25, 0.1))
        );
        assert_eq!(world.get_json(bot, "Name").expect("json"), json!("bot_1"));
    }

    #[test]
    fn by_name_insert_remove_and_has() {
        let (mut world, bot) = world();
        let other = world.spawn(()).expect("spawn");
        assert_eq!(world.has_component(other, "Health"), Ok(false));
        world
            .insert_json(other, "Health", json!({"current": 5, "max": 10}))
            .expect("insert");
        assert_eq!(world.has_component(other, "Health"), Ok(true));
        assert_eq!(world.remove_by_name(other, "Health"), Ok(true));
        assert_eq!(world.remove_by_name(other, "Health"), Ok(false));
        assert!(matches!(
            world.get_json(other, "Health"),
            Err(EcsError::MissingComponent { .. })
        ));
        world.despawn(other);
        assert_eq!(
            world.get_json(other, "Health"),
            Err(EcsError::NoSuchEntity(other))
        );
        let unnamed = world.spawn(()).expect("spawn");
        let duplicate = world.insert_json(unnamed, "Name", json!("bot_1"));
        assert!(matches!(duplicate, Err(EcsError::DuplicateName { owner, .. }) if owner == bot));
    }

    #[test]
    fn errors_name_the_component_the_field_and_the_expected_type() {
        let (mut world, bot) = world();
        let unknown = world
            .insert_json(bot, "Helth", json!({}))
            .expect_err("unknown component");
        assert_eq!(
            unknown.to_string(),
            "unknown component `Helth`; registered: `Health`, `Loadout`, `Name`, `Position`"
        );
        let wrong_type = world
            .insert_json(bot, "Health", json!({"current": "full", "max": 10}))
            .expect_err("wrong type");
        assert_eq!(
            wrong_type,
            EcsError::InvalidValue {
                component: "Health".to_owned(),
                field: Some("current".to_owned()),
                message: "invalid type: string \"full\", expected i32".to_owned(),
            }
        );
        let missing = world
            .insert_json(bot, "Health", json!({"current": 1}))
            .expect_err("missing field");
        assert_eq!(
            missing.to_diagnostic().expected.as_deref(),
            Some("field `max`")
        );
        let typo = world
            .insert_json(bot, "Health", json!({"current": 1, "max": 2, "regen": 1}))
            .expect_err("unknown field");
        assert_eq!(
            typo.to_string(),
            "`Health` has no field `regen`; available: `current`, `max`"
        );
    }

    #[test]
    fn typos_are_errors_even_without_deny_unknown_fields() {
        let (mut world, bot) = world();
        world.register::<Transform>().expect("register");
        world.register::<Loose>().expect("register");
        world
            .insert_bundle(bot, (Transform::default(), Loose { value: 1 }))
            .expect("insert");
        let declared = || {
            ["rotation", "scale", "translation"]
                .map(str::to_owned)
                .to_vec()
        };
        let typo = world.insert_json(bot, "Transform", json!({"tranlation": [1.0, 2.0, 3.0]}));
        assert_eq!(
            typo,
            Err(EcsError::NoSuchField {
                component: "Transform".to_owned(),
                field: "tranlation".to_owned(),
                available: declared(),
            })
        );
        let cleared_typo = world.set_field(bot, "Transform.tranlation", json!(null));
        assert_eq!(
            cleared_typo,
            Err(EcsError::NoSuchField {
                component: "Transform".to_owned(),
                field: "tranlation".to_owned(),
                available: declared(),
            })
        );
        // `Loose` has no `deny_unknown_fields`: serde alone would drop the key in silence.
        let loose = world.insert_json(bot, "Loose", json!({"value": 2, "valeu": 3}));
        assert_eq!(
            loose.map_err(|err| err.to_string()),
            Err("`Loose` has no field `valeu`; available: `value`".to_owned())
        );
        assert!(world.set_field(bot, "Loose.valeu", json!(null)).is_err());
        assert_eq!(
            world.get::<Loose>(bot).map(|l| l.value),
            Some(1),
            "unchanged"
        );
        assert_eq!(
            world.get::<Transform>(bot).map(|t| *t),
            Some(Transform::default())
        );
    }

    #[test]
    fn set_field_edits_one_field() {
        let (mut world, bot) = world();
        world
            .set_field(bot, "Health.current", json!(42))
            .expect("set");
        assert_eq!(
            world.get::<Health>(bot).map(|h| (h.current, h.max)),
            Some((42, 100))
        );
        world
            .set_field(bot, "Position", json!({"x": 1.0, "y": 2.0}))
            .expect("whole value");
        assert_eq!(world.get::<Position>(bot).map(|p| p.x), Some(1.0));

        let entity = world
            .spawn(crate::test_util::Loadout::default())
            .expect("spawn");
        world
            .set_field(entity, "Loadout.slots[1]", json!(7))
            .expect("index");
        world
            .set_field(entity, "Loadout.slots.2", json!(8))
            .expect("numeric segment");
        world
            .set_field(entity, "Loadout.label", json!("rifle"))
            .expect("optional field skipped when serialized");
        let loadout = world.get_json(entity, "Loadout").expect("json");
        assert_eq!(loadout, json!({"slots": [0, 7, 8], "label": "rifle"}));
        for _ in 0..2 {
            // Clearing an optional field, also when it is already absent.
            world
                .set_field(entity, "Loadout.label", json!(null))
                .expect("clear");
        }
        let loadout = world.get_json(entity, "Loadout").expect("json");
        assert_eq!(loadout, json!({"slots": [0, 7, 8]}));
    }

    #[test]
    fn set_field_reports_what_exists() {
        let (mut world, bot) = world();
        let typo = world
            .set_field(bot, "Health.curent", json!(1))
            .expect_err("typo");
        assert_eq!(
            typo,
            EcsError::NoSuchField {
                component: "Health".to_owned(),
                field: "curent".to_owned(),
                available: vec!["current".to_owned(), "max".to_owned()],
            }
        );
        assert_eq!(
            typo.to_string(),
            "`Health` has no field `curent`; available: `current`, `max`"
        );
        let wrong_type = world
            .set_field(bot, "Health.current", json!("lots"))
            .expect_err("type");
        let diagnostic = wrong_type.to_diagnostic();
        assert_eq!(diagnostic.field.as_deref(), Some("Health.current"));
        assert_eq!(diagnostic.expected.as_deref(), Some("i32"));
        let entity = world
            .spawn(crate::test_util::Loadout::default())
            .expect("spawn");
        let out_of_range = world
            .set_field(entity, "Loadout.slots[9]", json!(1))
            .expect_err("index");
        assert_eq!(
            out_of_range.to_string(),
            "`Loadout` has no field `slots[9]`; available: `[0]..[2]`"
        );
        let deep = world
            .set_field(bot, "Health.current.value", json!(1))
            .expect_err("scalar has no fields");
        assert!(matches!(deep, EcsError::NoSuchField { .. }), "{deep:?}");
        let nested_typo = world
            .set_field(entity, "Loadout.slot[0]", json!(1))
            .expect_err("intermediate typo");
        assert_eq!(
            nested_typo.to_string(),
            "`Loadout` has no field `slot`; available: `slots`"
        );
        let skipped_typo = world
            .set_field(entity, "Loadout.lable", json!("x"))
            .expect_err("typo of a skipped field");
        assert_eq!(
            skipped_typo.to_string(),
            "`Loadout` has no field `lable`; available: `label`, `slots`"
        );
        assert_eq!(
            world.get::<Health>(bot).map(|h| h.current),
            Some(100),
            "unchanged"
        );
    }

    #[test]
    fn resources_by_name() {
        let mut world = World::new();
        world
            .register_resource::<ferro_core::WorldRng>()
            .expect("register");
        assert!(matches!(
            world.resource_json("WorldRng"),
            Err(EcsError::MissingResource { .. })
        ));
        world
            .insert_resource_json("WorldRng", json!({"seed": 5, "streams": {}}))
            .expect("insert");
        assert_eq!(world.resource::<ferro_core::WorldRng>().seed(), 5);
        world
            .set_resource_field("WorldRng.seed", json!(6))
            .expect("set");
        assert_eq!(
            world.resource_json("WorldRng").expect("json"),
            json!({"seed": 6, "streams": {}})
        );
        assert!(world.set_resource_field("WorldRng.sed", json!(1)).is_err());
    }

    #[test]
    fn paths_parse_keys_and_indices() {
        assert_eq!(
            parse_path("Transform.translation[1]").expect("valid"),
            (
                "Transform",
                vec![Segment::Key("translation".to_owned()), Segment::Index(1)]
            )
        );
        assert_eq!(
            parse_path("A.b.2.c[0][3]").expect("valid"),
            (
                "A",
                vec![
                    Segment::Key("b".to_owned()),
                    Segment::Index(2),
                    Segment::Key("c".to_owned()),
                    Segment::Index(0),
                    Segment::Index(3),
                ]
            )
        );
        assert_eq!(parse_path("Health").expect("valid"), ("Health", vec![]));
        for bad in ["", ".x", "A..b", "A.b[", "A.b[x]", "A.b[1]c", "A[0]"] {
            assert!(parse_path(bad).is_err(), "{bad:?} must be rejected");
        }
    }
}
