//! A broken scene reports every problem at once, at exact file, line and column (ADR-0094).

mod common;

use common::{Content, asset, at, listing, world};
use ferro_scene::{Environment, check_prefab, load_material, load_scene};

/// A valid prefab with a child, used by the broken scenes.
const BOT: &str = r#"Prefab(
    components: {
        "BotBrain": (reaction_ms: 250, peek: Jiggle),
        "Health": (max: 150),
    },
    children: [
        (name: "weapon", components: { "MeshRenderer": (primitive: Cube, material: "materials/red.ron") }),
    ],
)
"#;

fn content() -> Content {
    let content = Content::new();
    content
        .file("prefabs/bot.ron", BOT)
        .file("materials/red.ron", "Material(albedo_tint: (1, 0, 0))")
        .file(
            "prefabs/loop_a.ron",
            "Prefab(\n    children: [(name: \"b\", prefab: \"prefabs/loop_b.ron\")],\n)\n",
        )
        .file(
            "prefabs/loop_b.ron",
            "Prefab(\n    children: [(name: \"a\", prefab: \"prefabs/loop_a.ron\")],\n)\n",
        );
    content
}

/// The DoD's broken scene: unknown component, bad override field, missing prefab, duplicate
/// name and a prefab cycle, all reported by one load.
const BROKEN: &str = r#"Scene(
    entities: [
        (name: "bot_1", prefab: "prefabs/bot.ron",
         components: { "BotBrian": () },
         overrides: { "BotBrain": (reaction_ms: 200, peak: Wide) }),
        (name: "bot_2", prefab: "prefabs/bto.ron"),
        (name: "bot_1", prefab: "prefabs/loop_a.ron"),
    ],
)
"#;

#[test]
fn the_broken_scene_reports_every_problem_at_its_position() {
    let content = content();
    content.file("scenes/broken.ron", BROKEN);
    let world = world();
    let error = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/broken.ron"),
    )
    .expect_err("broken");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 5, "{}", listing(diagnostics));
    assert_eq!(error.error_count(), 5);

    let cycle = at(diagnostics, "prefabs/loop_b.ron", 2, 36);
    assert_eq!(
        cycle.message,
        "prefab cycle: prefabs/loop_a.ron -> prefabs/loop_b.ron -> prefabs/loop_a.ron"
    );
    assert_eq!(cycle.field.as_deref(), Some("children[0].prefab"));

    let unknown = at(diagnostics, "scenes/broken.ron", 4, 24);
    assert!(
        unknown
            .message
            .starts_with("unknown component `BotBrian`; did you mean `BotBrain`?"),
        "{}",
        unknown.message
    );
    assert_eq!(
        unknown.field.as_deref(),
        Some("entities[0].components.BotBrian")
    );
    let expected = unknown.expected.as_deref().unwrap_or_default();
    assert!(
        expected.contains("`BotBrain`") && expected.contains("`MeshRenderer`"),
        "{expected}"
    );
    assert!(
        !expected.contains("`Transform`"),
        "reserved names are not offered: {expected}"
    );

    let field = at(diagnostics, "scenes/broken.ron", 5, 54);
    assert_eq!(
        field.field.as_deref(),
        Some("entities[0].overrides.BotBrain.peak")
    );
    assert!(
        field.message.contains("did you mean `peek`?"),
        "{}",
        field.message
    );

    let missing = at(diagnostics, "scenes/broken.ron", 6, 33);
    assert_eq!(
        missing.message,
        "`prefabs/bto.ron` does not exist in the content folder; did you mean `prefabs/bot.ron`?"
    );
    assert_eq!(missing.field.as_deref(), Some("entities[1].prefab"));

    let duplicate = at(diagnostics, "scenes/broken.ron", 7, 16);
    assert_eq!(
        duplicate.message,
        "entity name `bot_1` is already used at scenes/broken.ron:3:16; entity names must be unique"
    );
    assert_eq!(duplicate.field.as_deref(), Some("entities[2].name"));

    // Sorted by file, then line and column.
    let order: Vec<String> = diagnostics
        .iter()
        .map(|d| {
            format!(
                "{}:{}",
                d.file.as_deref().unwrap_or(""),
                d.line.unwrap_or(0)
            )
        })
        .collect();
    assert_eq!(
        order,
        [
            "prefabs/loop_b.ron:2",
            "scenes/broken.ron:4",
            "scenes/broken.ron:5",
            "scenes/broken.ron:6",
            "scenes/broken.ron:7"
        ]
    );
    assert!(
        error
            .to_string()
            .starts_with("cannot load `scenes/broken.ron`: 5 errors; first: ")
    );
}

