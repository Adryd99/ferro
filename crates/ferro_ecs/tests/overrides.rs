//! Components read from RON and typed field-wise overrides (ADR-0091), through the registry,
//! the way scene and prefab loaders use them.

use std::collections::BTreeMap;

use ferro_core::{AssetPath, RonSlice, SourceMap, Transform};
use ferro_ecs::{Component, Resource, World};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct MeshRenderer {
    mesh: AssetPath,
    material: AssetPath,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Sphere {
    radius: f32,
    offset: (f32, f32, f32),
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Cuboid {
    half: (f32, f32, f32),
    offset: (f32, f32, f32),
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Hitboxes {
    head: Sphere,
    body: Cuboid,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Health {
    max: u32,
    #[serde(default)]
    current: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
enum Peek {
    Wide,
    Jiggle,
    Shoulder,
    Hold,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct BotBrain {
    reaction_ms: u32,
    peek: Peek,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aim_error_deg: Option<f32>,
}

/// Serde names that differ from the Rust ones.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", rename = "Tuning")]
#[component(name = "Tuning")]
struct TuningComponent {
    reaction_ms: u32,
    #[serde(rename = "peek")]
    peek_style: Peek,
    #[serde(skip)]
    scratch: u32,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct SpawnPoint;

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Armor(u32);

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
enum Team {
    Red,
    Blue,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Tags {
    #[serde(flatten)]
    extra: BTreeMap<String, u32>,
}

/// Types without `deny_unknown_fields`: serde alone would drop a mistyped field.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct LooseInner {
    a: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
enum Mode {
    Auto,
    Burst { shots: u32 },
    Fixed(LooseInner),
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Loose {
    speed: f32,
    mode: Mode,
    inner: LooseInner,
    list: Vec<LooseInner>,
    map: BTreeMap<String, LooseInner>,
    maybe: Option<LooseInner>,
}

/// Asset paths in many places of a value.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
enum MeshSource {
    Primitive(String),
    File(AssetPath),
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Layer {
    texture: AssetPath,
    scale: f32,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Visual {
    mesh: MeshSource,
    material: AssetPath,
    decal: Option<AssetPath>,
    layers: Vec<Layer>,
    sounds: BTreeMap<String, AssetPath>,
    label: String,
}

/// A type without serde: a component holding it still derives and compiles.
#[derive(Clone, Debug, PartialEq)]
struct Handle(u64);

#[derive(Component, Clone, Debug)]
struct Cached {
    handle: Handle,
}

#[derive(Component, Clone, Debug)]
struct Unbounded<T: Send + Sync + 'static> {
    value: T,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(bound = "T: Serialize + DeserializeOwned")]
struct Bounded<T>
where
    T: Serialize + DeserializeOwned + Send + Sync + 'static,
{
    value: T,
}

/// The prefab of design §5, as written there.
const PREFAB: &str = r#"// prefabs/bot.ron
Prefab(
    components: {
        "MeshRenderer": (mesh: "models/bot.glb#mesh0", material: "materials/bot_red.ron"),
        "Hitboxes": (head: (radius: 0.14, offset: (0, 1.62, 0)), body: (half: (0.22, 0.4, 0.15), offset: (0, 1.15, 0))),
        "Health": (max: 150),
        "BotBrain": (reaction_ms: 250, peek: Jiggle),
    },
    children: [ (name: "weapon", prefab: "prefabs/rifle.ron") ],
)
"#;

fn world() -> World {
    let mut world = World::new();
    world.register::<MeshRenderer>().expect("register");
    world.register::<Hitboxes>().expect("register");
    world.register::<Health>().expect("register");
    world.register::<BotBrain>().expect("register");
    world.register::<TuningComponent>().expect("register");
    world.register::<SpawnPoint>().expect("register");
    world.register::<Armor>().expect("register");
    world.register::<Team>().expect("register");
    world.register::<Tags>().expect("register");
    world.register::<Transform>().expect("register");
    world.register::<Loose>().expect("register");
    world.register::<Visual>().expect("register");
    world
}

/// The value written at `path` of `text` (a file called `file`).
fn slice<'a>(file: &'a str, text: &'a str, path: &str) -> RonSlice<'a> {
    let bytes = SourceMap::new(text)
        .find(path)
        .and_then(|location| location.value_bytes)
        .unwrap_or_else(|| panic!("`{path}` is written"));
    RonSlice::new(file, text, bytes, path).expect("valid range")
}

/// A RON text that is a single value.
fn value(text: &str) -> RonSlice<'_> {
    RonSlice::document("scenes/test.ron", text)
}

#[test]
fn the_design_prefab_components_parse_as_written() {
    let world = world();
    let registry = world.registry();
    let component = |name: &str| {
        let source = slice("prefabs/bot.ron", PREFAB, &format!("components.{name}"));
        registry
            .component_from_ron(name, &source)
            .unwrap_or_else(|err| panic!("{name}: {err}"))
    };
    assert_eq!(
        component("MeshRenderer"),
        json!({"mesh": "models/bot.glb#mesh0", "material": "materials/bot_red.ron"})
    );
    assert_eq!(
        component("Hitboxes"),
        json!({
            "head": {"radius": 0.14, "offset": [0.0, 1.62, 0.0]},
            "body": {"half": [0.22, 0.4, 0.15], "offset": [0.0, 1.15, 0.0]}
        })
    );
    assert_eq!(component("Health"), json!({"max": 150, "current": null}));
    assert_eq!(
        component("BotBrain"),
        json!({"reaction_ms": 250, "peek": "Jiggle"})
    );
    // The JSON form is the registry's: it goes straight into the world.
    let brain = component("BotBrain");
    let mut world = world;
    let bot = world.spawn(()).expect("spawn");
    world.insert_json(bot, "BotBrain", brain).expect("insert");
    assert_eq!(
        world.get::<BotBrain>(bot).map(|b| b.peek),
        Some(Peek::Jiggle)
    );
}

#[test]
fn overrides_change_only_the_listed_fields_with_full_typing() {
    let world = world();
    let registry = world.registry();
    assert_eq!(registry.overrides_fields("BotBrain"), Ok(true));
    let prefab = registry
        .component_from_ron(
            "BotBrain",
            &value("(reaction_ms: 250, peek: Jiggle, aim_error_deg: 1.5)"),
        )
        .expect("prefab value");
    // The scene of design §5: `overrides: { "BotBrain": (reaction_ms: 220, peek: Wide) }`.
    let text = r#"(overrides: { "BotBrain": (reaction_ms: 220, peek: Wide) })"#;
    let overridden = registry
        .override_from_ron(
            "BotBrain",
            &prefab,
            &slice("s.ron", text, "overrides.BotBrain"),
        )
        .expect("override");
    assert_eq!(
        overridden,
        json!({"reaction_ms": 220, "peek": "Wide", "aim_error_deg": 1.5})
    );
    let cleared = registry
        .override_from_ron("BotBrain", &prefab, &value("(aim_error_deg: None)"))
        .expect("an optional field set to None");
    assert_eq!(cleared, json!({"reaction_ms": 250, "peek": "Jiggle"}));
    let named = registry
        .override_from_ron("BotBrain", &prefab, &value("BotBrain(peek: Hold)"))
        .expect("the struct name is accepted");
    assert_eq!(named["peek"], "Hold");
    let unchanged = registry
        .override_from_ron("BotBrain", &prefab, &value("()"))
        .expect("an empty override");
    assert_eq!(unchanged, prefab);
}

#[test]
fn nested_values_are_replaced_whole() {
    let world = world();
    let registry = world.registry();
    let prefab = registry
        .component_from_ron(
            "Hitboxes",
            &slice("prefabs/bot.ron", PREFAB, "components.Hitboxes"),
        )
        .expect("prefab value");
    let bigger = registry
        .override_from_ron(
            "Hitboxes",
            &prefab,
            &value("(head: (radius: 0.2, offset: (0, 1.7, 0)))"),
        )
        .expect("override");
    assert_eq!(
        bigger["head"],
        json!({"radius": 0.2, "offset": [0.0, 1.7, 0.0]})
    );
    assert_eq!(bigger["body"], prefab["body"], "untouched");
    let partial_head = registry
        .override_from_ron("Hitboxes", &prefab, &value("(head: (radius: 0.2))"))
        .expect_err("a nested value must be complete");
    assert_eq!(partial_head.field.as_deref(), Some("head.offset"));
    assert_eq!(partial_head.expected.as_deref(), Some("field `offset`"));
}

#[test]
fn serde_names_are_the_component_names() {
    let world = world();
    let registry = world.registry();
    let current = registry
        .component_from_ron("Tuning", &value("Tuning(reactionMs: 300, peek: Wide)"))
        .expect("value");
    assert_eq!(current, json!({"reactionMs": 300, "peek": "Wide"}));
    let overridden = registry
        .override_from_ron("Tuning", &current, &value("Tuning(reactionMs: 180)"))
        .expect("override");
    assert_eq!(overridden, json!({"reactionMs": 180, "peek": "Wide"}));
    let rust_name = registry
        .override_from_ron("Tuning", &current, &value("(reaction_ms: 180)"))
        .expect_err("the Rust name is not the serde name");
    assert_eq!(
        rust_name.expected.as_deref(),
        Some("one of `peek`, `reactionMs`")
    );
    let skipped = registry
        .override_from_ron("Tuning", &current, &value("(scratch: 1)"))
        .expect_err("skipped fields are not overridable");
    assert_eq!(skipped.field.as_deref(), Some("scratch"));
}

#[test]
fn override_errors_point_into_the_file() {
    let world = world();
    let registry = world.registry();
    let prefab = registry
        .component_from_ron("BotBrain", &value("(reaction_ms: 250, peek: Jiggle)"))
        .expect("prefab value");
    let text = "Scene(\n    entities: [\n        (name: \"bot_1\",\n         overrides: { \"BotBrain\": (reacton_ms: 220, peek: Wide) }),\n    ],\n)\n";
    let source = slice("scenes/range_a.ron", text, "entities[0].overrides.BotBrain");
    let typo = registry
        .override_from_ron("BotBrain", &prefab, &source)
        .expect_err("unknown field");
    assert_eq!(typo.file.as_deref(), Some("scenes/range_a.ron"));
    assert_eq!((typo.line, typo.column), (Some(4), Some(36)));
    assert_eq!(
        typo.field.as_deref(),
        Some("entities[0].overrides.BotBrain.reacton_ms")
    );
    assert_eq!(
        typo.expected.as_deref(),
        Some("one of `aim_error_deg`, `peek`, `reaction_ms`")
    );
    assert!(
        typo.message.ends_with("did you mean `reaction_ms`?"),
        "{}",
        typo.message
    );
    let wrong_type = registry
        .override_from_ron(
            "BotBrain",
            &prefab,
            &value("(\n  peek: Wide,\n  reaction_ms: -5,\n)"),
        )
        .expect_err("negative reaction time");
    // RON points at the digits after the sign.
    assert_eq!((wrong_type.line, wrong_type.column), (Some(3), Some(17)));
    assert_eq!(wrong_type.field.as_deref(), Some("reaction_ms"));
    let unknown = registry
        .override_from_ron("BotBrian", &prefab, &source)
        .expect_err("unknown component");
    assert!(
        unknown.message.contains("did you mean `BotBrain`?"),
        "{}",
        unknown.message
    );
    assert!(
        unknown
            .expected
            .as_deref()
            .is_some_and(|e| e.contains("`BotBrain`")),
        "{unknown:?}"
    );
    assert_eq!(unknown.line, Some(4));
}

#[test]
fn other_components_are_overridden_as_a_whole_value() {
    let world = world();
    let registry = world.registry();
    for name in ["SpawnPoint", "Armor", "Team", "Tags", "Name"] {
        assert_eq!(registry.overrides_fields(name), Ok(false), "{name}");
    }
    assert_eq!(
        registry.component_from_ron("SpawnPoint", &value("()")),
        Ok(Value::Null),
        "the design writes `\"SpawnPoint\": ()`"
    );
    let armor = registry
        .override_from_ron("Armor", &json!(50), &value("Armor(75)"))
        .expect("whole value");
    assert_eq!(armor, json!(75));
    let team = registry
        .override_from_ron("Team", &json!("Red"), &value("Blue"))
        .expect("whole value");
    assert_eq!(team, json!("Blue"));
    let tags = registry
        .override_from_ron("Tags", &json!({"a": 1}), &value(r#"{"b": 2}"#))
        .expect("flattened fields are a whole value");
    assert_eq!(tags, json!({"b": 2}));
    assert_eq!(
        registry.component_from_ron("Name", &value("\"bot_1/weapon\"")),
        Ok(json!("bot_1/weapon"))
    );
}

#[test]
fn transform_overrides_list_fields() {
    let world = world();
    let registry = world.registry();
    assert_eq!(registry.overrides_fields("Transform"), Ok(true));
    let current = serde_json::to_value(Transform::from_translation(ferro_core::math::Vec3::new(
        1.0, 2.0, 3.0,
    )))
    .expect("json");
    let scaled = registry
        .override_from_ron("Transform", &current, &value("(scale: (2, 2, 2))"))
        .expect("override");
    assert_eq!(scaled["translation"], json!([1.0, 2.0, 3.0]));
    assert_eq!(scaled["scale"], json!([2.0, 2.0, 2.0]));
    assert!(
        registry
            .override_from_ron("Transform", &current, &value("(position: (0, 0, 0))"))
            .is_err()
    );
}

#[test]
fn components_that_cannot_be_serialized_still_derive_and_generic_ones_override() {
    fn named<C: Component>() -> &'static str {
        C::NAME
    }
    let cached = Cached { handle: Handle(7) };
    assert_eq!(cached.handle, Handle(7));
    assert_eq!(named::<Cached>(), "Cached");
    let unbounded = Unbounded { value: 1u8 };
    assert_eq!(unbounded.value, 1);
    assert_eq!(named::<Unbounded<u8>>(), "Unbounded");
    let mut world = World::new();
    world.register::<Bounded<u32>>().expect("register");
    let current = json!({"value": 1});
    let overridden = world
        .registry()
        .override_from_ron("Bounded", &current, &value("(value: 2)"))
        .expect("override");
    assert_eq!(overridden, json!({"value": 2}));
}

#[test]
fn override_structure_is_checked() {
    let world = world();
    let registry = world.registry();
    let prefab = registry
        .component_from_ron("BotBrain", &value("(reaction_ms: 250, peek: Jiggle)"))
        .expect("prefab value");
    let twice = registry
        .override_from_ron(
            "BotBrain",
            &prefab,
            &value("(reaction_ms: 1,\n reaction_ms: 2)"),
        )
        .expect_err("a field written twice");
    assert_eq!(
        (twice.line, twice.column),
        (Some(2), Some(2)),
        "the second one"
    );
    assert_eq!(twice.expected.as_deref(), Some("each field at most once"));
    let other_name = registry
        .override_from_ron("BotBrain", &prefab, &value("Health(reaction_ms: 1)"))
        .expect_err("the struct name of another component");
    assert_eq!(other_name.found.as_deref(), Some("`Health`"));
    let syntax = registry
        .override_from_ron("BotBrain", &prefab, &value("(reaction_ms: 1 peek: Wide)"))
        .expect_err("a missing comma");
    assert_eq!((syntax.line, syntax.column), (Some(1), Some(17)));
    let whole = registry
        .override_from_ron(
            "BotBrain",
            &prefab,
            &value("BotBrain(reaction_ms: 99, peek: Hold, aim_error_deg: 3)"),
        )
        .expect("every field listed");
    assert_eq!(
        whole,
        json!({"reaction_ms": 99, "peek": "Hold", "aim_error_deg": 3.0})
    );
}

#[test]
fn mistyped_fields_are_errors_even_without_deny_unknown_fields() {
    let world = world();
    let registry = world.registry();
    let valid = "(speed: 1, mode: Burst(shots: 3), inner: (a: 1), list: [(a: 2)], \
                 map: {\"k\": (a: 3)}, maybe: Some((a: 4)))";
    let current = registry
        .component_from_ron("Loose", &value(valid))
        .expect("every field is declared");
    assert_eq!(current["mode"], json!({"Burst": {"shots": 3}}));
    let fixed = "(speed: 1, mode: Fixed((a: 9)), inner: (a: 1), list: [], map: {}, maybe: None)";
    assert!(registry.component_from_ron("Loose", &value(fixed)).is_ok());
    let cases = [
        (
            "(speed: 1, sped: 2, mode: Auto, inner: (a: 1), list: [], map: {}, maybe: None)",
            "sped",
            12,
        ),
        (
            "(speed: 1, mode: Auto, inner: (a: 1, b: 2), list: [], map: {}, maybe: None)",
            "inner.b",
            38,
        ),
        (
            "(speed: 1, mode: Auto, inner: (a: 1), list: [(a: 1), (a: 1, x: 1)], map: {}, maybe: None)",
            "list[1].x",
            61,
        ),
        (
            "(speed: 1, mode: Auto, inner: (a: 1), list: [], map: {\"k\": (a: 1, z: 1)}, maybe: None)",
            "map.k.z",
            67,
        ),
        (
            "(speed: 1, mode: Burst(shots: 3, shot: 3), inner: (a: 1), list: [], map: {}, maybe: None)",
            "mode.Burst.shot",
            34,
        ),
        (
            "(speed: 1, mode: Fixed((a: 1, b: 1)), inner: (a: 1), list: [], map: {}, maybe: None)",
            "mode.Fixed.b",
            31,
        ),
        (
            "(speed: 1, mode: Auto, inner: (a: 1), list: [], map: {}, maybe: (a: 1, c: 1))",
            "maybe.c",
            72,
        ),
    ];
    for (text, field, column) in cases {
        let err = registry
            .component_from_ron("Loose", &value(text))
            .expect_err(field);
        assert_eq!(err.field.as_deref(), Some(field), "{text}");
        assert_eq!((err.line, err.column), (Some(1), Some(column)), "{field}");
    }
    let err = registry
        .component_from_ron(
            "Loose",
            &value(
                "(speed: 1, sped: 2, mode: Auto, inner: (a: 1), list: [], map: {}, maybe: None)",
            ),
        )
        .expect_err("typo");
    assert_eq!(
        err.message,
        "`Loose` has no field `sped`; available: `inner`, `list`, `map`, `maybe`, `mode`, \
         `speed`; did you mean `speed`?"
    );
    let nested = registry
        .override_from_ron("Loose", &current, &value("(inner: (a: 1, aa: 2))"))
        .expect_err("a typo inside an overridden field");
    assert_eq!(nested.field.as_deref(), Some("inner.aa"));
}

#[test]
fn asset_paths_are_found_in_any_component_value() {
    let world = world();
    let registry = world.registry();
    let visual = registry
        .component_from_ron(
            "Visual",
            &value(
                r#"(mesh: File("models/bot.glb#mesh0"), material: "materials/a.ron", decal: None,
                    layers: [(texture: "t/a.ktx2", scale: 1), (texture: "t/b.ktx2", scale: 2)],
                    sounds: {"step": "sounds/step.ron"}, label: "not/an/asset.txt")"#,
            ),
        )
        .expect("value");
    let found: Vec<(String, String)> = registry
        .asset_paths("Visual", &visual)
        .expect("registered")
        .into_iter()
        .map(|(path, asset)| (path, asset.to_string()))
        .collect();
    let expected = [
        ("layers[0].texture", "t/a.ktx2"),
        ("layers[1].texture", "t/b.ktx2"),
        ("material", "materials/a.ron"),
        ("mesh.File", "models/bot.glb#mesh0"),
        ("sounds.step", "sounds/step.ron"),
    ]
    .map(|(path, asset)| (path.to_owned(), asset.to_owned()));
    assert_eq!(found, expected);
    let mesh = registry
        .component_from_ron(
            "MeshRenderer",
            &slice("prefabs/bot.ron", PREFAB, "components.MeshRenderer"),
        )
        .expect("value");
    let paths: Vec<String> = registry
        .asset_paths("MeshRenderer", &mesh)
        .expect("registered")
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert_eq!(paths, ["material", "mesh"]);
    assert!(
        registry
            .asset_paths("Health", &json!({"max": 1}))
            .expect("registered")
            .is_empty()
    );
    assert!(registry.asset_paths("Nope", &json!({})).is_err());
}

/// A resource that names files, like a scene's environment.
#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Sky {
    hdri: Option<AssetPath>,
    probes: Option<AssetPath>,
    layers: Vec<AssetPath>,
    intensity: f32,
}

#[test]
fn asset_paths_are_found_in_resource_values() {
    let mut world = World::new();
    world.register_resource::<Sky>().expect("register");
    let registry = world.registry();
    let sky = Sky {
        hdri: Some(AssetPath::parse("hdri/noon.ktx2").expect("path")),
        probes: Some(AssetPath::parse("baked/range_a.probes").expect("path")),
        layers: vec![AssetPath::parse("textures/clouds.ktx2").expect("path")],
        intensity: 1.0,
    };
    let found: Vec<(String, String)> = registry
        .resource_asset_paths("Sky", &serde_json::to_value(&sky).expect("json"))
        .expect("registered")
        .into_iter()
        .map(|(path, asset)| (path, asset.to_string()))
        .collect();
    let expected = [
        ("hdri", "hdri/noon.ktx2"),
        ("layers[0]", "textures/clouds.ktx2"),
        ("probes", "baked/range_a.probes"),
    ]
    .map(|(path, asset)| (path.to_owned(), asset.to_owned()));
    assert_eq!(found, expected);
    let none = json!({"hdri": null, "probes": null, "layers": [], "intensity": 1.0});
    assert!(
        registry
            .resource_asset_paths("Sky", &none)
            .expect("registered")
            .is_empty()
    );
    let unknown = registry
        .resource_asset_paths("Skye", &json!({}))
        .expect_err("not registered");
    assert_eq!(
        unknown.to_string(),
        "unknown resource `Skye`; registered: `Sky`"
    );
    assert!(
        registry.asset_paths("Sky", &none).is_err(),
        "a resource is not a component"
    );
}
