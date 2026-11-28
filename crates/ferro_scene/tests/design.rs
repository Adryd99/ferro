//! The scene, prefab and material texts of design §5 load as they are written there.

mod common;

use common::{Content, asset, world};
use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_scene::{Attachment, ContentKind, Dependency, Environment, Style, load_scene};
use serde_json::json;

/// The scene of design §5, as written there.
const SCENE: &str = r#"// scenes/range_a.ron
Scene(
    seed: 42,
    style: "style/default.ron",
    environment: Environment(
        sky_hdri: "hdri/clear_noon.ktx2",
        sun: Sun(direction: (-0.4, -1.0, -0.3), color: (1.0, 0.96, 0.9), intensity: 6.0),
        probes: "baked/range_a.probes",
    ),
    entities: [
        (name: "floor", prefab: "prefabs/floor_tile.ron",
         transform: (pos: (0, 0, 0), scale: (20, 1, 20))),
        (name: "bot_1", prefab: "prefabs/bot.ron",
         transform: (pos: (8, 0, 4), yaw_deg: 180),
         overrides: { "BotBrain": (reaction_ms: 220, peek: Wide) }),
        (name: "player_spawn", components: { "SpawnPoint": () },
         transform: (pos: (0, 0, -6))),
    ],
)
"#;

/// The prefab of design §5, as written there.
const BOT: &str = r#"// prefabs/bot.ron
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

/// The material of design §5, as written there (used here as the bot's material).
const MATERIAL: &str = r#"// materials/concrete_wall.ron
Material(
    model: StandardPbr,
    albedo: "textures/concrete_a_albedo.ktx2", albedo_tint: (0.92, 0.9, 0.86),
    normal: "textures/concrete_a_normal.ktx2", normal_strength: 0.6,
    orm: "textures/concrete_a_orm.ktx2",   // occlusion, roughness, metallic
    roughness_scale: 1.0, metallic_scale: 0.0,
    style: StyleParams(rim: 0.15, wrap: 0.2, specular_clamp: 0.6, saturation: 0.9),
    uv_scale: (2.0, 2.0),
)
"#;

/// A content folder where every file the design texts reference exists.
fn design_content() -> Content {
    let content = Content::new();
    content
        .file("scenes/range_a.ron", SCENE)
        .file("prefabs/bot.ron", BOT)
        .file(
            "prefabs/floor_tile.ron",
            r#"Prefab(components: { "MeshRenderer": (primitive: Plane, material: "materials/bot_red.ron") })"#,
        )
        .file(
            "prefabs/rifle.ron",
            r#"Prefab(components: { "MeshRenderer": (mesh: "models/rifle.glb#mesh0", material: "materials/bot_red.ron") })"#,
        )
        .file("materials/bot_red.ron", MATERIAL)
        .file("style/default.ron", "()")
        .file("models/bot.glb", "glTF")
        .file("models/rifle.glb", "glTF")
        .file("hdri/clear_noon.ktx2", "KTX")
        .file("baked/range_a.probes", "probes")
        .file("textures/concrete_a_albedo.ktx2", "KTX")
        .file("textures/concrete_a_normal.ktx2", "KTX")
        .file("textures/concrete_a_orm.ktx2", "KTX");
    content
}

#[test]
fn the_design_scene_loads_as_written() {
    let content = design_content();
    let mut world = world();
    let scene = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/range_a.ron"),
    )
    .unwrap_or_else(|error| panic!("{error}:\n{}", common::listing(&error.diagnostics)));
    assert_eq!(scene.seed, Some(42));
    assert_eq!(scene.style, Some(asset("style/default.ron")));
    assert_eq!(
        scene.environment.sky_hdri,
        Some(asset("hdri/clear_noon.ktx2"))
    );
    let names: Vec<&str> = scene.entities.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["floor", "bot_1", "bot_1/weapon", "player_spawn"]);

    let bot = scene.entity("bot_1").expect("bot");
    assert_eq!(
        bot.components["BotBrain"],
        json!({"reaction_ms": 220, "peek": "Wide"}),
        "the override changed both listed fields"
    );
    assert_eq!(
        bot.components["Health"],
        json!({"max": 150, "current": null})
    );
    assert_eq!(
        bot.components["MeshRenderer"],
        json!({"mesh": "models/bot.glb#mesh0", "primitive": null, "material": "materials/bot_red.ron"})
    );
    assert_eq!(bot.components["Hitboxes"]["head"]["radius"], json!(0.14));
    assert_eq!(
        bot.world,
        Transform {
            translation: Vec3::new(8.0, 0.0, 4.0),
            ..Transform::from_yaw_degrees(180.0)
        }
    );
    let weapon = scene.entity("bot_1/weapon").expect("child of the prefab");
    assert_eq!(weapon.parent, Some(1));
    assert_eq!(weapon.local, Transform::IDENTITY);
    assert_eq!(weapon.world.translation, Vec3::new(8.0, 0.0, 4.0));
    let floor = scene.entity("floor").expect("floor");
    assert_eq!(floor.world.scale, Vec3::new(20.0, 1.0, 20.0));
    assert_eq!(
        scene
            .entity("player_spawn")
            .map(|e| &e.components["SpawnPoint"]),
        Some(&json!(null))
    );
    assert_eq!(scene.materials.len(), 1);
    assert_eq!(
        scene.dependencies.get(&asset("models/bot.glb")),
        Some(&Dependency::Asset),
        "the `#mesh0` label is not part of the file"
    );
    assert_eq!(
        scene.dependencies.get(&asset("prefabs/rifle.ron")),
        Some(&Dependency::Prefab)
    );
    assert_eq!(
        scene.dependencies.get(&asset("materials/bot_red.ron")),
        Some(&Dependency::Material)
    );
    assert_eq!(
        scene.dependencies.get(&asset("style/default.ron")),
        Some(&Dependency::Style)
    );
    assert_eq!(scene.dependencies.len(), 13, "{:?}", scene.dependencies);

    let entities = scene.spawn(&mut world).expect("spawn");
    assert_eq!(world.find_by_name("bot_1/weapon"), Some(entities[2]));
    assert_eq!(
        world.get::<Attachment>(entities[2]).map(|a| a.parent),
        Some(entities[1])
    );
    assert_eq!(world.resource::<Environment>().sun.intensity, 6.0);
    assert_eq!(world.resource::<Style>().file, asset("style/default.ron"));
}

#[test]
fn every_design_file_is_detected_and_valid_on_its_own() {
    let content = design_content();
    let world = world();
    for (file, kind) in [
        ("scenes/range_a.ron", ContentKind::Scene),
        ("prefabs/bot.ron", ContentKind::Prefab),
        ("materials/bot_red.ron", ContentKind::Material),
    ] {
        let text = std::fs::read_to_string(content.path().join(file)).expect("read");
        assert_eq!(
            ContentKind::detect(&asset(file), &text),
            Some(kind),
            "{file}"
        );
        let problems = kind.check(&content.root(), world.registry(), &asset(file));
        assert!(
            problems.is_empty(),
            "{file}:\n{}",
            common::listing(&problems)
        );
    }
}
