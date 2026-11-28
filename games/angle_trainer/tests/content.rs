//! The trainer's content is valid (what `ferro validate` checks for scenes, prefabs and
//! materials) and its broken examples give the expected diagnostics.

use std::path::Path;

use angle_trainer::GAME;
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_scene::ContentKind;

fn listing(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_content_file_is_valid() {
    let root = GAME.content_root();
    let registry = GAME.registry();
    let listing_of = root
        .list(None, Some("ron"))
        .expect("the content folder is readable");
    assert!(listing_of.skipped.is_empty(), "{:?}", listing_of.skipped);
    let mut checked = Vec::new();
    for file in &listing_of.files {
        let text = root.read_to_string(file).expect("UTF-8 text");
        match ContentKind::detect(file, &text) {
            Some(kind) => {
                let problems = kind.check(&root, &registry, file);
                assert!(problems.is_empty(), "{file}:\n{}", listing(&problems));
                checked.push(format!("{}:{file}", kind.name()));
            }
            // UI screens and input recordings have their own formats, which `ferro validate`
            // checks (`crates/ferro_cli/tests/validate.rs`).
            None => assert!(
                ["style/", "ui/", "recordings/"]
                    .iter()
                    .any(|folder| file.path().starts_with(folder)),
                "{file} is neither a scene, a prefab, a material, a style file, a UI screen nor \
                 a recording"
            ),
        }
    }
    assert_eq!(
        checked,
        [
            "material:materials/bot_red.ron",
            "material:materials/concrete_floor.ron",
            "material:materials/rifle_black.ron",
            "prefab:prefabs/bot.ron",
            "prefab:prefabs/floor_tile.ron",
            "prefab:prefabs/rifle.ron",
            "scene:scenes/range_a.ron"
        ]
    );
}

#[test]
fn range_a_is_the_design_scene_built_from_primitives() {
    let root = GAME.content_root();
    let scene = GAME
        .load_scene(
            &root,
            &AssetPath::parse("scenes/range_a.ron").expect("path"),
        )
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let names: Vec<&str> = scene.entities.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "floor",
            "bot_1",
            "bot_1/body",
            "bot_1/head",
            "bot_1/weapon",
            "player_spawn",
            "cam_player_start",
            "cam_overview"
        ]
    );
    assert_eq!(scene.seed, Some(42));
    let start = scene
        .entity("cam_player_start")
        .expect("the player's camera");
    assert_eq!(
        start.components["Camera"]["primary"],
        serde_json::json!(true),
        "the default camera of shots and of the window (ADR-0110)"
    );
    let bot = scene.entity("bot_1").expect("bot");
    assert_eq!(
        bot.components["BotBrain"],
        serde_json::json!({"reaction_ms": 220, "peek": "Wide"})
    );
    let head = scene.entity("bot_1/head").expect("head");
    assert!(
        head.world
            .translation
            .abs_diff_eq(ferro_core::math::Vec3::new(8.0, 1.62, 4.0), 1e-5),
        "the head is at the design's head height: {}",
        head.world.translation
    );
    assert_eq!(scene.materials.len(), 3);
    // Every file in content/ is used by the range, except what the window runner reads (the UI
    // screens) and the recordings of sessions.
    let used: Vec<String> = scene.dependencies.keys().map(ToString::to_string).collect();
    let all: Vec<String> = root
        .list(None, None)
        .expect("listing")
        .files
        .iter()
        .map(ToString::to_string)
        .filter(|file| !file.starts_with("ui/") && !file.starts_with("recordings/"))
        .collect();
    assert_eq!(used, all);
}

#[test]
fn the_broken_examples_give_the_expected_diagnostics() {
    let root = ContentRoot::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/broken"));
    let error = GAME
        .load_scene(&root, &AssetPath::parse("scenes/broken.ron").expect("path"))
        .expect_err("broken");
    let lines: Vec<String> = error.diagnostics.iter().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        [
            "prefabs/loop_b.ron:2:36: error: prefab cycle: prefabs/loop_a.ron -> \
             prefabs/loop_b.ron -> prefabs/loop_a.ron (field `children[0].prefab`, expected a \
             prefab that does not contain itself, found prefabs/loop_a.ron -> \
             prefabs/loop_b.ron -> prefabs/loop_a.ron)",
            // The trainer's components and those of the engine's subsystems (ADR-0140).
            "scenes/broken.ron:5:24: error: unknown component `BotBrian`; did you mean \
             `BotBrain`? (field `entities[0].components.BotBrian`, expected one of \
             `AudioEmitter`, `AudioListener`, `BodyVelocity`, `BotBrain`, `Camera`, \
             `CharacterController`, `Collider`, `CollisionLayers`, `Health`, `Hitboxes`, \
             `InputControlled`, `MeshRenderer`, `MoveIntent`, `MoveState`, `MovementParams`, \
             `PeekMotion`, `PointLight`, `RigidBody`, `SpawnPoint`, `SpotLight`, \
             `TickStartView`, `ViewAngles`, found `BotBrian`)",
            "scenes/broken.ron:6:54: error: `BotBrain` has no field `peak`; available: \
             `peek`, `reaction_ms`; did you mean `peek`? (field \
             `entities[0].overrides.BotBrain.peak`, expected one of `peek`, `reaction_ms`, \
             found `peak`)",
            "scenes/broken.ron:7:33: error: `prefabs/bto.ron` does not exist in the content \
             folder; did you mean `prefabs/bot.ron`? (field `entities[1].prefab`, expected an \
             existing file, e.g. `prefabs/bot.ron`, found nothing)",
            "scenes/broken.ron:8:16: error: entity name `bot_1` is already used at \
             scenes/broken.ron:4:16; entity names must be unique (field `entities[2].name`, \
             expected a name no other entity uses, found `bot_1`)"
        ],
        "{}",
        lines.join("\n")
    );
}