/// The rules of composition, names, transforms and references, one entity each.
const RULES: &str = r#"Scene(
    entities: [
        (name: "a", prefab: "prefabs/bot.ron", components: { "BotBrain": (reaction_ms: 1, peek: Hold) }),
        (name: "b", overrides: { "Health": (max: 1) }),
        (name: "c", components: { "Transform": () }),
        (name: "d", transform: (rotation: (0, 0, 0, 1), yaw_deg: 90)),
        (name: "e f"),
        (name: "g/h"),
        (name: "i", components: { "MeshRenderer": (mesh: "models/missing.glb#mesh0", primitive: Cube, material: "materials/red.ron") }),
        (name: "j", prefab: "Prefabs/bot.ron"),
        (name: "k", components: { "Health": (max: 1), "Health": (max: 2) }),
        (name: "l", prefab: "prefabs/bot.ron", children: [(name: "weapon")]),
    ],
)
"#;

#[test]
fn composition_name_transform_and_reference_rules() {
    let content = content();
    content.file("scenes/rules.ron", RULES);
    let world = world();
    let error = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/rules.ron"),
    )
    .expect_err("broken");
    let diagnostics = &error.diagnostics;
    let file = "scenes/rules.ron";
    let message = |line, column| at(diagnostics, file, line, column).message.clone();

    assert_eq!(
        message(3, 62),
        "`BotBrain` is already a component of prefab `prefabs/bot.ron` (at prefabs/bot.ron:3:9); \
         change its fields under `overrides`"
    );
    assert_eq!(
        message(4, 34),
        "`overrides` changes `Health`, but the entity has no `Health`; add it under `components`"
    );
    assert_eq!(
        message(5, 35),
        "`Transform` is not written in `components`: it comes from the entity's `transform: \
         (pos: ..., yaw_deg: ...)`"
    );
    let rotation = at(diagnostics, file, 6, 43);
    assert!(
        rotation.message.starts_with("the rotation is given twice"),
        "{}",
        rotation.message
    );
    assert_eq!(
        rotation.field.as_deref(),
        Some("entities[3].transform.rotation")
    );
    assert!(message(7, 16).starts_with("invalid entity name `e f`: character ' '"));
    assert_eq!(
        at(diagnostics, file, 7, 16).field.as_deref(),
        Some("entities[4].name")
    );
    assert!(message(8, 16).starts_with("a name in a file is one segment"));
    let mesh = at(diagnostics, file, 9, 58);
    assert_eq!(
        mesh.message,
        "`models/missing.glb` does not exist in the content folder"
    );
    assert_eq!(
        mesh.field.as_deref(),
        Some("entities[6].components.MeshRenderer.mesh")
    );
    assert!(message(9, 97).contains("has both `mesh` and `primitive`"));
    assert_eq!(
        message(10, 29),
        "`Prefabs/bot.ron` differs in letter case from `prefabs/bot.ron` on disk; content paths \
         are case-sensitive on every platform"
    );
    assert_eq!(message(11, 55), "`Health` is written twice in `components`");
    assert_eq!(
        message(12, 66),
        "child name `weapon` is already used by a child of prefab `prefabs/bot.ron` at \
         prefabs/bot.ron:7:16; sibling names must be unique"
    );
    assert_eq!(diagnostics.len(), 11, "{}", listing(diagnostics));
}

