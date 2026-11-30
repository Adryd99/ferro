//! End-to-end tests of `ferro validate` (ADR-0002, ADR-0099): every content format, positions
//! of the problems, warnings for files that are not validated, output and exit codes.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{
    arg, code, copy_dir, diagnostic_lines, failure, ferro, stderr, stdout, success, temp_dir,
    trainer_content, wav, write,
};
use serde_json::Value;

/// Bindings with the actions the trainer's scenarios press (its rifle reloads, ADR-0170; the
/// player of the M8 scenario runs, ADR-0156).
const BINDINGS: &str = r#"Bindings(
    actions: [
        (name: "Fire", kind: Button),
        (name: "Reload", kind: Button),
        (name: "MoveForward", kind: Axis1),
        (name: "Look", kind: Axis2),
    ],
    bindings: [
        (action: "Fire", input: MouseButton(Left)),
        (action: "Reload", input: Key("KeyR")),
        (action: "MoveForward", input: Key("KeyW")),
        (action: "Look", input: MouseMotion),
    ],
)
"#;

const RECORDING: &str = r#"InputRecording(
    version: 1,
    tick_rate: 128,
    bindings_hash: "9ff1a3eb4896cdd5",
    look: (sensitivity: 0.028, invert_y: false, max_pitch: 89.0),
    ticks: 32,
    frames: [
        (tick: 10, presses: [(action: "Fire", at: 0.5)], released: ["Fire"]),
    ],
)
"#;

const SOUND: &str = r#"SoundDef(files: ["sounds/shot.wav"], volume: (0.9, 1.0), spatial: ())
"#;

const PARTICLES: &str = r#"// Sparks of an impact (ADR-0150).
ParticleEffect(emitters: [(spawn: (bursts: [(time: 0.0, count: 8)]), blend: Additive)])
"#;

const SCENARIO: &str = r#"// A bot of the range stands its ground.
Scenario(
    scene: "scenes/range_a.ron",
    seed: 7,
    input: Script([]),
    run_ticks: 60,
    expect: [
        At(tick: 12, entity: "bot_1", check: "Health.max == 150"),
        Event(kind: "Spawned", entity: "bot_1/head", within_ticks: (0, 0)),
        NoErrors,
    ],
)
"#;

/// The trainer's content plus one valid file of every other format.
fn every_format(name: &str) -> PathBuf {
    let dir = temp_dir("ferro_validate", name);
    copy_dir(&trainer_content(), &dir);
    // The session recorded in the window session strafes and jumps: its scenario needs the
    // trainer's own bindings, not the minimal ones these tests write.
    std::fs::remove_file(dir.join("scenarios/window_session.ron"))
        .expect("the scenario of the recorded session");
    write(&dir, "input/bindings.ron", BINDINGS);
    write(&dir, "recordings/fire.input.ron", RECORDING);
    write(&dir, "sounds/shot.ron", SOUND);
    write(&dir, "sounds/shot.wav", wav(&[0, 4000, -4000, 0], 8000));
    write(&dir, "particles/sparks.ron", PARTICLES);
    write(&dir, "ui/hud.ron", ferro_ui::builtin::HUD);
    write(&dir, "scenarios/bot_stands.ron", SCENARIO);
    dir
}

/// `(file, format)` of every checked file.
fn formats(data: &Value) -> Vec<(String, Value)> {
    data["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| {
            (
                f["file"].as_str().expect("file").to_owned(),
                f["format"].clone(),
            )
        })
        .collect()
}

