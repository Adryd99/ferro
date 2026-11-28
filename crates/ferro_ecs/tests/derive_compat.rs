//! `#[derive(Component)]` compiles for every shape of struct other code writes, and field-wise
//! overrides (ADR-0091) work with the serde attributes components use.

#![allow(dead_code)]

use std::collections::BTreeMap;

use ferro_core::{AssetPath, RonSlice};
use ferro_ecs::{Component, Entity, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

fn named<C: Component>() -> &'static str {
    C::NAME
}

fn five() -> u32 {
    5
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
#[serde(default, rename_all = "SCREAMING_SNAKE_CASE")]
struct Defaults {
    #[serde(default = "five")]
    max_ammo: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    #[serde(alias = "owner_id")]
    owner: Option<Entity>,
}

mod as_text {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &u32, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
struct WithCustomField {
    #[serde(with = "as_text")]
    #[schemars(with = "String")]
    count: u32,
}

#[derive(Component, Clone, Debug)]
struct Borrowing {
    label: &'static str,
}

#[derive(Component, Clone, Debug)]
struct ConstGeneric<const N: usize> {
    data: [u8; N],
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub(crate) struct Visibility {
    pub(crate) r#type: u8,
    /// A documented field.
    pub visibility: f32,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[component(name = "Spawner")]
#[serde(deny_unknown_fields)]
struct SpawnerComponent {
    every_ticks: u32,
    #[serde(skip)]
    countdown: u32,
    prefab: AssetPath,
    weights: BTreeMap<String, f32>,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
struct Empty {}

#[test]
fn every_shape_derives() {
    assert_eq!(named::<Defaults>(), "Defaults");
    assert_eq!(named::<Borrowing>(), "Borrowing", "a borrowed field");
    assert_eq!(
        named::<ConstGeneric<4>>(),
        "ConstGeneric",
        "a const generic"
    );
    assert_eq!(named::<SpawnerComponent>(), "Spawner");
    assert_eq!(named::<Empty>(), "Empty");
    let _ = (
        Borrowing { label: "x" }.label,
        ConstGeneric::<2> { data: [1, 2] }.data,
    );
}

#[test]
fn renamed_and_defaulted_fields_override_by_their_serde_names() {
    let mut world = World::new();
    world.register::<Defaults>().expect("register");
    world.register::<SpawnerComponent>().expect("register");
    world.register::<Visibility>().expect("register");
    world.register::<WithCustomField>().expect("register");
    world.register::<Empty>().expect("register");
    let registry = world.registry();
    assert_eq!(registry.overrides_fields("Defaults"), Ok(true));
    assert_eq!(registry.overrides_fields("WithCustomField"), Ok(true));
    assert_eq!(
        registry.overrides_fields("Empty"),
        Ok(false),
        "no fields to list"
    );
    let source = |text| RonSlice::document("prefabs/p.ron", text);
    let current = registry
        .component_from_ron("Defaults", &source("(TAGS: [\"a\"])"))
        .expect("defaults fill the rest");
    assert_eq!(
        current,
        json!({"MAX_AMMO": 5, "TAGS": ["a"], "OWNER": null})
    );
    let overridden = registry
        .override_from_ron(
            "Defaults",
            &current,
            &source("(MAX_AMMO: 30, OWNER: \"2v0\")"),
        )
        .expect("override");
    assert_eq!(
        overridden,
        json!({"MAX_AMMO": 30, "TAGS": ["a"], "OWNER": "2v0"})
    );
    // Content files use the main serde name: an alias is not in the schema (ADR-0011).
    let alias = registry
        .override_from_ron("Defaults", &current, &source("(owner_id: \"2v0\")"))
        .expect_err("aliases are not content names");
    assert_eq!(alias.field.as_deref(), Some("owner_id"));
    let spawner = registry
        .component_from_ron(
            "Spawner",
            &source("(every_ticks: 128, prefab: \"prefabs/bot.ron\", weights: {\"wide\": 0.5})"),
        )
        .expect("value");
    let faster = registry
        .override_from_ron("Spawner", &spawner, &source("(every_ticks: 64)"))
        .expect("override");
    assert_eq!(faster["every_ticks"], 64);
    assert_eq!(faster["prefab"], "prefabs/bot.ron");
    let typed = registry
        .override_from_ron(
            "Visibility",
            &json!({"type": 1, "visibility": 0.5}),
            &source("(type: 2)"),
        )
        .expect("raw identifiers use their plain name");
    assert_eq!(typed, json!({"type": 2, "visibility": 0.5}));
    let whole = registry
        .override_from_ron(
            "WithCustomField",
            &json!({"count": "1"}),
            &source("(count: \"7\")"),
        )
        .expect("whole value");
    assert_eq!(whole, json!({"count": "7"}));
}
