//! End-to-end tests of `ferro sim --input` (ADR-0140): a recording replayed in a scene file,
//! from the content folder or from anywhere on disk, for the length of the recording; with
//! `--from` it continues where a snapshot of the same replay left off; recordings, snapshots,
//! bindings and sounds that do not fit the game exit 1 with diagnostics.

mod common;

use std::fs;
use std::path::Path;

use common::{arg, failure, ferro, stdout, success, temp_dir, write};
use ferro_core::TickRate;
use ferro_input::{LookSettings, ScriptedInput, Sensitivity};
use serde_json::Value;

/// A floor and a player character that the input controls.
const WALK: &str = r#"Scene(
    seed: 3,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0)),
         components: { "Collider": (shape: Box(half_extents: (50, 0.5, 50))) }),
        (name: "player",
         components: {
             "CharacterController": (),
             "InputControlled": (),
             "ViewAngles": (yaw: 0, pitch: 0),
         }),
    ],
)
"#;

/// The state hash at the end of the walk with the trainer's systems, on every platform. The
/// library test of `ferro_app` (`tests/engine.rs`) runs the same walk without them and has
/// another hash: the trainer's `bot_peek` creates its random stream, part of `WorldRng`. It was
/// `1d8312c3456e6d36` before the `Environment` change of ADR-0113.
const WALK_HASH: &str = "ebb6edd4e40c68a5";

/// The recording of the walk: forward from tick 0, 28 degrees to the left at tick 64, stop at
/// tick 128; 192 ticks.
fn walk_recording() -> String {
    ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
        .axis(0, "MoveForward", 1.0)
        .mouse(64, -1000.0, 0.0)
        .axis(128, "MoveForward", 0.0)
        .length(192)
        .build(&ferro_app::engine::default_bindings())
        .expect("a valid script")
        .to_ron()
        .expect("RON text")
}

/// A content folder with the walk scene and its recording under `recordings/`.
fn walk_content(name: &str) -> std::path::PathBuf {
    let dir = temp_dir("ferro_sim_input", name);
    write(&dir, "scenes/walk.ron", WALK);
    write(&dir, "recordings/walk.input.ron", walk_recording());
    dir
}

