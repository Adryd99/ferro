//! End-to-end tests of `ferro sim --input` (ADR-0140): a recording replayed in a scene file,
//! from the content folder or from anywhere on disk, for the length of the recording; with
//! `--from` it continues where a snapshot left off; recordings that do not fit the game exit 1
//! with diagnostics.

mod common;

use std::fs;
use std::path::Path;

use common::{arg, failure, ferro, stdout, success, temp_dir, write};
use ferro_core::TickRate;
use ferro_input::{LookSettings, ScriptedInput};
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
/// another hash: the trainer's `bot_peek` creates its random stream, part of `WorldRng`.
const WALK_HASH: &str = "1d8312c3456e6d36";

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
