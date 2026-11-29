//! End-to-end tests of scene files on the command line (ADR-0097, ADR-0099) and the definition
//! of done of M2: the trainer's range loads, its state dumps to JSON (`ferro inspect --out`)
//! and reloads identical (`ferro sim --from`), with the same per-tick hashes as running
//! directly.

mod common;

use std::fs;
use std::path::Path;

use common::{
    arg, code, copy_dir, diagnostic_lines, failure, ferro, stderr, stdout, success, temp_dir,
    trainer_content, write,
};
use serde_json::Value;

/// The state hash of the range after 1000 ticks, on every platform (the same constant as the
/// trainer's own test, `games/angle_trainer/tests/round_trip.rs`).
const RANGE_A_HASH_1000: &str = "beb807d9cf83e1ca";

fn lines(file: &Path) -> Vec<String> {
    fs::read_to_string(file)
        .expect("the run file exists")
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The `tick` of a JSON line.
fn tick_of(line: &str) -> u64 {
    let value: Value = serde_json::from_str(line).expect("a JSON line");
    value["tick"].as_u64().expect("a tick")
}

#[test]
fn a_scene_file_runs_with_its_own_seed_unless_one_is_given() {
    let dir = temp_dir("ferro_scene_files", "seed");
    let data = success(
        "sim",
        &["scenes/range_a.ron", "--ticks", "1000", "--out", arg(&dir)],
    );
    assert_eq!(data["scene"], "scenes/range_a.ron");
    assert_eq!(data["seed"], 42, "the scene's seed");
    assert_eq!(data["first_tick"], 0);
    assert_eq!(data["ticks"], 1000);
    assert_eq!(data["entities"], 8);
    assert_eq!(data["final_hash"], RANGE_A_HASH_1000);
    let run: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("run.json")).expect("run.json"))
            .expect("JSON");
    assert_eq!(run["scene"], "scenes/range_a.ron");

    let other = success(
        "sim",
        &[
            "scenes/range_a.ron",
            "--ticks",
            "10",
            "--seed",
            "7",
            "--out",
            arg(&dir),
        ],
    );
    assert_eq!(other["seed"], 7, "--seed wins");

    // A path of the file system inside the content folder names the same scene.
    let file = trainer_content().join("scenes").join("range_a.ron");
    let same = success("sim", &[arg(&file), "--ticks", "1000", "--out", arg(&dir)]);
    assert_eq!(same["scene"], "scenes/range_a.ron");
    assert_eq!(same["final_hash"], RANGE_A_HASH_1000);
}

#[test]
fn inspect_then_sim_from_reloads_the_state_identical() {
    let dir = temp_dir("ferro_scene_files", "round_trip");
    let direct = dir.join("direct");
    let resumed = dir.join("resumed");
    let mid = dir.join("mid.json");
    let every = ["--hash-every", "1"];

    // Directly: ticks 0..=999.
    let mut args = vec![
        "scenes/range_a.ron",
        "--ticks",
        "1000",
        "--out",
        arg(&direct),
    ];
    args.extend_from_slice(&every);
    let first = success("sim", &args);
    assert_eq!(first["final_hash"], RANGE_A_HASH_1000);

    // The state at tick 499 to a file, then ticks 500..=999 from it.
    let inspected = success(
        "inspect",
        &["scenes/range_a.ron", "--tick", "499", "--out", arg(&mid)],
    );
    assert_eq!(
        (inspected["tick"].as_u64(), inspected["next_tick"].as_u64()),
        (Some(499), Some(500))
    );
    assert!(
        inspected.get("snapshot").is_none(),
        "the snapshot is in the file"
    );
    let mut args = vec![
        "scenes/range_a.ron",
        "--from",
        arg(&mid),
        "--ticks",
        "500",
        "--out",
        arg(&resumed),
    ];
    args.extend_from_slice(&every);
    let second = success("sim", &args);
    assert_eq!(second["first_tick"], 500);
    assert_eq!(second["seed"], 42, "the seed of the snapshot");
    assert_eq!(second["final_hash"], RANGE_A_HASH_1000);

    // The same final state, byte for byte, and the same hash and events at every tick.
    assert_eq!(
        fs::read(direct.join("snapshot.json")).expect("direct snapshot"),
        fs::read(resumed.join("snapshot.json")).expect("resumed snapshot"),
    );
    let direct_hashes = lines(&direct.join("hashes.jsonl"));
    assert_eq!(direct_hashes.len(), 1000);
    assert_eq!(lines(&resumed.join("hashes.jsonl")), direct_hashes[500..]);
    let late_events: Vec<String> = lines(&direct.join("events.jsonl"))
        .into_iter()
        .filter(|line| tick_of(line) >= 500)
        .collect();
    assert_eq!(lines(&resumed.join("events.jsonl")), late_events);

    // `inspect --tick 999` writes what the run left in snapshot.json.
    let last = dir.join("last.json");
    success(
        "inspect",
        &["scenes/range_a.ron", "--tick", "999", "--out", arg(&last)],
    );
    assert_eq!(
        fs::read(&last).expect("inspected"),
        fs::read(direct.join("snapshot.json")).expect("direct snapshot")
    );

    // Restoring and running no tick gives back the file itself.
    let zero = dir.join("zero");
    let restored = success(
        "sim",
        &[
            "scenes/range_a.ron",
            "--from",
            arg(&mid),
            "--ticks",
            "0",
            "--out",
            arg(&zero),
        ],
    );
    assert_eq!(restored["final_hash"], inspected["hash"]);
    assert_eq!(
        fs::read(zero.join("snapshot.json")).expect("restored"),
        fs::read(&mid).expect("inspected")
    );

    // `ferro diff` agrees.
    let same = success(
        "diff",
        &[
            arg(&direct.join("snapshot.json")),
            arg(&resumed.join("snapshot.json")),
        ],
    );
    assert_eq!(
        (same["identical"].as_bool(), same["count"].as_u64()),
        (Some(true), Some(0))
    );
}