#[test]
fn the_trainer_content_is_valid() {
    let data = success("validate", &[]);
    assert_eq!(data["errors"], 0);
    assert_eq!(data["warnings"], 0, "{data}");
    // Scenes, prefabs and materials, the example scenarios (ADR-0160), the particle effects and
    // the gunshot (ADR-0156), the baked probes of the course (ADR-0192), the style (ADR-0204),
    // the five UI screens and the seven sounds of the game in a window (ADR-0178, ADR-0179), the
    // scenarios of the dead bot and player (ADR-0180) and the session recorded in the window
    // session with its scenario: every file is validated.
    assert_eq!(
        (data["validated"].as_u64(), data["not_validated"].as_u64()),
        (Some(95), Some(0))
    );
    assert!(formats(&data).contains(&("baked/fps_course.probes".to_owned(), "probes".into())));
    assert!(
        formats(&data).contains(&("scenarios/bot_peeks_wide.ron".to_owned(), "scenario".into()))
    );
    assert!(formats(&data).contains(&("style/default.ron".to_owned(), "style".into())));
    assert!(formats(&data).contains(&("ui/start.ron".to_owned(), "screen".into())));
    assert!(formats(&data).contains(&("sounds/bot_shot.ron".to_owned(), "sound".into())));
    let lines = diagnostic_lines(&data["diagnostics"]);
    assert!(lines.is_empty(), "{lines:?}");
    assert!(formats(&data).contains(&("scenes/range_a.ron".to_owned(), "scene".into())));
    assert!(formats(&data).contains(&("ui/hud.ron".to_owned(), "screen".into())));
    // The style reference scene with its eleven materials, and the golden manifest (ADR-0201,
    // ADR-0202).
    assert!(formats(&data).contains(&("golden/golden.ron".to_owned(), "golden_manifest".into())));
    assert!(formats(&data).contains(&("scenes/style_reference.ron".to_owned(), "scene".into())));

    let out = ferro(&["validate"]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(!text.contains(": warning: "), "{text}");
    assert!(
        text.lines()
            .last()
            .is_some_and(|l| l.starts_with("checked 95 files in ")
                && l.ends_with(": 95 validated, 0 not validated; no errors, 0 warnings")),
        "{text}"
    );
}

#[test]
fn every_format_is_validated() {
    let dir = every_format("valid");
    let data = success("validate", &["--content", arg(&dir)]);
    assert_eq!(data["errors"], 0, "{data}");
    let checked = formats(&data);
    let format_of = |file: &str| {
        checked
            .iter()
            .find(|(f, _)| f == file)
            .map(|(_, format)| format.clone())
            .unwrap_or_else(|| panic!("{file} checked: {checked:?}"))
    };
    for (file, format) in [
        ("input/bindings.ron", "bindings"),
        ("recordings/fire.input.ron", "input_recording"),
        ("sounds/shot.ron", "sound"),
        ("ui/hud.ron", "screen"),
        ("scenarios/bot_stands.ron", "scenario"),
        ("particles/sparks.ron", "particles"),
        ("prefabs/bot.ron", "prefab"),
        ("materials/bot_red.ron", "material"),
    ] {
        assert_eq!(format_of(file), format, "{file}");
    }
    assert_eq!(format_of("style/default.ron"), "style");
    assert_eq!(
        data["validated"], 98,
        "the example scenarios but the recorded session's, the trainer's five UI screens, effects, \n         eight sounds, probes and its style included"
    );
}

#[test]
fn the_broken_examples_of_the_trainer_give_every_problem_at_its_position() {
    let broken =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/angle_trainer/tests/data/broken");
    let error = failure(1, &["validate", "--content", arg(&broken)]);
    assert_eq!(error["kind"], "validation");
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(
        lines,
        [
            "prefabs/loop_a.ron:2:36: error: prefab cycle: prefabs/loop_b.ron -> \
             prefabs/loop_a.ron -> prefabs/loop_b.ron (field `children[0].prefab`, expected a \
             prefab that does not contain itself, found prefabs/loop_b.ron -> \
             prefabs/loop_a.ron -> prefabs/loop_b.ron)",
            "prefabs/loop_b.ron:2:36: error: prefab cycle: prefabs/loop_a.ron -> \
             prefabs/loop_b.ron -> prefabs/loop_a.ron (field `children[0].prefab`, expected a \
             prefab that does not contain itself, found prefabs/loop_a.ron -> \
             prefabs/loop_b.ron -> prefabs/loop_a.ron)",
            // The trainer's components (ADR-0170..0174, `Feedback` of ADR-0178, `Fallen` of
            // ADR-0180) and those of the engine's subsystems (ADR-0140, with the collision files
            // of ADR-0130), gameplay (ADR-0121) and content (ADR-0110, ADR-0113, ADR-0154,
            // ADR-0155).
            "scenes/broken.ron:5:24: error: unknown component `BotBrian`; did you mean \
             `BotBrain`? (field `entities[0].components.BotBrian`, expected one of `Angle`, \
             `AudioEmitter`, `AudioListener`, `BodyVelocity`, `BotBrain`, `BotRound`, `Camera`, \
             `CharacterController`, `Collider`, `CollisionFile`, `CollisionLayers`, `Decal`, \
             `Difficulty`, `Eye`, `Fallen`, `Feedback`, `Health`, `Highlight`, `Hitboxes`, \
             `Hitscan`, `InputControlled`, `MeshRenderer`, `MoveIntent`, `MoveState`, `MovementParams`, \
             `ParticleEmitter`, `PeekMotion`, `PointLight`, `PoseHistory`, `RigidBody`, \
             `SessionPlan`, `SessionState`, `SessionStats`, `Settings`, `ShotEffects`, \
             `SpawnPoint`, `SpotLight`, `TickStartView`, `ViewAngles`, `Weapon`, `WeaponState`, \
             found `BotBrian`)",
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
    let message = error["message"].as_str().expect("message");
    assert!(
        message.starts_with("validation failed: 6 errors, 0 warnings (4 files checked in "),
        "{message}"
    );

    // Human output: the diagnostics and the summary on stderr, nothing on stdout.
    let out = ferro(&["validate", "--content", arg(&broken)]);
    assert_eq!(code(&out), Some(1));
    assert!(stdout(&out).is_empty());
    let text = stderr(&out);
    assert!(
        text.contains("\nscenes/broken.ron:5:24: error: unknown component `BotBrian`"),
        "{text}"
    );
    assert!(text.trim_end().ends_with(")"), "{text}");
    assert!(
        text.contains("error: validation failed: 6 errors"),
        "{text}"
    );
}

#[test]
fn problems_of_every_format_point_into_their_files() {
    let dir = every_format("broken");
    write(
        &dir,
        "input/bindings.ron",
        BINDINGS.replace("MouseMotion", "MouseMotoin"),
    );
    write(
        &dir,
        "recordings/fire.input.ron",
        RECORDING.replace("(tick: 10,", "(tick: 40,"),
    );
    write(
        &dir,
        "sounds/shot.ron",
        SOUND.replace("shot.wav", "shoot.wav"),
    );
    write(
        &dir,
        "ui/hud.ron",
        ferro_ui::builtin::HUD.replacen("anchor: TopLeft", "anchor: TopLeftt", 1),
    );
    write(
        &dir,
        "particles/sparks.ron",
        PARTICLES.replace("count: 8", "count: 0"),
    );
    write(
        &dir,
        "particles/puffs.ron",
        "ParticleEffect(emitters: [(spawn: (rate: 2.0), texture: \"textures/puf.png\")])\n",
    );
    write(
        &dir,
        "scenarios/bot_stands.ron",
        SCENARIO
            .replace("entity: \"bot_1\"", "entity: \"bot_2\"")
            .replace("At(tick: 12", "At(tick: 99")
            .replace("Script([])", "Script([(tick: 0, look_at: \"bot_1/head\")])"),
    );
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    let lines = diagnostic_lines(&error["diagnostics"]);
    let find =
        |file: &str| -> Vec<&String> { lines.iter().filter(|l| l.starts_with(file)).collect() };
    let one = |file: &str| -> String {
        let found = find(file);
        assert_eq!(found.len(), 1, "{file}: {lines:#?}");
        found[0].clone()
    };
    let bindings = one("input/bindings.ron:");
    assert!(
        bindings.starts_with("input/bindings.ron:12:33: error: "),
        "{bindings}"
    );
    assert!(bindings.contains("MouseMotoin"), "{bindings}");
    let recording = one("recordings/fire.input.ron:");
    assert!(
        recording.starts_with("recordings/fire.input.ron:8:"),
        "{recording}"
    );
    let sound = one("sounds/shot.ron:");
    assert!(
        sound.starts_with("sounds/shot.ron:1:18: error: "),
        "{sound}"
    );
    assert!(sound.contains("sounds/shoot.wav"), "{sound}");
    let screen = one("ui/hud.ron:");
    assert!(screen.starts_with("ui/hud.ron:6:"), "{screen}");
    assert!(screen.contains("TopLeftt"), "{screen}");
    let sparks = one("particles/sparks.ron:");
    assert!(sparks.starts_with("particles/sparks.ron:2:"), "{sparks}");
    assert!(
        sparks.contains("emitters[0].spawn.bursts[0].count"),
        "{sparks}"
    );
    let puffs = one("particles/puffs.ron:");
    assert!(
        puffs.starts_with("particles/puffs.ron:1:")
            && puffs.contains("`textures/puf.png` does not exist")
            && puffs.contains("emitters[0].texture"),
        "{puffs}"
    );
    let scenario = find("scenarios/bot_stands.ron:");
    assert_eq!(scenario.len(), 3, "{lines:#?}");
    // A script needs an entity to control (ADR-0162); the range has no player.
    assert!(
        scenario[0].starts_with(
            "scenarios/bot_stands.ron:5:12: error: the scene `scenes/range_a.ron` has no \
             controlled entity"
        ),
        "{}",
        scenario[0]
    );
    assert!(
        scenario[1].starts_with("scenarios/bot_stands.ron:8:18: error: tick is outside the run"),
        "{}",
        scenario[1]
    );
    assert!(
        scenario[2].starts_with(
            "scenarios/bot_stands.ron:8:30: error: no entity `bot_2` in the scene \
             `scenes/range_a.ron`; did you mean `bot_1`?"
        ),
        "{}",
        scenario[2]
    );
    // Nothing else: the trainer's style is validated too (ADR-0204), without a warning.
    assert_eq!(lines.len(), 9, "{lines:#?}");
}

#[test]
fn a_scenario_whose_scene_does_not_load_says_so_at_its_scene() {
    let dir = every_format("scenario_scene");
    write(
        &dir,
        "scenarios/bot_stands.ron",
        SCENARIO.replace("scenes/range_a.ron", "scenes/range_b.ron"),
    );
    write(
        &dir,
        "scenarios/broken_scene.ron",
        SCENARIO.replace("scenes/range_a.ron", "scenes/broken.ron"),
    );
    write(
        &dir,
        "scenes/broken.ron",
        "Scene(entities: [(name: \"a\", components: { \"Nope\": () })])",
    );
    let error = failure(1, &["validate", "--content", arg(&dir), "scenarios"]);
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(lines.len(), 2, "{lines:#?}");
    assert!(
        lines[0].starts_with(
            "scenarios/bot_stands.ron:3:12: error: `scenes/range_b.ron` does not exist in the \
             content folder; did you mean `scenes/range_a.ron`?"
        ),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with(
            "scenarios/broken_scene.ron:3:12: error: the scene `scenes/broken.ron` of the \
             scenario does not load (1 error;"
        ),
        "{}",
        lines[1]
    );
}

#[test]
fn given_paths_files_and_folders_are_checked_alone() {
    let dir = every_format("paths");
    write(
        &dir,
        "sounds/other.ron",
        "SoundDef(files: [\"sounds/none.wav\"])",
    );
    write(&dir, "textures/readme.txt", "not RON");
    // One sound file: the problem of the other sound is not reported.
    let data = success(
        "validate",
        &[
            "--content",
            arg(&dir),
            "sounds/shot.ron",
            "prefabs",
            "textures/readme.txt",
        ],
    );
    let checked: Vec<String> = formats(&data).into_iter().map(|(file, _)| file).collect();
    assert_eq!(
        checked,
        [
            "prefabs/block.ron",
            "prefabs/blockout/box.ron",
            "prefabs/blockout/corner.ron",
            "prefabs/blockout/cover_2.ron",
            "prefabs/blockout/floor.ron",
            "prefabs/blockout/wall_1.ron",
            "prefabs/blockout/wall_2.ron",
            "prefabs/blockout/wall_4.ron",
            "prefabs/bot.ron",
            "prefabs/floor_tile.ron",
            "prefabs/player.ron",
            "prefabs/rifle.ron",
            "sounds/shot.ron",
            "textures/readme.txt"
        ]
    );
    assert_eq!(
        (data["validated"].as_u64(), data["not_validated"].as_u64()),
        (Some(13), Some(1))
    );
    let lines = diagnostic_lines(&data["diagnostics"]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("textures/readme.txt: warning: not validated: only RON files"),
        "{}",
        lines[0]
    );
    // A file system path inside the content folder is a content path.
    let scene = dir.join("scenes").join("range_a.ron");
    let data = data_of(&["validate", "--content", arg(&dir), arg(&scene)]);
    assert_eq!(
        formats(&data),
        [("scenes/range_a.ron".to_owned(), "scene".into())]
    );
    // A missing path is an error with a suggestion.
    let error = failure(
        1,
        &["validate", "--content", arg(&dir), "scenes/range_b.ron"],
    );
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(
        lines,
        [
            "scenes/range_b.ron: error: `scenes/range_b.ron` does not exist in the content \
          folder; did you mean `scenes/range_a.ron`? (expected an existing file, e.g. \
          `scenes/range_a.ron`, found nothing)"
        ]
    );
    // The whole folder reports the problem of every sound.
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines.iter().any(|l| l.starts_with("sounds/other.ron:")),
        "{lines:#?}"
    );
}

/// `data` of a successful `ferro <args> --json`.
fn data_of(args: &[&str]) -> Value {
    success(args[0], &args[1..])
}

#[test]
fn files_of_the_content_folders_are_validated_even_with_a_wrong_root() {
    let dir = temp_dir("ferro_validate", "wrong_roots");
    copy_dir(&trainer_content(), &dir);
    write(
        &dir,
        "scenes/typo.ron",
        "Scen(seed: 1, entities: [(name: \"a\")])\n",
    );
    write(&dir, "scenes/empty.ron", "// nothing yet\n");
    write(&dir, "prefabs/p.ron", "Prefb(components: {})\n");
    write(&dir, "materials/typo_mat.ron", "Materal(model: Unlit)\n");
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    let lines = diagnostic_lines(&error["diagnostics"]);
    let errors: Vec<&String> = lines.iter().filter(|l| l.contains(": error: ")).collect();
    assert_eq!(errors.len(), 4, "{lines:#?}");
    for (line, prefix, expected) in [
        (
            errors[0],
            "materials/typo_mat.ron:1:1: error: ",
            "`Material`",
        ),
        (errors[1], "prefabs/p.ron:1:1: error: ", "`Prefab`"),
        (errors[2], "scenes/empty.ron:2:1: error: ", ""),
        (errors[3], "scenes/typo.ron:1:1: error: ", "`Scene`"),
    ] {
        assert!(line.starts_with(prefix), "{line}");
        assert!(line.contains(expected), "{line}");
    }
    // `ferro sim` fails on the same files at the same positions.
    for (scene, error) in [
        ("scenes/typo.ron", errors[3]),
        ("scenes/empty.ron", errors[2]),
    ] {
        let sim = failure(1, &["sim", scene, "--ticks", "1", "--content", arg(&dir)]);
        assert_eq!(
            diagnostic_lines(&sim["diagnostics"]),
            std::slice::from_ref(error)
        );
    }
    // A file outside the folders of the formats with an unknown root is only a warning.
    write(&dir, "notes/todo.ron", "Todo(items: [])\n");
    let data = success("validate", &["--content", arg(&dir), "notes/todo.ron"]);
    assert_eq!(
        (data["errors"].as_u64(), data["warnings"].as_u64()),
        (Some(0), Some(1))
    );
    let lines = diagnostic_lines(&data["diagnostics"]);
    assert!(
        lines[0].starts_with("notes/todo.ron: warning: not validated: ")
            && lines[0].contains("style/"),
        "{lines:?}"
    );
}

#[test]
fn style_files_are_validated_with_the_lut_they_name() {
    let dir = temp_dir("ferro_validate", "styles");
    copy_dir(&trainer_content(), &dir);
    write(
        &dir,
        "style/dusk.ron",
        "// A look with a grading LUT.\nStyle(\n    exposure_ev: -0.5,\n    lut: \"luts/dusk.cube\",\n)\n",
    );
    write(
        &dir,
        "luts/dusk.cube",
        "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
    );
    let data = success("validate", &["--content", arg(&dir), "style/"]);
    assert_eq!(
        formats(&data),
        [
            ("style/default.ron".to_owned(), Value::from("style")),
            ("style/dusk.ron".to_owned(), Value::from("style"))
        ]
    );
    assert_eq!(
        (data["errors"].as_u64(), data["warnings"].as_u64()),
        (Some(0), Some(0))
    );

    write(
        &dir,
        "style/broken.ron",
        "Style(\n    bloom: (intensity: 9.0),\n    vignete: 0.1,\n)\n",
    );
    write(
        &dir,
        "style/no_lut.ron",
        "Style(\n    lut: \"luts/dsuk.cube\",\n)\n",
    );
    write(&dir, "style/bad_lut.ron", "Style(lut: \"luts/bad.cube\")\n");
    write(&dir, "luts/bad.cube", "LUT_3D_SIZE 2\n0 0 0\n");
    let error = failure(1, &["validate", "--content", arg(&dir), "style/"]);
    assert_eq!(error["kind"], "validation");
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(
        lines[0].starts_with("luts/bad.cube:"),
        "the LUT's own problem: {lines:#?}"
    );
    assert!(
        lines[1].starts_with("style/broken.ron:3:5: error: ") && lines[1].contains("vignete"),
        "the first problem of the file, at its position: {lines:#?}"
    );
    assert_eq!(
        lines[2],
        "style/no_lut.ron:2:5: error: the color grading LUT `luts/dsuk.cube` does not exist in \
         the content folder; did you mean `luts/dusk.cube`? (field `lut`, expected an existing \
         file, e.g. `luts/dusk.cube`, found nothing)"
    );
}

#[test]
fn folder_arguments_may_end_with_a_separator_or_be_the_content_folder() {
    let dir = temp_dir("ferro_validate", "folder_args");
    copy_dir(&trainer_content(), &dir);
    let scenes = data_of(&["validate", "--content", arg(&dir), "scenes/", "prefabs\\"]);
    let checked: Vec<String> = formats(&scenes).into_iter().map(|(file, _)| file).collect();
    assert_eq!(
        checked,
        [
            "prefabs/block.ron",
            "prefabs/blockout/box.ron",
            "prefabs/blockout/corner.ron",
            "prefabs/blockout/cover_2.ron",
            "prefabs/blockout/floor.ron",
            "prefabs/blockout/wall_1.ron",
            "prefabs/blockout/wall_2.ron",
            "prefabs/blockout/wall_4.ron",
            "prefabs/bot.ron",
            "prefabs/floor_tile.ron",
            "prefabs/player.ron",
            "prefabs/rifle.ron",
            "scenes/drills/duel.ron",
            "scenes/drills/hold.ron",
            "scenes/drills/jiggle.ron",
            "scenes/drills/shoulder.ron",
            "scenes/drills/wide.ron",
            "scenes/fps_course.ron",
            "scenes/range_a.ron",
            "scenes/style_reference.ron",
            "scenes/trainer_map.ron"
        ]
    );
    // The content folder itself, as a path or as `.` inside it, is every file.
    let all = data_of(&["validate", "--content", arg(&dir)]);
    let itself = data_of(&["validate", "--content", arg(&dir), arg(&dir)]);
    assert_eq!(formats(&itself), formats(&all));
    assert_eq!(
        itself["validated"], 95,
        "with the example scenarios, the five UI screens, the effects, the eight sounds, the \n         recorded session, the probes, the style reference scene with its materials, the golden \n         manifest and the style"
    );
    let out = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(common::with_game(&[
            "validate",
            "--content",
            ".",
            ".",
            "--json",
        ]))
        .current_dir(&dir)
        .output()
        .expect("the ferro binary should start");
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let doc: Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(formats(&doc["data"]), formats(&all));
    // Not a scene: the folder is a usage error for `sim`.
    let error = failure(
        1,
        &["sim", "--ticks", "1", "--content", arg(&dir), arg(&dir)],
    );
    assert_eq!(error["kind"], "usage");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("is the content folder itself")),
        "{error}"
    );
}

#[test]
fn a_missing_content_folder_is_not_found() {
    let error = failure(1, &["validate", "--content", "no/such/content"]);
    assert_eq!(error["kind"], "not_found");
    let error = failure(1, &["validate", "--game", "nope"]);
    assert_eq!(error["kind"], "usage");
    // Whatever other games `ferro new` linked (ADR-0161).
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.starts_with("unknown game `nope`; linked games: ")
            && message.contains("angle_trainer"),
        "{message}"
    );
}