fn lines(file: &Path) -> Vec<String> {
    fs::read_to_string(file)
        .expect("the run file exists")
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The translation of `entity` in the `snapshot.json` of the run in `out`.
fn translation(out: &Path, entity: &str) -> Vec<f64> {
    let text = fs::read_to_string(out.join("snapshot.json")).expect("snapshot.json");
    let snapshot: Value = serde_json::from_str(&text).expect("JSON");
    let found = snapshot["entities"]
        .as_array()
        .expect("entities")
        .iter()
        .find(|e| e["name"] == entity)
        .expect("the entity is in the snapshot");
    found["components"]["Transform"]["translation"]
        .as_array()
        .expect("a translation")
        .iter()
        .map(|v| v.as_f64().expect("a number"))
        .collect()
}

#[test]
fn a_recording_in_the_content_folder_drives_the_scene_for_its_length() {
    let content = walk_content("content_path");
    let out = content.join("out");
    let data = success(
        "sim",
        &[
            "scenes/walk.ron",
            "--input",
            "recordings/walk.input.ron",
            "--content",
            arg(&content),
            "--out",
            arg(&out),
        ],
    );
    assert_eq!(data["input"], "recordings/walk.input.ron");
    assert_eq!(data["ticks"], 192, "the length of the recording");
    assert_eq!(data["tick_rate"], 128);
    assert_eq!(data["final_hash"], WALK_HASH);

    // The binary runs exactly the replay of the library.
    let text = fs::read_to_string(content.join("recordings/walk.input.ron")).expect("read");
    let replay = ferro_app::Replay::parse(text, "recordings/walk.input.ron").expect("valid");
    let options = ferro_app::EngineOptions {
        input: ferro_app::EngineInput::Replay(replay),
        ..ferro_app::EngineOptions::default()
    };
    let scene = ferro_core::AssetPath::parse("scenes/walk.ron").expect("a path");
    let root = ferro_core::ContentRoot::new(&content);
    let mut app = angle_trainer::GAME
        .scene_app_with(&root, &scene, None, options)
        .expect("the walk builds")
        .app;
    let run = ferro_app::RunOptions {
        ticks: 192,
        ..ferro_app::RunOptions::default()
    };
    let report = ferro_app::run_headless(&mut app, &run).expect("run");
    let library = report.final_hash.map(|hash| hash.to_string());
    assert_eq!(data["final_hash"].as_str(), library.as_deref());

    let at = translation(&out, "player");
    assert!(
        at[0] < -1.0 && at[2] < -4.0,
        "the player walked and turned: {at:?}"
    );
    let run: Value =
        serde_json::from_str(&fs::read_to_string(out.join("run.json")).expect("run.json"))
            .expect("JSON");
    assert!(
        run["command"]
            .as_array()
            .expect("the command line")
            .iter()
            .any(|a| a == "--input"),
        "{run}"
    );

    // --ticks still decides when given.
    let short = success(
        "sim",
        &[
            "scenes/walk.ron",
            "--input",
            "recordings/walk.input.ron",
            "--ticks",
            "50",
            "--content",
            arg(&content),
            "--out",
            arg(&out),
        ],
    );
    assert_eq!(short["ticks"], 50);
    assert_ne!(short["final_hash"], WALK_HASH);

    // The human summary names the recording.
    let output = ferro(&[
        "sim",
        "scenes/walk.ron",
        "--input",
        "recordings/walk.input.ron",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(
        text.starts_with(
            "scenes/walk.ron: 192 ticks with input recordings/walk.input.ron at 128 Hz, seed 3"
        ),
        "{text}"
    );
    assert!(text.contains(&format!("final hash {WALK_HASH}")), "{text}");
}

#[test]
fn a_recording_anywhere_on_disk_replays_the_same() {
    let content = walk_content("disk_path");
    let elsewhere = temp_dir("ferro_sim_input", "disk_path_recordings");
    write(&elsewhere, "session.input.ron", walk_recording());
    let file = elsewhere.join("session.input.ron");
    let out = content.join("out");
    let data = success(
        "sim",
        &[
            "scenes/walk.ron",
            "--input",
            arg(&file),
            "--content",
            arg(&content),
            "--out",
            arg(&out),
        ],
    );
    assert_eq!(data["final_hash"], WALK_HASH);
    assert_eq!(data["input"], arg(&file).replace('\\', "/"));

    // A path on disk inside the content folder is named by its content path.
    let inside = content.join("recordings").join("walk.input.ron");
    let data = success(
        "sim",
        &[
            "scenes/walk.ron",
            "--input",
            arg(&inside),
            "--content",
            arg(&content),
            "--out",
            arg(&out),
        ],
    );
    assert_eq!(data["input"], "recordings/walk.input.ron");
    assert_eq!(data["final_hash"], WALK_HASH);
}

#[test]
fn a_replay_resumed_from_a_snapshot_continues_with_the_same_hashes() {
    let content = walk_content("from");
    let direct = content.join("direct");
    let first = content.join("first");
    let resumed = content.join("resumed");
    let common = [
        "scenes/walk.ron",
        "--input",
        "recordings/walk.input.ron",
        "--hash-every",
        "1",
        "--content",
    ];
    let run = |out: &Path, extra: &[&str]| {
        let mut line = common.to_vec();
        line.extend_from_slice(&[arg(&content), "--out", arg(out)]);
        line.extend_from_slice(extra);
        success("sim", &line)
    };
    let all = run(&direct, &[]);
    run(&first, &["--ticks", "100"]);
    let snapshot = first.join("snapshot.json");
    let rest = run(&resumed, &["--from", arg(&snapshot)]);
    assert_eq!(rest["first_tick"], 100);
    assert_eq!(rest["ticks"], 92, "to the end of the recording");
    assert_eq!(rest["final_hash"], all["final_hash"]);
    let direct_hashes = lines(&direct.join("hashes.jsonl"));
    assert_eq!(lines(&resumed.join("hashes.jsonl")), direct_hashes[100..]);
}

/// The walk with a view that turns at 0.1 degrees per count instead of the default 0.028.
fn fast_recording() -> String {
    let fast = LookSettings::new(Sensitivity::from_degrees_per_count(0.1).expect("valid"));
    ScriptedInput::new(TickRate::DEFAULT, fast)
        .axis(0, "MoveForward", 1.0)
        .mouse(120, -1000.0, 0.0)
        .length(192)
        .build(&ferro_app::engine::default_bindings())
        .expect("a valid script")
        .to_ron()
        .expect("RON text")
}

/// `scenes/walk.ron --content <content> --out <out>`, then `extra`.
fn walk_args<'a>(content: &'a Path, out: &'a Path, extra: &[&'a str]) -> Vec<&'a str> {
    let mut line = vec![
        "scenes/walk.ron",
        "--content",
        arg(content),
        "--out",
        arg(out),
    ];
    line.extend_from_slice(extra);
    line
}

