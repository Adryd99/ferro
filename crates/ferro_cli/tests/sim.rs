//! End-to-end tests of `ferro sim` (ADR-0014): output contract, run files, exit codes and
//! determinism across processes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

/// Runs `ferro <args> --game angle_trainer`: with a second game linked (`ferro new`), `sim`
/// needs `--game` (ADR-0099, ADR-0161).
fn ferro(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(args)
        .args(["--game", "angle_trainer"])
        .output()
        .expect("the ferro binary should start")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("stdout should be UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("stderr should be UTF-8")
}

fn json_stdout(output: &Output) -> Value {
    serde_json::from_str(&stdout(output)).expect("stdout should be exactly one JSON document")
}

/// A fresh output directory under cargo's temporary directory for integration tests.
fn out_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("ferro_sim")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn path(dir: &Path) -> &str {
    dir.to_str().expect("temporary paths are UTF-8")
}

/// Runs `ferro sim <scene> --json --out <dir> <extra...>` and returns the envelope data.
fn sim_json(scene: &str, dir: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["sim", scene, "--json", "--out", path(dir)];
    args.extend_from_slice(extra);
    let out = ferro(&args);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["command"], "sim");
    doc["data"].clone()
}

#[test]
fn json_output_has_the_summary_and_the_run_files_exist() {
    let dir = out_dir("summary");
    let data = sim_json("builtin:arena", &dir, &["--ticks", "200"]);
    assert_eq!(data["scene"], "builtin:arena");
    assert_eq!(data["seed"], 42, "the scene's own seed");
    assert_eq!(data["tick_rate"], 128);
    assert_eq!(data["ticks"], 200);
    assert_eq!(data["errors"], 0);
    assert_eq!(data["out_dir"], path(&dir));
    let hash = data["final_hash"].as_str().expect("final_hash is a string");
    assert_eq!(hash.len(), 16);
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(data["duration_ms"].as_f64().is_some());
    assert!(data["entities"].as_u64().is_some_and(|n| n > 0));
    let files: Vec<&str> = data["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f.as_str().expect("file name"))
        .collect();
    assert_eq!(
        files,
        [
            "events.jsonl",
            "hashes.jsonl",
            "metrics.jsonl",
            "run.json",
            "snapshot.json"
        ]
    );
    for file in files {
        assert!(dir.join(file).is_file(), "{file} should exist");
    }

    let run: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("run.json")).expect("run.json"))
            .expect("run.json is JSON");
    assert_eq!(run["final_hash"], hash);
    assert_eq!(run["completed"], true);
    assert_eq!(
        run["command"],
        serde_json::json!([
            "ferro",
            "sim",
            "builtin:arena",
            "--json",
            "--out",
            path(&dir),
            "--ticks",
            "200",
            "--game",
            "angle_trainer"
        ])
    );
    assert_eq!(run["events"], data["events"]);
}

