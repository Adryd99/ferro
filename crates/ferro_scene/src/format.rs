//! The shapes of scene and prefab files (ADR-0094), for parsing and for their JSON Schemas.
//!
//! The environment, component values, overrides, transforms and child entities are read on
//! their own after the document parses (so that one bad value does not hide the others): here
//! they are `IgnoredAny`, and `#[schemars(with = ...)]` gives the schema of what they really
//! hold.

use std::borrow::Cow;
use std::collections::BTreeMap;

use ferro_core::AssetPath;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::environment::Environment;
use crate::transform::TransformDesc;

/// A scene file: `Scene(seed: 42, style: "style/default.ron", environment: ..., entities:
/// [...])`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "Scene", deny_unknown_fields)]
pub(crate) struct SceneFile {
    /// Seed of the world RNG (`--seed` wins over it).
    #[serde(default)]
    pub(crate) seed: Option<u64>,
    /// The global look file (format of the renderer, M4).
    #[serde(default)]
    pub(crate) style: Option<AssetPath>,
    /// Sky, sun, ambient light and light probes.
    #[serde(default)]
    #[schemars(with = "Option<Environment>")]
    #[allow(
        dead_code,
        reason = "read through the source map, so that its errors do not hide the others"
    )]
    pub(crate) environment: Option<IgnoredAny>,
    /// The entities, spawned in this order (each followed by its children).
    #[serde(default)]
    #[schemars(with = "Vec<EntityFile>")]
    #[allow(
        dead_code,
        reason = "read through the source map, one entity at a time"
    )]
    pub(crate) entities: Vec<IgnoredAny>,
}

/// A prefab file: `Prefab(components: {...}, children: [...])`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "Prefab", deny_unknown_fields)]
pub(crate) struct PrefabFile {
    /// Components of every instance, by name.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, ComponentValue>")]
    #[allow(dead_code, reason = "read through the source map, one value at a time")]
    pub(crate) components: BTreeMap<String, IgnoredAny>,
    /// Child entities of every instance, named `<instance>/<child>`.
    #[serde(default)]
    #[schemars(with = "Vec<EntityFile>")]
    #[allow(
        dead_code,
        reason = "read through the source map, one entity at a time"
    )]
    pub(crate) children: Vec<IgnoredAny>,
}

/// An entity of a scene, or a child of an entity or a prefab.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "Entity", deny_unknown_fields)]
pub(crate) struct EntityFile {
    /// Unique among its siblings: one segment of ASCII letters, digits and `_`, not starting
    /// with a digit (at most 64 characters). A child's full name is `<parent>/<name>`.
    pub(crate) name: String,
    /// A prefab whose components and children the entity gets.
    #[serde(default)]
    pub(crate) prefab: Option<AssetPath>,
    /// Position, orientation and scale (relative to the parent for a child).
    #[serde(default)]
    #[schemars(with = "Option<TransformDesc>")]
    #[allow(dead_code, reason = "read through the source map")]
    pub(crate) transform: Option<IgnoredAny>,
    /// Components to add (not ones the prefab already has: use `overrides`).
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, ComponentValue>")]
    #[allow(dead_code, reason = "read through the source map, one value at a time")]
    pub(crate) components: BTreeMap<String, IgnoredAny>,
    /// Changes to components the entity has: the listed fields only.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, ComponentValue>")]
    #[allow(dead_code, reason = "read through the source map, one value at a time")]
    pub(crate) overrides: BTreeMap<String, IgnoredAny>,
    /// Child entities, after those of the prefab.
    #[serde(default)]
    #[schemars(with = "Vec<EntityFile>")]
    #[allow(
        dead_code,
        reason = "read through the source map, one entity at a time"
    )]
    pub(crate) children: Vec<IgnoredAny>,
}

/// Schema of a component value in a scene or prefab file: it depends on the component.
pub(crate) struct ComponentValue;

impl JsonSchema for ComponentValue {
    fn schema_name() -> Cow<'static, str> {
        "ComponentValue".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "The value of a registered component, written in RON with the \
                            component's own type (see `ferro schema <Component>`); in \
                            `overrides`, only the fields to change."
        })
    }
}
