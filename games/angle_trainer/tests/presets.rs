//! The trainer's game files (ADR-0170, ADR-0172): the rifle, the difficulty presets from easy to
//! pro, and the free values of a session file that change single fields of a preset.

use std::fs;
use std::path::Path;

use angle_trainer::{Difficulty, GAME, Peek, Weapon};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_scene::SceneData;

/// The presets, from the easiest.
const PRESETS: [&str; 4] = ["easy", "medium", "hard", "pro"];

fn listing(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A content folder with the trainer's presets and the files `extra`, as `(path, text)`.
fn content(extra: &[(&str, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let trainer = GAME.content_root();
    fs::create_dir_all(dir.path().join("difficulty")).expect("a folder");
    for preset in PRESETS {
        let file = format!("difficulty/{preset}.ron");
        fs::copy(trainer.path().join(&file), dir.path().join(&file)).expect("a copy");
    }
    for (path, text) in extra {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).expect("a folder");
        fs::write(file, text).expect("a file");
    }
    dir
}

fn load(dir: &Path, scene: &str) -> SceneData {
    GAME.load_scene(
        &ContentRoot::new(dir),
        &AssetPath::parse(scene).expect("a valid path"),
    )
    .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)))
}

/// The `Difficulty` of the entity `name` of `scene`.
fn difficulty(scene: &SceneData, name: &str) -> Difficulty {
    let entity = scene.entity(name).unwrap_or_else(|| panic!("no {name}"));
    serde_json::from_value(entity.components["Difficulty"].clone()).expect("a difficulty")
}

/// Every preset, from the easiest, read as a scene instances them.
fn presets() -> Vec<Difficulty> {
    let entities: String = PRESETS
        .iter()
        .map(|p| format!("(name: \"{p}\", prefab: \"difficulty/{p}.ron\"),"))
        .collect();
    let dir = content(&[(
        "scenes/presets.ron",
        format!("Scene(entities: [{entities}])"),
    )]);
    let scene = load(dir.path(), "scenes/presets.ron");
    PRESETS.iter().map(|p| difficulty(&scene, p)).collect()
}

/// The share of the weight of the hardest peeks (wide and jiggle).
fn hard_peeks(preset: &Difficulty) -> f64 {
    let weights = preset.peek_weights;
    let hard = weights.of(Peek::Wide) + weights.of(Peek::Jiggle);
    f64::from(hard) / weights.total() as f64
}

#[test]
fn the_presets_get_harder_from_easy_to_pro() {
    let presets = presets();
    for (name, preset) in PRESETS.iter().zip(&presets) {
        assert!(
            preset.problems().is_empty(),
            "{name}: {:?}",
            preset.problems()
        );
    }
    for (pair, names) in presets.windows(2).zip(PRESETS.windows(2)) {
        let (easier, harder) = (&pair[0], &pair[1]);
        let what = format!("{} -> {}", names[0], names[1]);
        assert!(
            harder.reaction_ms[0] < easier.reaction_ms[0],
            "reaction min, {what}"
        );
        assert!(
            harder.reaction_ms[1] < easier.reaction_ms[1],
            "reaction max, {what}"
        );
        assert!(harder.accuracy > easier.accuracy, "accuracy, {what}");
        assert!(harder.peek_speed > easier.peek_speed, "peek speed, {what}");
        assert!(harder.damage >= easier.damage, "damage, {what}");
        assert!(
            harder.fire_interval_ms < easier.fire_interval_ms,
            "rate of fire, {what}"
        );
        for (field, a, b) in [
            ("peek pause", easier.peek_pause_ms, harder.peek_pause_ms),
            ("cover pause", easier.cover_pause_ms, harder.cover_pause_ms),
        ] {
            assert!(b[0] < a[0] && b[1] < a[1], "{field}, {what}");
        }
        assert!(
            hard_peeks(harder) > hard_peeks(easier),
            "hard peeks, {what}"
        );
    }
    // The pro bot peeks at the running speed of the player (ADR-0041).
    assert_eq!(presets[3].peek_speed, 6.75);
}

#[test]
fn free_values_of_a_session_change_single_fields_of_its_preset() {
    let session = r#"Prefab(
    components: {
        "SessionPlan": (length: Rounds(3), round_delay_ms: 500, round_timeout_ms: 4000),
    },
    children: [
        (name: "difficulty", prefab: "difficulty/hard.ron",
         overrides: { "Difficulty": (accuracy: 0.9, reaction_ms: (150, 180)) }),
    ],
)
"#;
    let dir = content(&[
        ("sessions/drill.ron", session.to_owned()),
        (
            "scenes/drill.ron",
            r#"Scene(entities: [
                (name: "session", prefab: "sessions/drill.ron"),
                (name: "hard", prefab: "difficulty/hard.ron"),
            ])"#
            .to_owned(),
        ),
    ]);
    let scene = load(dir.path(), "scenes/drill.ron");
    let preset = difficulty(&scene, "hard");
    let changed = difficulty(&scene, "session/difficulty");
    assert_eq!(
        changed,
        Difficulty {
            accuracy: 0.9,
            reaction_ms: [150, 180],
            ..preset.clone()
        },
        "only the fields written change"
    );
    assert_ne!(changed.accuracy, preset.accuracy);
    let plan = &scene.entity("session").expect("session").components["SessionPlan"];
    assert_eq!(plan["bot"], "bot_1", "the defaults of the plan");
    assert_eq!(plan["player"], "player");
    assert_eq!(plan["order"], "Fixed");
}

#[test]
fn the_rifle_is_the_vandal_at_128_ticks_per_second() {
    let scene = GAME
        .load_scene(
            &GAME.content_root(),
            &AssetPath::parse("scenes/trainer_map.ron").expect("a valid path"),
        )
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let weapon = scene.entity("player/weapon").expect("the player's rifle");
    let rifle: Weapon =
        serde_json::from_value(weapon.components["Weapon"].clone()).expect("a weapon");
    assert!(rifle.problems().is_empty(), "{:?}", rifle.problems());
    assert_eq!(
        (
            rifle.damage_on("head", 4.0),
            rifle.damage_on("body", 1.0),
            rifle.damage_on("legs", 0.75)
        ),
        (160, 40, 34),
        "the Vandal's damage"
    );
    // 9.75 rounds per second in Valorant: 13 ticks at 128 Hz (9.85 per second).
    assert_eq!(rifle.fire_interval_ticks.get(), 13);
    assert_eq!(
        (rifle.magazine.get(), rifle.reload_ticks),
        (25, 320),
        "2.5 s to reload"
    );
    let bot = scene.entity("bot_1").expect("bot");
    assert_eq!(
        bot.components["Health"]["max"], 150,
        "one headshot kills a bot"
    );
    let player = scene.entity("player").expect("player");
    assert_eq!(player.components["Health"]["max"], 100);
}