#[test]
fn a_broken_prefab_is_reported_once_and_syntax_errors_stop_the_file() {
    let content = content();
    content
        .file(
            "prefabs/bad.ron",
            "Prefab(components: { \"Health\": (max: \"lots\") })",
        )
        .file(
            "scenes/twice.ron",
            r#"Scene(entities: [(name: "a", prefab: "prefabs/bad.ron"), (name: "b", prefab: "prefabs/bad.ron")])"#,
        )
        .file("scenes/syntax.ron", "Scene(entities: [(name: \"a\" prefab: \"x\")])");
    let world = world();
    let twice = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/twice.ron"),
    )
    .expect_err("bad prefab");
    assert_eq!(
        twice.diagnostics.len(),
        1,
        "{}",
        listing(&twice.diagnostics)
    );
    let value = at(&twice.diagnostics, "prefabs/bad.ron", 1, 38);
    assert_eq!(value.field.as_deref(), Some("components.Health.max"));

    let syntax = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/syntax.ron"),
    )
    .expect_err("syntax");
    assert_eq!(
        syntax.diagnostics.len(),
        1,
        "{}",
        listing(&syntax.diagnostics)
    );
    assert_eq!(syntax.diagnostics[0].line, Some(1));

    let missing = load_scene(&content.root(), world.registry(), &asset("scenes/none.ron"))
        .expect_err("no such scene");
    assert_eq!(
        missing.diagnostics[0].file.as_deref(),
        Some("scenes/none.ron")
    );
}

#[test]
fn prefabs_and_materials_check_on_their_own() {
    let content = content();
    content
        .file(
            "prefabs/lamp.ron",
            "Prefab(\n    components: {\n        \"MeshRenderer\": (primitive: Sphere, material: \"materials/glow.ron\"),\n    },\n)\n",
        )
        .file(
            "materials/glow.ron",
            "Material(\n    model: Emissive,\n    albedo: \"textures/glow.ktx2\",\n    style: StyleParams(wrap: 2),\n)\n",
        );
    let world = world();
    assert!(check_prefab(&content.root(), world.registry(), &asset("prefabs/bot.ron")).is_empty());
    let cycle = check_prefab(
        &content.root(),
        world.registry(),
        &asset("prefabs/loop_a.ron"),
    );
    assert_eq!(cycle.len(), 1, "{}", listing(&cycle));
    assert_eq!(cycle[0].file.as_deref(), Some("prefabs/loop_b.ron"));

    let lamp = check_prefab(
        &content.root(),
        world.registry(),
        &asset("prefabs/lamp.ron"),
    );
    assert_eq!(lamp.len(), 2, "{}", listing(&lamp));
    let texture = at(&lamp, "materials/glow.ron", 3, 13);
    assert_eq!(texture.field.as_deref(), Some("albedo"));
    let wrap = at(&lamp, "materials/glow.ron", 4, 30);
    assert_eq!(wrap.field.as_deref(), Some("style.wrap"));
    assert_eq!(wrap.expected.as_deref(), Some("a value between 0 and 1"));

    let direct = load_material(&content.root(), &asset("materials/glow.ron")).expect_err("bad");
    assert_eq!(direct.diagnostics.len(), 2);
    let red = load_material(&content.root(), &asset("materials/red.ron")).expect("valid");
    assert_eq!(red.albedo_tint, [1.0, 0.0, 0.0]);
}

/// A typo in the environment, a missing style and an unknown component: one load reports all.
const BAD_ENVIRONMENT: &str = r#"Scene(
    style: "style/defualt.ron",
    environment: Environment(sun: Sun(intensty: 6.0)),
    entities: [
        (name: "bot", components: { "Helth": (max: 1) }),
    ],
)
"#;

