//! End-to-end tests of `ferro replay` (ADR-0122): the session of M6 replays on every platform with
//! the state hash its Windows run had at every tick; a replay writes the run files of `ferro sim
//! --input`; the first tick that differs from the reference exits 2 with both hashes and leaves
//! the state of that tick in `snapshot.json`; recordings, references and scenes that do not fit
//! exit 1 with what is wrong.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{arg, code, failure, ferro, json_stdout, stderr, stdout, success, temp_dir, write};
use ferro_app::TickHash;
use ferro_ecs::Snapshot;
use serde_json::Value;

/// The session of M6 in the trainer's content folder.
const SESSION: &str = "recordings/course_session.input.ron";

/// The course it was made on.
const COURSE: &str = "scenes/fps_course.ron";

/// Ticks of the session.
const TICKS: u64 = 768;

/// The state hash after every tick of the session's replay on Windows.
fn reference() -> PathBuf {
    common::trainer_content().join("recordings/course_session.hashes.jsonl")
}

/// The lines of the reference.
fn reference_hashes() -> Vec<TickHash> {
    fs::read_to_string(reference())
        .expect("the reference is committed")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a line of hashes.jsonl"))
        .collect()
}

fn read(file: &Path) -> String {
    fs::read_to_string(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))
}

/// The events of `kind` in the `events.jsonl` of the run in `out`.
fn events(out: &Path, kind: &str) -> Vec<Value> {
    read(&out.join("events.jsonl"))
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("an event line"))
        .filter(|line| line["kind"] == kind)
        .collect()
}