#[test]
fn loading_the_same_file_twice_gives_the_same_state() {
    let first = success("inspect", &["scenes/range_a.ron"]);
    let second = success("inspect", &["scenes/range_a.ron"]);
    assert_eq!(first["hash"], second["hash"]);
    assert_eq!(first["snapshot"], second["snapshot"]);
    assert_eq!(first["tick"], Value::Null, "right after loading");
    assert_eq!(first["next_tick"], 0);
}

#[test]
fn set_changes_fields_after_loading_and_after_restoring() {
    let dir = temp_dir("ferro_scene_files", "set");
    let data = success(
        "inspect",
        &[
            "scenes/range_a.ron",
            "--entity",
            "bot_1",
            "--set",
            "bot_1:BotBrain.peek=Hold",
            "--set",
            "Health.max=200",
            "--set",
            "Environment.sun.intensity=3",
        ],
    );
    let bot = &data["entity"]["components"];
    assert_eq!(bot["BotBrain"]["peek"], "Hold", "a bare word is a string");
    assert_eq!(bot["Health"]["max"], 200, "every entity with Health");
    let world = success(
        "inspect",
        &["scenes/range_a.ron", "--set", "Environment.sun.intensity=3"],
    );
    assert_eq!(
        world["snapshot"]["resources"]["Environment"]["sun"]["intensity"],
        3.0
    );

    // A changed field changes the simulation, also when resuming.
    let mid = dir.join("mid.json");
    success(
        "inspect",
        &["scenes/range_a.ron", "--tick", "99", "--out", arg(&mid)],
    );
    let plain = success(
        "sim",
        &[
            "scenes/range_a.ron",
            "--from",
            arg(&mid),
            "--ticks",
            "100",
            "--out",
            arg(&dir),
        ],
    );
    let held = success(
        "sim",
        &[
            "scenes/range_a.ron",
            "--from",
            arg(&mid),
            "--ticks",
            "100",
            "--set",
            "bot_1:BotBrain.peek=Hold",
            "--out",
            arg(&dir),
        ],
    );
    assert_ne!(plain["final_hash"], held["final_hash"]);

    for (set, expected) in [
        (
            "bot_1:BotBrain.peak=Hold",
            "--set `bot_1:BotBrain.peak=Hold`: `BotBrain` has no field `peak`; available: \
             `peek`, `reaction_ms`; did you mean `peek`?",
        ),
        (
            "bot_9:Health.max=1",
            "--set `bot_9:Health.max=1`: no entity is called `bot_9`; did you mean `bot_1`? \
             entities: floor, bot_1, bot_1/body, bot_1/head, bot_1/weapon, player_spawn, \
             cam_player_start, cam_overview",
        ),
    ] {
        let error = failure(1, &["inspect", "scenes/range_a.ron", "--set", set]);
        assert_eq!(error["kind"], "usage");
        assert_eq!(error["message"], expected);
    }
}