#[test]
fn a_replay_resumes_only_from_a_snapshot_with_its_look_settings() {
    let content = walk_content("look");
    write(&content, "recordings/fast.input.ron", fast_recording());
    // A run without --input (and `ferro inspect`) writes the default look settings: the
    // recording's view would turn at another speed, and its header decides the replay.
    let plain = content.join("plain");
    success("sim", &walk_args(&content, &plain, &["--ticks", "100"]));
    let snapshot = plain.join("snapshot.json");
    let refused = content.join("refused");
    let replay = ["--input", "recordings/fast.input.ron"];
    let from_plain = ["--from", arg(&snapshot)];
    let line = [
        &["sim"][..],
        &walk_args(&content, &refused, &[&replay[..], &from_plain[..]].concat()),
    ]
    .concat();
    let error = failure(1, &line);
    assert_eq!(error["kind"], "validation");
    let problem = &error["diagnostics"][0];
    assert_eq!(problem["file"], arg(&snapshot));
    assert_eq!(problem["field"], "resources.LookSettings");
    assert!(
        problem["expected"]
            .as_str()
            .is_some_and(|text| text.contains("\"sensitivity\":0.1")),
        "{problem}"
    );
    assert!(
        problem["found"]
            .as_str()
            .is_some_and(|text| text.contains("\"sensitivity\":0.028")),
        "{problem}"
    );
    assert!(!refused.join("run.json").exists(), "nothing ran");

    // From a snapshot of the same replay it continues like the run that never stopped.
    let direct = content.join("direct");
    let all = success("sim", &walk_args(&content, &direct, &replay));
    let first = content.join("first");
    let short = [&replay[..], &["--ticks", "100"][..]].concat();
    success("sim", &walk_args(&content, &first, &short));
    let from = first.join("snapshot.json");
    let resumed = content.join("resumed");
    let from_replay = [&replay[..], &["--from", arg(&from)][..]].concat();
    let rest = success("sim", &walk_args(&content, &resumed, &from_replay));
    assert_eq!(rest["first_tick"], 100);
    assert_eq!(rest["final_hash"], all["final_hash"]);
}

#[test]
fn a_snapshot_without_look_settings_exits_1_naming_the_resource() {
    let content = walk_content("old_snapshot");
    let plain = content.join("plain");
    success(
        "sim",
        &[
            "scenes/walk.ron",
            "--ticks",
            "100",
            "--content",
            arg(&content),
            "--out",
            arg(&plain),
        ],
    );
    // The snapshots of the M2 build (`ferro inspect --out`) have none of the resources of the
    // engine's subsystems: `input_look` would stop the run at its first tick (exit 3).
    let text = fs::read_to_string(plain.join("snapshot.json")).expect("snapshot.json");
    let mut snapshot: Value = serde_json::from_str(&text).expect("JSON");
    let resources = snapshot["resources"].as_object_mut().expect("resources");
    for resource in ["LookSettings", "InputFrame", "PhysicsConfig"] {
        resources.remove(resource);
    }
    let old = content.join("old.json");
    write(
        &content,
        "old.json",
        serde_json::to_string_pretty(&snapshot).expect("JSON"),
    );
    let error = failure(
        1,
        &[
            "sim",
            "scenes/walk.ron",
            "--from",
            arg(&old),
            "--ticks",
            "10",
            "--content",
            arg(&content),
            "--out",
            arg(&content.join("refused")),
        ],
    );
    assert_eq!(error["kind"], "validation");
    let problem = &error["diagnostics"][0];
    assert_eq!(problem["file"], arg(&old));
    assert_eq!(problem["field"], "resources.LookSettings");
    assert!(
        problem["message"]
            .as_str()
            .is_some_and(|message| message.contains("older build")),
        "{problem}"
    );
}

