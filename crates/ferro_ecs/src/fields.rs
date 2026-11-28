//! Checks that a JSON value only uses the fields its type declares, using the type's JSON
//! Schema (ADR-0011). Serde ignores unknown fields unless a type denies them, so without this
//! check a typo (`tranlation`) given to `insert_json` or `set_field` would be dropped in
//! silence instead of reported with the valid names (design principle 6).
//!
//! The walk follows what schemars generates: local `$ref`s, `properties`,
//! `additionalProperties`, `items`, `prefixItems` and the `allOf`/`anyOf`/`oneOf`
//! combinators. An object schema is closed when it lists `properties` (or forbids additional
//! ones) and allows no additional properties; maps, flattened extra fields and untyped values
//! are open. Where the schema does not say which subschema applies to a field (the same field
//! in two variants of an untagged enum), the walk does not look below it rather than guess.
//!
//! The same walk checks the RON text of values read from content files ([`check_ron`],
//! ADR-0091) and finds the asset paths of a value ([`asset_paths`], ADR-0093).

use std::collections::BTreeSet;

use ferro_core::field_path;
use ferro_core::{AssetPath, RonField, RonNode, RonShape};
use serde_json::Value;

use crate::error::EcsError;
use crate::reflect::{Segment, display};

/// How deep `$ref`s and combinators are followed from one node (a guard against cycles).
const MAX_DEPTH: usize = 32;

/// Which keys an object schema accepts.
enum Keys<'s> {
    /// Only the declared ones.
    Closed(BTreeSet<&'s str>),
    /// Any key.
    Open,
}

/// Rejects a key of `value` (at any depth) that the schema of `owner` does not declare, with
/// the declared keys of that object.
pub(crate) fn check(owner: &str, schema: &Value, value: &Value) -> Result<(), EcsError> {
    let mut path = Vec::new();
    walk(schema, schema, value, &mut path).map_err(|available| EcsError::NoSuchField {
        component: owner.to_owned(),
        field: display(&path),
        available,
    })
}

