//! End-to-end tests of `ferro schema` (design §5, ADR-0099): the list of formats and registered
//! types, and the JSON Schema of each.

mod common;

use common::{code, failure, ferro, stdout, success};
use serde_json::Value;

#[test]
fn without_a_type_every_format_and_registered_type_is_listed() {
    let data = success("schema", &[]);
    assert_eq!(data["game"], "angle_trainer");
    let types: Vec<(String, String)> = data["types"]
        .as_array()
        .expect("types")
        .iter()
        .map(|t| {
            (
                t["name"].as_str().expect("name").to_owned(),
                t["kind"].as_str().expect("kind").to_owned(),
            )
        })
        .collect();
    let formats: Vec<&str> = types
        .iter()
        .filter(|(_, kind)| kind == "format")
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        formats,
        [
            "scene",
            "prefab",
            "material",
            "particles",
            "bindings",
            "input_recording",
            "sound",
            "screen",
            "scenario",
            "asset_meta",
            "collision",
            "import_config",
            "golden_manifest",
            "style",
            "snapshot",
            "probes"
        ]
    );
    for (name, kind) in [
        ("Health", "component"),
        ("BotBrain", "component"),
        ("MeshRenderer", "component"),
        ("Transform", "component"),
        ("Environment", "resource"),
        ("WorldRng", "resource"),
        ("Spawned", "event"),
    ] {
        assert!(
            types.contains(&(name.to_owned(), kind.to_owned())),
            "{name} ({kind}) in {types:?}"
        );
    }

    let out = ferro(&["schema"]);
    assert_eq!(code(&out), Some(0));
    let text = stdout(&out);
    assert!(text.starts_with("formats:\n  scene "), "{text}");
    assert!(
        text.contains("\ncomponents (game angle_trainer):\n"),
        "{text}"
    );
    // The width of the name column follows the longest registered name.
    let bot_brain = text
        .lines()
        .find(|line| line.starts_with("  BotBrain "))
        .unwrap_or_else(|| panic!("BotBrain is listed: {text}"));
    assert!(
        bot_brain
            .trim_start_matches("  BotBrain ")
            .trim_start()
            .starts_with("A bot's behaviour:"),
        "descriptions from the doc comments: {text}"
    );
    // The engine's subsystems are part of every game (ADR-0140).
    for line in [
        "  Collider ",
        "  ViewAngles ",
        "  AudioEmitter ",
        "  PhysicsConfig ",
    ] {
        assert!(text.contains(line), "{line} in {text}");
    }
}

#[test]
fn the_scene_format_and_a_component_have_their_schema() {
    let data = success("schema", &["scene"]);
    assert_eq!(
        (data["name"].as_str(), data["kind"].as_str()),
        (Some("scene"), Some("format"))
    );
    let scene = &data["schema"];
    assert_eq!(scene["title"], "Scene");
    for field in ["seed", "style", "environment", "entities"] {
        assert!(scene["properties"][field].is_object(), "{field}");
    }
    assert!(
        scene.to_string().contains("ferro-asset-path"),
        "references are marked"
    );

    let data = success("schema", &["BotBrain"]);
    assert_eq!(data["kind"], "component");
    let brain = &data["schema"];
    assert_eq!(brain["title"], "BotBrain");
    assert!(brain["properties"]["reaction_ms"].is_object());
    assert!(brain["properties"]["peek"].is_object());

    // Human output: the schema itself, indented.
    let out = ferro(&["schema", "Health"]);
    assert_eq!(code(&out), Some(0));
    let schema: Value = serde_json::from_str(&stdout(&out)).expect("a JSON Schema");
    assert_eq!(schema["required"], serde_json::json!(["max"]));
    assert!(stdout(&out).starts_with("{\n  \""), "indented");

    for name in [
        "snapshot",
        "scenario",
        "sound",
        "screen",
        "bindings",
        "input_recording",
    ] {
        let data = success("schema", &[name]);
        assert!(data["schema"].is_object(), "{name}");
    }

    // The particle effects of the renderer (ADR-0150, ADR-0154) and the effect components.
    let data = success("schema", &["particles"]);
    let particles = &data["schema"];
    assert_eq!(particles["title"], "ParticleEffect");
    assert!(particles["properties"]["emitters"].is_object());
    for (name, field) in [
        ("ParticleEmitter", "effect"),
        ("Decal", "image"),
        ("ShotEffects", "muzzle"),
    ] {
        let data = success("schema", &[name]);
        assert_eq!(data["kind"], "component", "{name}");
        assert!(data["schema"]["properties"][field].is_object(), "{name}");
    }

    // The style of ADR-0105, generated from `ferro_render::Style` (ADR-0204).
    let style = success("schema", &["style"]);
    assert_eq!(style["schema"]["title"], "Style");
    for field in ["exposure_ev", "tonemapper", "bloom", "lut", "vignette"] {
        assert!(style["schema"]["properties"][field].is_object(), "{field}");
    }
}

#[test]
fn the_help_names_every_format() {
    // The help is how a user discovers the formats (design §9): it names each one listed.
    let data = success("schema", &[]);
    let out = ferro(&["schema", "--help"]);
    assert_eq!(code(&out), Some(0));
    let help = stdout(&out);
    let formats = data["types"]
        .as_array()
        .expect("types")
        .iter()
        .filter(|t| t["kind"] == "format");
    for format in formats {
        let name = format["name"].as_str().expect("name");
        assert!(
            help.contains(&format!("`{name}`")),
            "`ferro schema --help` names `{name}`:\n{help}"
        );
    }
}

#[test]
fn an_unknown_type_suggests_the_closest_one() {
    let error = failure(1, &["schema", "Helth"]);
    assert_eq!(error["kind"], "not_found");
    let message = error["message"].as_str().expect("message");
    assert!(
        message.starts_with("unknown type `Helth`; did you mean `Health`? types: scene, prefab"),
        "{message}"
    );
}