#[test]
fn a_bad_environment_does_not_hide_the_other_problems() {
    let content = content();
    content
        .file("style/default.ron", "()")
        .file("scenes/environment.ron", BAD_ENVIRONMENT)
        .file("scenes/no_environment.ron", "Scene(environment: None)")
        .file(
            "scenes/some.ron",
            "Scene(\n    environment: Some(Environment(probes: \"baked/none.probes\")),\n)\n",
        );
    let world = world();
    let load = |file: &str| load_scene(&content.root(), world.registry(), &asset(file));
    let error = load("scenes/environment.ron").expect_err("broken");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 3, "{}", listing(diagnostics));
    let file = "scenes/environment.ron";
    let style = at(diagnostics, file, 2, 12);
    assert!(
        style.message.ends_with("did you mean `style/default.ron`?"),
        "{}",
        style.message
    );
    let sun = at(diagnostics, file, 3, 39);
    assert_eq!(sun.field.as_deref(), Some("environment.sun.intensty"));
    assert!(
        sun.message.contains("did you mean `intensity`?"),
        "{}",
        sun.message
    );
    let component = at(diagnostics, file, 5, 37);
    assert!(
        component
            .message
            .starts_with("unknown component `Helth`; did you mean `Health`?"),
        "{}",
        component.message
    );

    let none = load("scenes/no_environment.ron").expect("`None` is no environment");
    assert_eq!(none.environment, Environment::default());
    // The probes are the output of `ferro bake` (ADR-0192): a scene may name them before they
    // exist (`ferro validate` reports them missing), and they are a dependency either way.
    let some = load("scenes/some.ron").unwrap_or_else(|error| {
        panic!(
            "a missing probe file does not stop the load: {}",
            listing(&error.diagnostics)
        )
    });
    assert_eq!(
        some.environment
            .probes
            .map(|path| path.to_string())
            .as_deref(),
        Some("baked/none.probes")
    );
    assert_eq!(
        some.dependencies.get(&asset("baked/none.probes")),
        Some(&ferro_scene::Dependency::Asset)
    );
    // Without the engine's registrations a written environment is an unknown resource.
    let bare = ferro_ecs::World::new();
    let unregistered = load_scene(&content.root(), bare.registry(), &asset("scenes/some.ron"))
        .expect_err("Environment is not registered");
    let unknown = at(&unregistered.diagnostics, "scenes/some.ron", 2, 23);
    assert!(
        unknown
            .message
            .starts_with("unknown resource `Environment`; registered: "),
        "{}",
        unknown.message
    );
    assert_eq!(unknown.field.as_deref(), Some("environment"));
}

#[test]
fn scene_references_and_full_name_lengths_are_checked() {
    let content = content();
    let long = "a".repeat(64);
    let nested = format!(
        "Scene(\n    style: \"style/missing.ron\",\n    environment: Environment(sky_hdri: \"hdri/none.ktx2\"),\n    entities: [\n        (name: \"{long}\", children: [(name: \"{long}\", children: [(name: \"{long}\", children: [(name: \"{long}\")])])]),\n    ],\n)\n"
    );
    content.file("scenes/refs.ron", &nested);
    let world = world();
    let error = load_scene(&content.root(), world.registry(), &asset("scenes/refs.ron"))
        .expect_err("broken");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 3, "{}", listing(diagnostics));
    let style = at(diagnostics, "scenes/refs.ron", 2, 12);
    assert_eq!(style.field.as_deref(), Some("style"));
    let sky = at(diagnostics, "scenes/refs.ron", 3, 40);
    assert_eq!(sky.field.as_deref(), Some("environment.sky_hdri"));
    let deep = diagnostics
        .iter()
        .find(|d| d.message.starts_with("the full entity name"))
        .unwrap_or_else(|| panic!("{}", listing(diagnostics)));
    assert!(
        deep.message.contains("259 characters, more than 255"),
        "{}",
        deep.message
    );
    assert_eq!(
        deep.field.as_deref(),
        Some("entities[0].children[0].children[0].children[0].name")
    );
}