#[test]
fn the_session_of_m6_replays_with_the_hash_of_its_windows_run_at_every_tick() {
    let out = temp_dir("ferro_replay", "m6");
    let data = success(
        "replay",
        &[
            SESSION,
            "--scene",
            COURSE,
            "--check",
            arg(&reference()),
            "--out",
            arg(&out),
        ],
    );
    assert_eq!(data["recording"], SESSION);
    assert_eq!(data["scene"], COURSE);
    assert_eq!(
        (data["ticks"].as_u64(), data["recording_ticks"].as_u64()),
        (Some(TICKS), Some(TICKS))
    );
    assert_eq!(
        (data["tick_rate"].as_u64(), data["seed"].as_u64()),
        (Some(128), Some(7))
    );
    let check = &data["check"];
    assert_eq!(check["hashes"], TICKS);
    assert_eq!(check["identical"], TICKS);
    assert_eq!(
        (check["first_tick"].as_u64(), check["last_tick"].as_u64()),
        (Some(0), Some(TICKS - 1))
    );
    assert!(check.get("divergence").is_none(), "{check}");
    let last = reference_hashes().last().copied().expect("hashes");
    assert_eq!(data["final_hash"], last.hash.to_string());
    for file in [
        "run.json",
        "events.jsonl",
        "metrics.jsonl",
        "hashes.jsonl",
        "snapshot.json",
    ] {
        assert!(out.join(file).is_file(), "{file} is written");
    }
    // The shots of the session, with the names of who fired and what they hit.
    let shots = events(&out, "Shot");
    let summary: Vec<(u64, &str, &str, Option<&str>)> = shots
        .iter()
        .map(|shot| {
            (
                shot["tick"].as_u64().expect("a tick"),
                shot["by"].as_str().expect("the shooter"),
                shot["entity"].as_str().expect("what it hit"),
                shot["data"]["part"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (36, "player", "bot_1", Some("head")),
            (40, "player", "bot_1", Some("head")),
            (520, "player", "wall", None)
        ]
    );
}

#[test]
fn a_replay_writes_what_sim_writes_with_the_same_input() {
    let replayed = temp_dir("ferro_replay", "same_as_sim_replay");
    let simulated = temp_dir("ferro_replay", "same_as_sim_sim");
    let a = success(
        "replay",
        &[
            SESSION,
            "--scene",
            COURSE,
            "--hash-every",
            "16",
            "--out",
            arg(&replayed),
        ],
    );
    let b = success(
        "sim",
        &[
            COURSE,
            "--input",
            SESSION,
            "--hash-every",
            "16",
            "--out",
            arg(&simulated),
        ],
    );
    assert_eq!(a["final_hash"], b["final_hash"]);
    assert_eq!(a["events"], b["events"]);
    assert!(a.get("check").is_none(), "no check without --check: {a}");
    for file in ["events.jsonl", "hashes.jsonl", "snapshot.json"] {
        assert!(
            read(&replayed.join(file)) == read(&simulated.join(file)),
            "{file} differs"
        );
    }
    assert_eq!(
        read(&replayed.join("hashes.jsonl")).lines().count(),
        48,
        "768 / 16"
    );
}

#[test]
fn the_first_differing_tick_exits_2_with_both_hashes_and_the_state_of_that_tick() {
    let dir = temp_dir("ferro_replay", "diverges");
    let hashes = reference_hashes();
    let original = hashes[100].hash;
    let changed: String = hashes
        .iter()
        .map(|line| {
            let hash = if line.tick.0 == 100 {
                "0123456789abcdef".to_owned()
            } else {
                line.hash.to_string()
            };
            format!("{{\"tick\":{},\"hash\":\"{hash}\"}}\n", line.tick.0)
        })
        .collect();
    write(&dir, "hashes.jsonl", changed);
    let reference = dir.join("hashes.jsonl");
    let out = dir.join("out");
    let line = [
        "replay",
        SESSION,
        "--scene",
        COURSE,
        "--check",
        arg(&reference),
        "--out",
        arg(&out),
        "--json",
    ];
    let run = ferro(&line);
    assert_eq!(code(&run), Some(2), "{line:?}\nstderr: {}", stderr(&run));
    let doc = json_stdout(&run);
    let error = &doc["error"];
    assert_eq!(error["kind"], "test_failed");
    let message = error["message"].as_str().expect("a message");
    for part in [
        "differs from",
        "at tick 100: expected hash 0123456789abcdef, found ",
        &original.to_string(),
        "(100 earlier hashes identical)",
        "`ferro sim scenes/fps_course.ron --input recordings/course_session.input.ron --ticks \
         101 --out <dir>`",
        "`ferro diff <dir>/snapshot.json ",
    ] {
        assert!(message.contains(part), "`{part}` in {message}");
    }
    let data = &doc["data"];
    assert_eq!(data["ticks"], 101, "it stops at the tick that differs");
    assert_eq!(data["final_hash"], original.to_string());
    let divergence = &data["check"]["divergence"];
    assert_eq!(divergence["tick"], 100);
    assert_eq!(divergence["expected"], "0123456789abcdef");
    assert_eq!(divergence["found"], original.to_string());
    assert_eq!(data["check"]["identical"], 100);
    // The state where it stopped is the state at tick 100, ready for `ferro diff`.
    let snapshot = Snapshot::load(&out.join("snapshot.json")).expect("snapshot.json");
    assert_eq!(snapshot.hash(), original);

    // Without --json: the summary on stdout, the error on stderr.
    let human = ferro(&line[..line.len() - 1]);
    assert_eq!(code(&human), Some(2));
    assert!(
        stdout(&human).contains("check: tick 100 differs from "),
        "{}",
        stdout(&human)
    );
    assert!(stderr(&human).contains("error: the replay of `recordings/course_session.input.ron`"));
}

/// A recording with an action the trainer does not have (`Sprint`, frame of tick 2).
const SPRINT: &str = r#"InputRecording(
    version: 1,
    tick_rate: 128,
    bindings_hash: "0000000000000000",
    mouse_motion_action: "Look",
    look: (sensitivity: 0.028),
    ticks: 10,
    frames: [
        (tick: 0, axes: {"MoveForward": 1.0}),
        (tick: 2, held: ["Sprint"], axes: {"MoveForward": 1.0}),
    ],
)
"#;

#[test]
fn recordings_that_do_not_fit_exit_1_with_diagnostics() {
    let dir = temp_dir("ferro_replay", "unfit");
    write(&dir, "sprint.input.ron", SPRINT);
    let sprint = dir.join("sprint.input.ron");
    let error = failure(1, &["replay", arg(&sprint), "--scene", COURSE]);
    assert_eq!(error["kind"], "validation");
    let label = arg(&sprint).replace('\\', "/");
    let diagnostics = error["diagnostics"].as_array().expect("diagnostics");
    let unknown = diagnostics
        .iter()
        .find(|d| d["severity"] == "error")
        .expect("an error");
    assert_eq!(unknown["file"], label.as_str());
    assert_eq!(unknown["field"], "frames[1].held");
    assert_eq!(unknown["line"], 10);
    assert!(
        unknown["message"]
            .as_str()
            .is_some_and(|m| m.contains("action `Sprint` is not in the bindings")),
        "{unknown}"
    );

    // A header this build cannot replay: an error at its line.
    write(
        &dir,
        "future.input.ron",
        SPRINT.replace("version: 1", "version: 2"),
    );
    let error = failure(
        1,
        &[
            "replay",
            arg(&dir.join("future.input.ron")),
            "--scene",
            COURSE,
        ],
    );
    assert_eq!(error["kind"], "validation");
    assert_eq!(error["diagnostics"][0]["line"], 2, "{error}");
}

#[test]
fn references_that_cannot_be_compared_exit_1_before_the_replay() {
    let dir = temp_dir("ferro_replay", "bad_references");
    let missing = failure(
        1,
        &[
            "replay",
            SESSION,
            "--scene",
            COURSE,
            "--check",
            arg(&dir.join("nope.jsonl")),
        ],
    );
    assert_eq!(missing["kind"], "not_found");

    // The folder of a run is not its hashes.
    std::fs::create_dir_all(dir.join("run")).expect("a folder");
    let folder = failure(
        1,
        &[
            "replay",
            SESSION,
            "--scene",
            COURSE,
            "--check",
            arg(&dir.join("run")),
        ],
    );
    assert_eq!(folder["kind"], "usage");
    assert!(
        folder["message"]
            .as_str()
            .is_some_and(|m| m.ends_with("/hashes.jsonl`)")),
        "{folder}"
    );

    write(
        &dir,
        "broken.jsonl",
        "{\"tick\":0,\"hash\":\"00000000000000aa\"}\nnot json\n",
    );
    let broken = failure(
        1,
        &[
            "replay",
            SESSION,
            "--scene",
            COURSE,
            "--check",
            arg(&dir.join("broken.jsonl")),
        ],
    );
    assert_eq!(broken["kind"], "validation");
    assert_eq!(broken["diagnostics"][0]["line"], 2);

    write(
        &dir,
        "longer.jsonl",
        "{\"tick\":768,\"hash\":\"00000000000000aa\"}\n",
    );
    let longer = failure(
        1,
        &[
            "replay",
            SESSION,
            "--scene",
            COURSE,
            "--check",
            arg(&dir.join("longer.jsonl")),
        ],
    );
    assert_eq!(longer["kind"], "validation");
    assert!(
        longer["diagnostics"][0]["message"]
            .as_str()
            .is_some_and(|m| m.contains("tick 768 is after the end of the recording")),
        "{longer}"
    );
}

#[test]
fn builtin_and_missing_scenes_and_missing_recordings_are_user_errors() {
    let builtin = failure(1, &["replay", SESSION, "--scene", "builtin:arena"]);
    assert_eq!(builtin["kind"], "usage");
    let missing = failure(1, &["replay", SESSION, "--scene", "scenes/nope.ron"]);
    assert_eq!(missing["kind"], "not_found");
    let no_recording = failure(
        1,
        &["replay", "recordings/nope.input.ron", "--scene", COURSE],
    );
    assert_eq!(no_recording["kind"], "not_found");
}

#[test]
fn the_human_summary_says_what_the_check_found() {
    let out = temp_dir("ferro_replay", "human");
    let run = ferro(&[
        "replay",
        SESSION,
        "--scene",
        COURSE,
        "--check",
        arg(&reference()),
        "--out",
        arg(&out),
    ]);
    assert_eq!(code(&run), Some(0), "{}", stderr(&run));
    let text = stdout(&run);
    assert!(
        text.starts_with(
            "scenes/fps_course.ron: replayed recordings/course_session.input.ron, 768 ticks at \
             128 Hz, seed 7, in "
        ),
        "{text}"
    );
    assert!(
        text.contains("\ncheck: 768 hashes identical to ") && text.contains("(ticks 0 to 767)\n"),
        "{text}"
    );
}