#[test]
fn broken_bindings_or_sounds_exit_1_with_the_diagnostics_of_the_file() {
    // The bindings are read only by a run with input.
    let content = walk_content("broken_bindings");
    write(
        &content,
        "input/bindings.ron",
        "Bindings(\n    actions: [(name: \"Fire\", kind: Trigger)],\n    bindings: [],\n)\n",
    );
    let out = content.join("out");
    let quiet = [
        "scenes/walk.ron",
        "--ticks",
        "5",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ];
    success("sim", &quiet);
    let error = failure(
        1,
        &[
            "sim",
            "scenes/walk.ron",
            "--input",
            "recordings/walk.input.ron",
            "--content",
            arg(&content),
            "--out",
            arg(&out),
        ],
    );
    assert_eq!(error["kind"], "validation");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("its input bindings cannot be loaded")),
        "{error}"
    );
    assert_eq!(error["diagnostics"][0]["file"], "input/bindings.ron");
    assert_eq!(error["diagnostics"][0]["line"], 2);

    // The sounds are loaded by every run.
    let content = walk_content("broken_sounds");
    write(
        &content,
        "sounds/beep.ron",
        "SoundDef(files: [\"sounds/missing.wav\"])\n",
    );
    let error = failure(
        1,
        &[
            "sim",
            "scenes/walk.ron",
            "--ticks",
            "5",
            "--content",
            arg(&content),
            "--out",
            arg(&content.join("out")),
        ],
    );
    assert_eq!(error["kind"], "validation");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("its sounds cannot be loaded")),
        "{error}"
    );
    let problem = error["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .find(|problem| problem["file"] == "sounds/beep.ron")
        .expect("a problem of the sound definition")
        .clone();
    assert_eq!(problem["line"], 1, "{problem}");
}

#[test]
fn a_recording_that_does_not_fit_the_game_exits_1_with_diagnostics() {
    let content = walk_content("unknown_action");
    let sprint = "InputRecording(
    version: 1,
    tick_rate: 128,
    bindings_hash: \"0000000000000000\",
    mouse_motion_action: \"Look\",
    look: (sensitivity: 0.028),
    ticks: 10,
    frames: [
        (tick: 0, axes: {\"MoveForward\": 1.0}),
        (tick: 2, held: [\"Sprint\"], axes: {\"MoveForward\": 1.0}),
    ],
)
";
    write(&content, "recordings/sprint.input.ron", sprint);
    let error = failure(
        1,
        &[
            "sim",
            "scenes/walk.ron",
            "--input",
            "recordings/sprint.input.ron",
            "--content",
            arg(&content),
        ],
    );
    assert_eq!(error["kind"], "validation");
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.contains("the recording `recordings/sprint.input.ron` does not fit"),
        "{message}"
    );
    let problem = error["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .find(|d| d["severity"] == "error")
        .expect("an error")
        .clone();
    assert_eq!(problem["file"], "recordings/sprint.input.ron");
    assert_eq!(problem["line"], 10);
    assert_eq!(problem["field"], "frames[1].held");
    assert!(
        problem["message"]
            .as_str()
            .is_some_and(|m| m.contains("action `Sprint` is not in the bindings")),
        "{problem}"
    );

    // Human output: the diagnostic with its file and line on stderr, exit 1.
    let output = ferro(&[
        "sim",
        "scenes/walk.ron",
        "--input",
        "recordings/sprint.input.ron",
        "--content",
        arg(&content),
    ]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        stderr.contains("recordings/sprint.input.ron:10:"),
        "{stderr}"
    );
}

#[test]
fn unreadable_missing_and_misplaced_recordings_are_user_errors() {
    let content = walk_content("errors");
    write(
        &content,
        "recordings/broken.input.ron",
        "InputRecording(\n    version: 1,\n    tick_rate: 128,\n    ticks: -3,\n)\n",
    );
    let broken = failure(
        1,
        &[
            "sim",
            "scenes/walk.ron",
            "--input",
            "recordings/broken.input.ron",
            "--content",
            arg(&content),
        ],
    );
    assert_eq!(broken["kind"], "validation");
    assert_eq!(
        broken["diagnostics"][0]["file"],
        "recordings/broken.input.ron"
    );
    assert!(broken["diagnostics"][0]["line"].is_u64(), "{broken}");

    let missing = failure(
        1,
        &[
            "sim",
            "scenes/walk.ron",
            "--input",
            "recordings/wlak.input.ron",
            "--content",
            arg(&content),
        ],
    );
    assert_eq!(missing["kind"], "not_found");
    assert!(
        missing["message"]
            .as_str()
            .is_some_and(|m| m.contains("did you mean `recordings/walk.input.ron`?")),
        "{missing}"
    );

    let builtin = failure(
        1,
        &[
            "sim",
            "builtin:arena",
            "--input",
            "recordings/walk.input.ron",
            "--content",
            arg(&content),
        ],
    );
    assert_eq!(builtin["kind"], "usage");
}