#[test]
fn json_mode_keeps_stderr_as_json_lines() {
    let dir = out_dir("json_logs");
    let out = ferro(&[
        "sim",
        "builtin:empty",
        "--ticks",
        "3",
        "--json",
        "--out",
        path(&dir),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let logs: Vec<Value> = stderr(&out)
        .lines()
        .map(|line| serde_json::from_str(line).expect("every stderr line is JSON"))
        .collect();
    assert!(
        logs.iter()
            .any(|l| l["fields"]["message"] == "simulation finished"),
        "{logs:?}"
    );
    let data = &json_stdout(&out)["data"];
    assert_eq!(
        (data["entities"].as_u64(), data["events"].as_u64()),
        (Some(0), Some(0))
    );
}

#[test]
fn human_output_is_a_short_summary() {
    let dir = out_dir("human");
    let out = ferro(&["sim", "builtin:arena", "--ticks", "50", "--out", path(&dir)]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.starts_with("builtin:arena: 50 ticks at 128 Hz, seed 42, in "),
        "{text}"
    );
    assert!(text.contains("\nfinal hash "), "{text}");
    assert!(text.contains(" events, 0 errors\n"), "{text}");
    assert_eq!(text.lines().count(), 4, "{text}");
}

#[test]
fn unknown_scenes_are_user_errors_listing_the_builtins() {
    let out = ferro(&["sim", "builtin:nope", "--ticks", "1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout(&out).is_empty());
    assert!(
        stderr(&out)
            .contains("unknown scene `builtin:nope`; builtin scenes: builtin:arena, builtin:empty"),
        "{}",
        stderr(&out)
    );

    let out = ferro(&["sim", "scenes/range.ron", "--ticks", "1", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["command"], "sim");
    assert_eq!(doc["error"]["kind"], "not_found");
    assert_eq!(doc["error"]["exit_code"], 1);
    let message = doc["error"]["message"].as_str().expect("message");
    assert!(
        message.starts_with(
            "`scenes/range.ron` does not exist in the content folder; did you mean \
             `scenes/range_a.ron`?"
        ),
        "{message}"
    );
    assert!(message.contains("builtin:arena"), "{message}");
}

#[test]
fn bad_arguments_are_usage_errors() {
    for args in [
        vec!["sim", "builtin:arena"],
        vec!["sim", "builtin:arena", "--ticks", "ten"],
        vec!["sim", "builtin:arena", "--ticks", "5", "--hash-every", "0"],
        vec!["sim", "--ticks", "5"],
    ] {
        let mut with_json = args.clone();
        with_json.push("--json");
        let out = ferro(&with_json);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(json_stdout(&out)["error"]["kind"], "usage", "{args:?}");
    }
}

#[test]
fn an_output_path_that_is_a_file_is_an_io_error() {
    let dir = out_dir("file_parent");
    fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("taken");
    fs::write(&file, "not a directory").expect("file");
    let out = ferro(&[
        "sim",
        "builtin:empty",
        "--ticks",
        "1",
        "--json",
        "--out",
        path(&file),
    ]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json_stdout(&out);
    assert_eq!(doc["error"]["kind"], "io");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("cannot create the output directory")),
        "{doc}"
    );
}

#[test]
fn help_lists_the_sim_command() {
    let out = ferro(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).contains("sim "), "{}", stdout(&out));
    let out = ferro(&["sim", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    for option in [
        "--ticks",
        "--seed",
        "--out",
        "--hash-every",
        "--from",
        "--set",
        "--input",
        "--game",
        "--content",
    ] {
        assert!(stdout(&out).contains(option), "{option} missing");
    }
}

#[test]
fn ten_thousand_ticks_twice_give_the_same_final_hash() {
    let first_dir = out_dir("determinism_a");
    let second_dir = out_dir("determinism_b");
    let args = ["--ticks", "10000", "--hash-every", "1000"];
    let first = sim_json("builtin:arena", &first_dir, &args);
    let second = sim_json("builtin:arena", &second_dir, &args);
    assert_eq!(first["final_hash"], second["final_hash"]);
    assert_eq!(first["ticks"], 10_000);
    for file in ["hashes.jsonl", "events.jsonl"] {
        let a = fs::read(first_dir.join(file)).expect("first run file");
        let b = fs::read(second_dir.join(file)).expect("second run file");
        assert!(a == b, "{file} differs between two runs with the same seed");
    }
    let hashes = fs::read_to_string(first_dir.join("hashes.jsonl")).expect("hashes");
    assert_eq!(hashes.lines().count(), 10);

    // The CLI runs exactly the simulation of the library.
    let mut app = ferro_app::demo::arena::SCENE
        .build(None)
        .expect("the arena builds");
    let options = ferro_app::RunOptions {
        ticks: 10_000,
        ..ferro_app::RunOptions::default()
    };
    let report = ferro_app::run_headless(&mut app, &options).expect("run");
    let expected = report.final_hash.map(|hash| hash.to_string());
    assert_eq!(first["final_hash"].as_str(), expected.as_deref());

    // Another seed gives another final state, and other events: the event log does not
    // contain the seed, so this shows the simulation itself depends on it.
    let other_dir = out_dir("determinism_seed");
    let other = sim_json(
        "builtin:arena",
        &other_dir,
        &["--ticks", "10000", "--seed", "43"],
    );
    assert_eq!(other["seed"], 43);
    assert_ne!(other["final_hash"], first["final_hash"]);
    let events = fs::read(first_dir.join("events.jsonl")).expect("first run events");
    let other_events = fs::read(other_dir.join("events.jsonl")).expect("other run events");
    assert!(
        events != other_events,
        "seed 43 must change what happens, not only the hash"
    );
}

#[test]
fn the_game_writes_its_session_history_in_the_output_folder() {
    // The duel drill: one round, and a bot that kills a passive player in tick 175; the session
    // ends then and the trainer writes its summary (ADR-0176, ADR-0194).
    let dir = out_dir("game_files");
    let data = sim_json("scenes/drills/duel.ron", &dir, &["--ticks", "400"]);
    let files: Vec<&str> = data["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f.as_str().expect("file name"))
        .collect();
    let history: Vec<&str> = files
        .iter()
        .copied()
        .filter(|file| file.starts_with("sessions/"))
        .collect();
    assert_eq!(history.len(), 1, "one session, one summary: {files:?}");
    let name = history[0];
    let ticks: u64 = name
        .strip_prefix("sessions/tick-")
        .and_then(|rest| rest.strip_suffix(".json"))
        .and_then(|ticks| ticks.parse().ok())
        .unwrap_or_else(|| panic!("named by the ticks run: {name}"));
    assert!((176..400).contains(&ticks), "{name}");
    let summary: Value =
        serde_json::from_str(&fs::read_to_string(dir.join(name)).expect("the summary is written"))
            .expect("a JSON summary");
    assert_eq!(
        summary["rounds"].as_array().map(Vec::len),
        Some(1),
        "{summary}"
    );
    let run: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("run.json")).expect("run.json"))
            .expect("json");
    assert!(
        run["files"]
            .as_array()
            .expect("files")
            .iter()
            .any(|file| file == name),
        "run.json lists it: {run}"
    );

    // Run again into the same folder: the history keeps the first summary, never overwritten.
    let again = sim_json("scenes/drills/duel.ron", &dir, &["--ticks", "400"]);
    let second = format!("sessions/tick-{ticks}-2.json");
    assert!(
        again["files"]
            .as_array()
            .expect("files")
            .iter()
            .any(|file| file == second.as_str()),
        "{again}"
    );
    assert_eq!(
        fs::read(dir.join(name)).expect("first"),
        fs::read(dir.join(&second)).expect("second"),
        "the same session, the same summary"
    );

    // A scene of a game without sessions writes no file of its own.
    let arena = out_dir("game_files_arena");
    let data = sim_json("builtin:arena", &arena, &["--ticks", "10"]);
    assert!(
        data["files"]
            .as_array()
            .expect("files")
            .iter()
            .all(|file| !file.as_str().unwrap_or_default().contains('/')),
        "{data}"
    );
}