#[test]
fn a_broken_scene_is_a_validation_error_with_every_diagnostic() {
    let content =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/angle_trainer/tests/data/broken");
    let error = failure(
        1,
        &[
            "sim",
            "scenes/broken.ron",
            "--ticks",
            "1",
            "--content",
            arg(&content),
        ],
    );
    assert_eq!(error["kind"], "validation");
    assert_eq!(
        error["message"],
        "cannot load the scene `scenes/broken.ron`: 5 errors"
    );
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(lines.len(), 5, "{lines:#?}");
    assert!(lines[0].starts_with("prefabs/loop_b.ron:2:36: error: prefab cycle"));
    assert!(lines[1].starts_with("scenes/broken.ron:5:24: error: unknown component `BotBrian`"));

    // Human output: the diagnostics, then the error, on stderr.
    let out = ferro(&["inspect", "scenes/broken.ron", "--content", arg(&content)]);
    assert_eq!(code(&out), Some(1));
    assert!(stdout(&out).is_empty());
    let text = stderr(&out);
    let printed: Vec<&str> = text.lines().collect();
    assert_eq!(printed.len(), 6, "{text}");
    assert!(
        printed[2].starts_with("scenes/broken.ron:6:54: error: `BotBrain` has no field `peak`")
    );
    assert_eq!(
        printed[5],
        "error: cannot load the scene `scenes/broken.ron`: 5 errors"
    );
}

#[test]
fn snapshots_from_other_scenes_or_broken_files_are_rejected() {
    let dir = temp_dir("ferro_scene_files", "bad_snapshots");
    let arena = dir.join("arena.json");
    success(
        "inspect",
        &["builtin:arena", "--tick", "3", "--out", arg(&arena)],
    );
    let error = failure(
        1,
        &[
            "sim",
            "scenes/range_a.ron",
            "--from",
            arg(&arena),
            "--ticks",
            "1",
        ],
    );
    assert_eq!(error["kind"], "validation");
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines[0].contains("arena.json: error: the snapshot has no `LookSettings` resource"),
        "a scene written in code has no input, the trainer's app reads the look settings at \
         every tick (ADR-0140): {lines:?}"
    );
    // With them, the arena's entities still do not fit the trainer's types.
    let mut snapshot: Value =
        serde_json::from_str(&fs::read_to_string(&arena).expect("arena.json")).expect("JSON");
    snapshot["resources"]["LookSettings"] = serde_json::json!({"sensitivity": 0.028});
    write(
        &dir,
        "arena_look.json",
        serde_json::to_string_pretty(&snapshot).expect("JSON"),
    );
    let error = failure(
        1,
        &[
            "sim",
            "scenes/range_a.ron",
            "--from",
            arg(&dir.join("arena_look.json")),
            "--ticks",
            "1",
        ],
    );
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines[0].contains("arena_look.json: error: entity 0v0"),
        "the arena's entities do not fit the trainer's types: {lines:?}"
    );

    let broken = dir.join("broken.json");
    write(&dir, "broken.json", "{\"allocator\": ");
    let error = failure(
        1,
        &[
            "sim",
            "scenes/range_a.ron",
            "--from",
            arg(&broken),
            "--ticks",
            "1",
        ],
    );
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(lines[0].contains("broken.json:1:"), "{lines:?}");

    let error = failure(
        1,
        &[
            "sim",
            "scenes/range_a.ron",
            "--from",
            "no/such.json",
            "--ticks",
            "1",
        ],
    );
    assert_eq!(error["kind"], "not_found");
    let error = failure(
        1,
        &[
            "sim",
            "scenes/range_a.ron",
            "--from",
            arg(&arena),
            "--seed",
            "1",
            "--ticks",
            "1",
        ],
    );
    assert_eq!(error["kind"], "usage", "the seed comes from the snapshot");
}

#[test]
fn another_content_folder_and_unknown_games() {
    let dir = temp_dir("ferro_scene_files", "content");
    copy_dir(&trainer_content(), &dir);
    write(
        &dir,
        "scenes/small.ron",
        "Scene(seed: 5, entities: [(name: \"spawn\", components: { \"SpawnPoint\": () })])",
    );
    let data = success(
        "sim",
        &[
            "scenes/small.ron",
            "--ticks",
            "3",
            "--content",
            arg(&dir),
            "--out",
            arg(&dir.join("out")),
        ],
    );
    assert_eq!(
        (data["seed"].as_u64(), data["entities"].as_u64()),
        (Some(5), Some(1))
    );
    let error = failure(1, &["sim", "scenes/small.ron", "--ticks", "3"]);
    assert_eq!(
        error["kind"], "not_found",
        "not in the trainer's own folder"
    );
    let error = failure(
        1,
        &["sim", "builtin:arena", "--ticks", "1", "--game", "angle"],
    );
    assert_eq!(error["kind"], "usage");
}

/// The hash of the WSL run must match the Windows run: both run this test (M2 report).
#[test]
fn range_a_has_the_same_final_hash_on_every_platform() {
    let dir = temp_dir("ferro_scene_files", "platform");
    let data = success(
        "sim",
        &["scenes/range_a.ron", "--ticks", "1000", "--out", arg(&dir)],
    );
    eprintln!(
        "ferro sim scenes/range_a.ron --ticks 1000: final hash {} on {}",
        data["final_hash"],
        std::env::consts::OS
    );
    assert_eq!(data["final_hash"], RANGE_A_HASH_1000);
}