/// Checks `value` against `node`; on failure `path` ends with the unknown key and the error
/// holds the declared ones.
fn walk(
    root: &Value,
    node: &Value,
    value: &Value,
    path: &mut Vec<Segment>,
) -> Result<(), Vec<String>> {
    match value {
        Value::Object(map) => {
            // Sorted, so the reported key does not depend on the map's order.
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            if let Some(Keys::Closed(declared)) = object_keys(root, node, 0)
                && let Some((unknown, _)) = entries
                    .iter()
                    .find(|(key, _)| !declared.contains(key.as_str()))
            {
                path.push(Segment::Key((*unknown).clone()));
                return Err(declared.iter().map(|key| (*key).to_owned()).collect());
            }
            for (key, item) in entries {
                if let Some(child) = property(root, node, key) {
                    path.push(Segment::Key(key.clone()));
                    walk(root, child, item, path)?;
                    path.pop();
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                if let Some(child) = element(root, node, index) {
                    path.push(Segment::Index(index));
                    walk(root, child, item, path)?;
                    path.pop();
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Whether `schema` describes a struct with named fields: an object that declares properties
/// (overrides of such components list fields, ADR-0091).
pub(crate) fn is_struct(schema: &Value) -> bool {
    resolve(schema, schema).is_some_and(|node| {
        node.get("properties")
            .and_then(Value::as_object)
            .is_some_and(|properties| !properties.is_empty())
    })
}

/// Every string of `value` whose schema is an asset path (`format` is
/// [`AssetPath::SCHEMA_FORMAT`]), with its field path inside the value, in value order (object
/// keys sorted). Where the schema does not say which subschema applies, nothing below is
/// collected.
pub(crate) fn asset_paths(schema: &Value, value: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    collect_assets(schema, schema, value, &mut String::new(), &mut out, 0);
    out
}

fn collect_assets(
    root: &Value,
    node: &Value,
    value: &Value,
    path: &mut String,
    out: &mut Vec<(String, String)>,
    depth: usize,
) {
    if depth > 4 * MAX_DEPTH {
        return;
    }
    match value {
        Value::String(text) if is_asset_path(root, node, 0) => {
            out.push((path.clone(), text.clone()));
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (key, item) in entries {
                if let Some(child) = property(root, node, key) {
                    let length = path.len();
                    field_path::push_key(path, key);
                    collect_assets(root, child, item, path, out, depth + 1);
                    path.truncate(length);
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                if let Some(child) = element(root, node, index) {
                    let length = path.len();
                    field_path::push_index(path, index);
                    collect_assets(root, child, item, path, out, depth + 1);
                    path.truncate(length);
                }
            }
        }
        _ => {}
    }
}

/// Whether the schema `node` (or one of its `allOf`/`anyOf`/`oneOf` branches, e.g. an
/// `Option<AssetPath>`) is an asset path.
fn is_asset_path(root: &Value, node: &Value, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    let Some(node) = resolve(root, node) else {
        return false;
    };
    node.get("format").and_then(Value::as_str) == Some(AssetPath::SCHEMA_FORMAT)
        || branches(node).any(|branch| is_asset_path(root, branch, depth + 1))
}

/// A struct field written in RON that the schema does not declare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnknownRonField {
    /// Field path of the unknown field inside the value (`head.ofset`).
    pub(crate) path: String,
    /// Its name (`ofset`).
    pub(crate) name: String,
    /// The fields declared at that level, sorted.
    pub(crate) available: Vec<String>,
}

/// Rejects a struct field written in the RON text of a value (`node`, at any depth) that the
/// schema does not declare: the rule of [`check`] for content files, so that a typo is an
/// error also for types without `deny_unknown_fields` (ADR-0091). Enum variants written as
/// `Burst(shots: 3)` or `Literal("x")` are followed into the variant's schema; where the
/// schema does not say which subschema applies, the walk does not look below.
pub(crate) fn check_ron(schema: &Value, node: &RonNode) -> Result<(), UnknownRonField> {
    let mut path = String::new();
    walk_ron(schema, schema, node, &mut path, 0)
}

fn walk_ron(
    root: &Value,
    schema: &Value,
    node: &RonNode,
    path: &mut String,
    depth: usize,
) -> Result<(), UnknownRonField> {
    if depth > 4 * MAX_DEPTH {
        return Ok(());
    }
    let variant = node
        .name
        .as_deref()
        .filter(|name| is_variant(root, schema, name, &node.shape));
    if let Some(name) = variant {
        let Some(inner) = property(root, schema, name) else {
            return Ok(());
        };
        let length = path.len();
        field_path::push_key(path, name);
        let result = match &node.shape {
            RonShape::Struct(fields) => walk_fields(root, inner, fields, path, depth),
            RonShape::Tuple(items) if items.len() == 1 => {
                walk_ron(root, inner, &items[0], path, depth + 1)
            }
            RonShape::Tuple(items) => walk_items(root, inner, items, path, depth),
            _ => Ok(()),
        };
        path.truncate(length);
        return result;
    }
    match &node.shape {
        RonShape::Struct(fields) => walk_fields(root, schema, fields, path, depth),
        // `Name(x)`: a newtype struct, whose schema is the one of `x`.
        RonShape::Tuple(items) if node.name.is_some() && items.len() == 1 => {
            walk_ron(root, schema, &items[0], path, depth + 1)
        }
        RonShape::Tuple(items) | RonShape::List(items) => {
            walk_items(root, schema, items, path, depth)
        }
        RonShape::Map(entries) => {
            for entry in entries {
                let (Some(key), Some(value)) = (&entry.key_text, &entry.value) else {
                    continue;
                };
                if let Some(child) = property(root, schema, key) {
                    let length = path.len();
                    field_path::push_key(path, key);
                    walk_ron(root, child, value, path, depth + 1)?;
                    path.truncate(length);
                }
            }
            Ok(())
        }
        RonShape::Leaf => Ok(()),
    }
}

/// Whether `Name(...)` is the enum variant `name` of the schema rather than a struct called
/// `name`: the schema declares a key `name` and, for a struct, none of the written fields.
fn is_variant(root: &Value, schema: &Value, name: &str, shape: &RonShape) -> bool {
    let Some(Keys::Closed(declared)) = object_keys(root, schema, 0) else {
        return false;
    };
    declared.contains(name)
        && match shape {
            RonShape::Struct(fields) => !fields.iter().any(|f| declared.contains(f.name.as_str())),
            RonShape::Tuple(_) => true,
            _ => false,
        }
}

fn walk_fields(
    root: &Value,
    schema: &Value,
    fields: &[RonField],
    path: &mut String,
    depth: usize,
) -> Result<(), UnknownRonField> {
    let keys = object_keys(root, schema, 0);
    for field in fields {
        let length = path.len();
        field_path::push_key(path, &field.name);
        if let Some(Keys::Closed(declared)) = &keys
            && !declared.contains(field.name.as_str())
        {
            return Err(UnknownRonField {
                path: path.clone(),
                name: field.name.clone(),
                available: declared.iter().map(|key| (*key).to_owned()).collect(),
            });
        }
        if let (Some(value), Some(child)) = (&field.value, property(root, schema, &field.name)) {
            walk_ron(root, child, value, path, depth + 1)?;
        }
        path.truncate(length);
    }
    Ok(())
}

fn walk_items(
    root: &Value,
    schema: &Value,
    items: &[RonNode],
    path: &mut String,
    depth: usize,
) -> Result<(), UnknownRonField> {
    for (index, item) in items.iter().enumerate() {
        if let Some(child) = element(root, schema, index) {
            let length = path.len();
            field_path::push_index(path, index);
            walk_ron(root, child, item, path, depth + 1)?;
            path.truncate(length);
        }
    }
    Ok(())
}

/// Follows local `$ref`s (`#`, `#/$defs/<name>`, `#/definitions/<name>`) from `node`.
fn resolve<'s>(root: &'s Value, mut node: &'s Value) -> Option<&'s Value> {
    for _ in 0..MAX_DEPTH {
        let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
            return Some(node);
        };
        node = if reference == "#" {
            root
        } else if let Some(name) = reference.strip_prefix("#/$defs/") {
            root.get("$defs")?.get(name)?
        } else {
            root.get("definitions")?
                .get(reference.strip_prefix("#/definitions/")?)?
        };
    }
    None
}

/// The subschemas of `allOf`, `anyOf` and `oneOf`.
fn branches(node: &Value) -> impl Iterator<Item = &Value> {
    ["allOf", "anyOf", "oneOf"]
        .into_iter()
        .filter_map(|keyword| node.get(keyword)?.as_array())
        .flatten()
}

/// The keys an object described by `node` may have, if the schema says.
fn object_keys<'s>(root: &'s Value, node: &'s Value, depth: usize) -> Option<Keys<'s>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let node = resolve(root, node)?;
    let declared = || -> BTreeSet<&'s str> {
        node.get("properties")
            .and_then(Value::as_object)
            .map(|properties| properties.keys().map(String::as_str).collect())
            .unwrap_or_default()
    };
    if node.get("patternProperties").is_some() {
        return Some(Keys::Open);
    }
    let mut keys = match node.get("additionalProperties") {
        Some(Value::Bool(false)) => Some(declared()),
        Some(_) => return Some(Keys::Open),
        None if node.get("properties").is_some() => Some(declared()),
        None => None,
    };
    // A value matching any branch is accepted: the keys of all object branches.
    for branch in branches(node) {
        match object_keys(root, branch, depth + 1) {
            Some(Keys::Open) => return Some(Keys::Open),
            Some(Keys::Closed(more)) => keys.get_or_insert_with(BTreeSet::new).extend(more),
            None => {}
        }
    }
    keys.map(Keys::Closed)
}

/// The subschema of field `key` in `node`, if exactly one applies.
fn property<'s>(root: &'s Value, node: &'s Value, key: &str) -> Option<&'s Value> {
    let mut found = Vec::new();
    collect(root, node, 0, &mut found, &|node| {
        let declared = node.get("properties").and_then(|p| p.get(key));
        declared.or_else(|| node.get("additionalProperties").filter(|s| s.is_object()))
    });
    single(found)
}

/// The subschema of element `index` in `node`, if exactly one applies.
fn element<'s>(root: &'s Value, node: &'s Value, index: usize) -> Option<&'s Value> {
    let mut found = Vec::new();
    collect(root, node, 0, &mut found, &|node| {
        let prefix = node.get("prefixItems").and_then(Value::as_array);
        match prefix.and_then(|prefix| prefix.get(index)) {
            Some(schema) => Some(schema),
            None => node.get("items").filter(|s| s.is_object()),
        }
    });
    single(found)
}

/// Pushes what `pick` finds in `node` and in its combinator branches.
fn collect<'s>(
    root: &'s Value,
    node: &'s Value,
    depth: usize,
    found: &mut Vec<&'s Value>,
    pick: &dyn Fn(&'s Value) -> Option<&'s Value>,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let Some(node) = resolve(root, node) else {
        return;
    };
    if let Some(schema) = pick(node)
        && !found.contains(&schema)
    {
        found.push(schema);
    }
    for branch in branches(node) {
        collect(root, branch, depth + 1, found, pick);
    }
}

/// The only candidate, or nothing when there is none or the candidates disagree.
fn single(found: Vec<&Value>) -> Option<&Value> {
    match found.as_slice() {
        [only] => Some(only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use schemars::{JsonSchema, schema_for};
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::check;
    use crate::error::EcsError;

    #[derive(Serialize, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Sight {
        zoom: f32,
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    struct Loose {
        a: i32,
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    enum Mode {
        Auto,
        Burst { shots: u32 },
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    #[serde(untagged)]
    enum Either {
        Left { inner: Sight },
        Right { inner: Loose },
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    struct Gun {
        sight: Sight,
        spare: Option<Sight>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        mags: Vec<Sight>,
        pair: (u8, Sight),
        notes: BTreeMap<String, Sight>,
        loose: Loose,
        mode: Mode,
        either: Either,
        extra: serde_json::Value,
    }

    fn gun(value: serde_json::Value) -> Result<(), EcsError> {
        check("Gun", schema_for!(Gun).as_value(), &value)
    }

    fn unknown(field: &str, available: &[&str]) -> Result<(), EcsError> {
        Err(EcsError::NoSuchField {
            component: "Gun".to_owned(),
            field: field.to_owned(),
            available: available.iter().map(|s| (*s).to_owned()).collect(),
        })
    }

    #[test]
    fn declared_fields_pass_at_every_depth() {
        let valid = json!({
            "sight": {"zoom": 2.0}, "spare": null, "label": "x", "mags": [{"zoom": 1.0}],
            "pair": [1, {"zoom": 3.0}], "notes": {"any key": {"zoom": 1.0}},
            "loose": {"a": 1}, "mode": {"Burst": {"shots": 3}},
            "either": {"inner": {"zoom": 1.0}}, "extra": {"anything": [1, {"goes": true}]}
        });
        assert_eq!(gun(valid), Ok(()));
        assert_eq!(gun(json!({"spare": {"zoom": 1.0}, "mode": "Auto"})), Ok(()));
    }

    #[test]
    fn unknown_fields_are_reported_with_the_declared_ones() {
        let gun_fields = [
            "either", "extra", "label", "loose", "mags", "mode", "notes", "pair", "sight", "spare",
        ];
        assert_eq!(gun(json!({"lable": "x"})), unknown("lable", &gun_fields));
        assert_eq!(gun(json!({"lable": null})), unknown("lable", &gun_fields));
        assert_eq!(
            gun(json!({"sight": {"zooom": 1.0}})),
            unknown("sight.zooom", &["zoom"])
        );
        assert_eq!(
            gun(json!({"spare": {"zom": 1.0}})),
            unknown("spare.zom", &["zoom"])
        );
        assert_eq!(
            gun(json!({"mags": [{"zoom": 1.0}, {"x": 1}]})),
            unknown("mags[1].x", &["zoom"])
        );
        assert_eq!(
            gun(json!({"pair": [1, {"y": 1}]})),
            unknown("pair[1].y", &["zoom"])
        );
        assert_eq!(
            gun(json!({"notes": {"k": {"z": 1}}})),
            unknown("notes.k.z", &["zoom"])
        );
        assert_eq!(gun(json!({"loose": {"b": 1}})), unknown("loose.b", &["a"]));
        assert_eq!(
            gun(json!({"mode": {"Burts": {}}})),
            unknown("mode.Burts", &["Burst"])
        );
        assert_eq!(
            gun(json!({"mode": {"Burst": {"shot": 3}}})),
            unknown("mode.Burst.shot", &["shots"])
        );
    }

    #[test]
    fn ambiguous_subschemas_are_not_guessed() {
        // `inner` is a `Sight` in one variant and a `Loose` in the other: not checked below.
        assert_eq!(gun(json!({"either": {"inner": {"a": 1}}})), Ok(()));
        assert_eq!(
            gun(json!({"either": {"iner": {}}})),
            unknown("either.iner", &["inner"])
        );
        // Scalars and untyped schemas have no fields to check.
        assert_eq!(check("X", &json!(true), &json!({"a": 1})), Ok(()));
        assert_eq!(
            check("X", &json!({"type": "object"}), &json!({"a": 1})),
            Ok(())
        );
    }
}
