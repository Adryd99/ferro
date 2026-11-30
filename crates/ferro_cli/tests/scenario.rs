//! End-to-end tests of `ferro scenario` (ADR-0072, ADR-0160, ADR-0162): the trainer's example
//! scenarios (the scripted one included), reports in text and JSON, run files, the recorded
//! session of a script replayed by `ferro sim --input`, exit codes and determinism across
//! processes.

mod common;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use common::{
    arg, code, copy_dir, diagnostic_lines, ferro, json_stdout, stderr, stdout, success, temp_dir,
    trainer_content, write,
};
use ferro_testkit::ScenarioResult;
use ferro_testkit::runner::SESSION_INPUT;
use serde_json::{Value, json};

/// The trainer's example scenarios with the hash of their final state: the same on Windows
/// and Linux (with the engine's subsystems of ADR-0140 and the gameplay of ADR-0120 in every
/// game's app, the scene's `Environment` in the state, ADR-0113, the trainer's player with its
/// rifle and health, ADR-0170, its shot effects with the gunshot, ADR-0156, its eye's
/// `AudioListener` with the sounds of the hits, ADR-0179, the course's baked light probes,
/// ADR-0192; the bots with their highlight and their fall, ADR-0180). `headshot_on_course` is
/// driven by a script.
const EXAMPLES: [(&str, &str); 3] = [
    ("bot_peeks_wide", "51c1b1f022de0a4f"),
    ("headshot_on_course", "d465a875fea99020"),
    ("range_spawns", "1f8a5cf4b7983577"),
];

/// The scripted example of the trainer.
const HEADSHOT: &str = "scenarios/headshot_on_course.ron";

/// The hash of the final state of [`HEADSHOT`].
fn headshot_hash() -> &'static str {
    EXAMPLES
        .iter()
        .find(|(name, _)| HEADSHOT.contains(name))
        .map(|(_, hash)| *hash)
        .expect("an example")
}

/// Runs `ferro <args> --json`, expects exit code `expected` and returns the whole envelope.
fn envelope(expected: i32, args: &[&str]) -> Value {
    let mut line = args.to_vec();
    line.push("--json");
    let out = ferro(&line);
    assert_eq!(
        code(&out),
        Some(expected),
        "{line:?}\nstdout: {}\nstderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], expected == 0, "{doc}");
    doc
}

/// A copy of the trainer's content without its scenarios, plus `scenarios` (file, text).
fn content_with(name: &str, scenarios: &[(&str, &str)]) -> PathBuf {
    let dir = temp_dir("ferro_scenario", &format!("{name}_content"));
    copy_dir(&trainer_content(), &dir);
    fs::remove_dir_all(dir.join("scenarios")).expect("remove the trainer's scenarios");
    for (file, text) in scenarios {
        write(&dir, file, text);
    }
    dir
}

/// A fresh output folder (it does not exist yet).
fn out_dir(name: &str) -> PathBuf {
    temp_dir("ferro_scenario", &format!("{name}_out"))
}

/// The scenarios of a `data` document, by `name`.
fn names(data: &Value) -> Vec<&str> {
    data["scenarios"]
        .as_array()
        .expect("scenarios")
        .iter()
        .map(|s| s["name"].as_str().expect("a name"))
        .collect()
}

const SPAWNS: &str = r#"Scenario(
    scene: "scenes/range_a.ron",
    seed: 3,
    run_ticks: 10,
    expect: [
        Event(kind: "Spawned", entity: "bot_1", within_ticks: (0, 0)),
        NoErrors,
    ],
)
"#;

#[test]
fn the_trainer_examples_pass_and_write_their_files() {
    let out = out_dir("examples");
    let data = success("scenario", &["--all", "--out", arg(&out)]);
    // Every scenario of the trainer passes; the examples are among them, in path order.
    let listed = names(&data);
    let examples: Vec<&str> = EXAMPLES.iter().map(|(name, _)| *name).collect();
    let found: Vec<&str> = listed
        .iter()
        .copied()
        .filter(|name| examples.contains(name))
        .collect();
    assert_eq!(found, examples, "{listed:?}");
    let entries = data["scenarios"].as_array().expect("scenarios");
    let expectations: u64 = entries
        .iter()
        .map(|entry| {
            entry["report"]["counts"]["passed"]
                .as_u64()
                .expect("a count")
        })
        .sum();
    let shots = || {
        entries
            .iter()
            .filter_map(|entry| entry["report"]["shots"].as_array())
            .flatten()
    };
    let with_status = |status: &str| shots().filter(|shot| shot["status"] == status).count();
    let golden = |status: &str| {
        shots()
            .filter(|shot| shot["golden"]["status"] == status)
            .count()
    };
    assert_eq!(
        data["summary"],
        json!({
            "scenarios": listed.len(), "passed": listed.len(), "failed": 0, "errors": 0,
            "expectations": {"passed": expectations, "failed": 0, "errors": 0},
            "shots_taken": with_status("taken"),
            "shots_skipped": with_status("skipped"),
            "shots_failed": 0,
            "goldens": {
                "passed": golden("passed"), "failed": 0, "missing": 0,
                "blessed": golden("blessed"), "skipped": golden("skipped"),
            },
        })
    );
    for (name, hash) in EXAMPLES {
        let entry = entries
            .iter()
            .find(|entry| entry["name"] == name)
            .expect("the example ran");
        assert_eq!(entry["file"], format!("scenarios/{name}.ron"));
        assert_eq!(entry["outcome"], "passed", "{entry}");
        assert_eq!(
            entry["final_hash"], hash,
            "{name}: the state at its last tick"
        );
        assert_eq!(entry["completed_ticks"], entry["run_ticks"]);
        let dir = out.join("scenarios").join(name);
        assert_eq!(entry["out_dir"], arg(&dir));
        let files: Vec<&str> = entry["files"]
            .as_array()
            .expect("files")
            .iter()
            .map(|f| f.as_str().expect("a file"))
            .collect();
        for file in [
            "events.jsonl",
            "hashes.jsonl",
            "metrics.jsonl",
            "report.json",
            "run.json",
            "snapshot.json",
            "snapshot_0.json",
        ] {
            assert!(files.contains(&file), "{name}: {files:?}");
        }
        for file in &files {
            assert!(dir.join(file).is_file(), "{name}: {file}");
        }
        // report.json holds the fields of the entry, except where the files are.
        let report: ScenarioResult = serde_json::from_str(
            &fs::read_to_string(dir.join("report.json")).expect("report.json"),
        )
        .expect("a scenario result");
        let mut fields = entry.clone();
        for key in ["name", "out_dir", "files"] {
            fields.as_object_mut().expect("an object").remove(key);
        }
        assert_eq!(serde_json::to_value(&report).expect("json"), fields);
        let ticks = fs::read_to_string(dir.join("hashes.jsonl")).expect("hashes");
        assert_eq!(
            ticks.lines().count() as u64,
            report.run_ticks,
            "the hash of every tick"
        );
    }
}

#[test]
fn the_examples_run_from_the_game_crate_too() {
    for (name, hash) in EXAMPLES {
        let file = format!("scenarios/{name}.ron");
        let run = ferro_testkit::runner::run_file(&angle_trainer::GAME, &file).expect("it runs");
        run.result.report.assert_passed();
        assert_eq!(
            run.result.final_hash.map(|h| h.to_string()).as_deref(),
            Some(hash)
        );
        assert!(run.files.is_empty(), "no output folder");
        assert!(run.warnings.is_empty(), "{name}: {:?}", run.warnings);
        assert_eq!(run.session.is_some(), file == HEADSHOT, "{name}");
    }
}

#[test]
fn the_human_output_reports_every_expectation_and_a_summary() {
    let out = out_dir("human");
    let run = ferro(&["scenario", "scenarios/range_spawns.ron", "--out", arg(&out)]);
    assert_eq!(code(&run), Some(0), "{}", stderr(&run));
    let text = stdout(&run);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "PASSED scenarios/range_spawns.ron (scene scenes/range_a.ron, seed 1, 128 ticks)"
    );
    assert_eq!(
        lines[1],
        "  [0] passed Event(kind: \"Spawned\", entity: \"floor\", within_ticks: (0, 0))"
    );
    assert_eq!(
        lines[2],
        "      `Spawned` event on `floor` within ticks 0..=0 happened at tick 0"
    );
    assert!(
        text.contains(
            "\n      `Transform.translation.z == -6` holds for `player_spawn` at tick 0 \
             (Transform.translation.z = -6.0)\n"
        ),
        "{text}"
    );
    let dir = out.join("scenarios").join("range_spawns");
    assert!(
        text.contains(&format!("\n  output in {}\n", dir.display())),
        "{text}"
    );
    assert_eq!(
        lines.last().copied(),
        Some(
            "1 scenario: 1 passed, 0 failed, 0 errors; 7 expectations: 7 passed, 0 failed, 0 \
             errors"
        )
    );
    // A file system path inside the content folder is its content path.
    let on_disk = trainer_content().join("scenarios").join("range_spawns.ron");
    let data = success("scenario", &[arg(&on_disk), "--out", arg(&out)]);
    assert_eq!(data["scenarios"][0]["file"], "scenarios/range_spawns.ron");
    assert_eq!(data["scenarios"][0]["name"], "range_spawns");
}

#[test]
fn a_failing_expectation_exits_with_2_and_the_report() {
    let wrong = r#"Scenario(
    scene: "scenes/range_a.ron",
    seed: 7,
    run_ticks: 60,
    expect: [
        At(tick: 40, entity: "bot_1", check: "PeekMotion.offset == 1"),
        Event(kind: "Despawned", entity: "bot_1"),
        NoErrors,
    ],
)
"#;
    let content = content_with("failing", &[("scenarios/wrong.ron", wrong)]);
    let out = out_dir("failing");
    let args = [
        "scenario",
        "scenarios/wrong.ron",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ];
    let doc = envelope(2, &args);
    assert_eq!(doc["error"]["kind"], "test_failed");
    assert_eq!(
        doc["error"]["message"],
        "1 scenario of 1 failed; the first: scenarios/wrong.ron: [0] `PeekMotion.offset == 1` is \
         false for `bot_1` at tick 40 (PeekMotion.offset = 0.25)"
    );
    let entry = &doc["data"]["scenarios"][0];
    assert_eq!(entry["outcome"], "failed");
    let expectations = &entry["report"]["expectations"];
    assert_eq!(
        expectations[0]["actual"],
        json!({"PeekMotion.offset": 0.25})
    );
    assert_eq!(expectations[0]["tick"], 40);
    assert_eq!(expectations[1]["outcome"], "failed");
    assert_eq!(
        expectations[1]["message"],
        "no `Despawned` event on `bot_1`: no `Despawned` event at all"
    );
    assert_eq!(expectations[2]["outcome"], "passed");
    assert_eq!(doc["data"]["summary"]["failed"], 1);
    assert!(
        out.join("scenarios")
            .join("wrong")
            .join("report.json")
            .is_file()
    );

    // Human: the report on stdout, then the error on stderr.
    let run = ferro(&args);
    assert_eq!(code(&run), Some(2));
    let text = stdout(&run);
    assert!(
        text.starts_with(
            "FAILED scenarios/wrong.ron (scene scenes/range_a.ron, seed 7, 60 ticks)\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "\n  [0] failed At(tick: 40, entity: \"bot_1\", check: \"PeekMotion.offset == 1\")\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("\n      actual: {\"PeekMotion.offset\":0.25}\n"),
        "{text}"
    );
    assert!(
        stderr(&run).contains("error: 1 scenario of 1 failed; the first: scenarios/wrong.ron"),
        "{}",
        stderr(&run)
    );
}

#[test]
fn invalid_scenarios_exit_with_1_before_anything_runs() {
    let bad = r#"Scenario(
    scene: "scenes/range_a.ron",
    seed: 1,
    run_ticks: 10,
    expect: [
        At(tick: 10, entity: "bot_2", check: "Health.max == 150"),
    ],
)
"#;
    let typo = "Scenario(\n    scene: \"scenes/range_a.ron\",\n    seed: 1,\n    run_tick: 5,\n)\n";
    let content = content_with(
        "invalid",
        &[
            ("scenarios/a_valid.ron", SPAWNS),
            ("scenarios/bad.ron", bad),
            ("scenarios/typo.ron", typo),
        ],
    );
    let out = out_dir("invalid");
    let args = [
        "scenario",
        "--all",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ];
    let doc = envelope(1, &args);
    let error = &doc["error"];
    assert_eq!(error["kind"], "validation");
    assert_eq!(
        error["message"],
        "2 scenarios invalid (3 errors); nothing was run"
    );
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(
        lines[0].starts_with("scenarios/bad.ron:6:18: error: tick is outside the run"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with(
            "scenarios/bad.ron:6:30: error: no entity `bot_2` in the scene `scenes/range_a.ron`; \
             did you mean `bot_1`?"
        ),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("scenarios/typo.ron:4:5: error: "),
        "{}",
        lines[2]
    );
    assert!(!out.exists(), "nothing ran, nothing was written");

    // Human: the diagnostics and the error on stderr, nothing on stdout.
    let run = ferro(&args);
    assert_eq!(code(&run), Some(1));
    assert!(stdout(&run).is_empty(), "{}", stdout(&run));
    assert!(
        stderr(&run).contains("scenarios/bad.ron:6:18: error: tick is outside the run"),
        "{}",
        stderr(&run)
    );
}

#[test]
fn a_check_of_the_wrong_type_is_a_mistake_of_the_scenario() {
    let wrong_type = r#"Scenario(
    scene: "scenes/range_a.ron",
    seed: 1,
    run_ticks: 5,
    expect: [
        At(tick: 0, entity: "bot_1", check: "Health.max == 'full'"),
        NoErrors,
    ],
)
"#;
    let content = content_with("wrong_type", &[("scenarios/types.ron", wrong_type)]);
    let out = out_dir("wrong_type");
    let doc = envelope(
        1,
        &[
            "scenario",
            "--all",
            "--content",
            arg(&content),
            "--out",
            arg(&out),
        ],
    );
    assert_eq!(doc["error"]["kind"], "validation");
    let lines = diagnostic_lines(&doc["error"]["diagnostics"]);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(
        lines[0]
            .starts_with("scenarios/types.ron:6:45: error: cannot evaluate `Health.max == 'full'`"),
        "{}",
        lines[0]
    );
    assert!(lines[0].contains("field `expect[0].check`"), "{}", lines[0]);
    // It ran: the report is in `data`, the error names its source.
    let expectation = &doc["data"]["scenarios"][0]["report"]["expectations"][0];
    assert_eq!(expectation["outcome"], "error");
    assert_eq!(expectation["error_source"], "scenario");
    assert_eq!(doc["data"]["scenarios"][0]["outcome"], "error");
}

/// A copy of the trainer's content, its scenarios included, plus `files` (file, text).
fn trainer_copy(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = temp_dir("ferro_scenario", &format!("{name}_content"));
    copy_dir(&trainer_content(), &dir);
    for (file, text) in files {
        write(&dir, file, text);
    }
    dir
}

/// The value at `path` (`ViewAngles.yaw`) of the expectation `index` of a scenario entry.
fn actual(entry: &Value, index: usize, path: &str) -> f64 {
    entry["report"]["expectations"][index]["actual"][path]
        .as_f64()
        .unwrap_or_else(|| panic!("no `{path}` in expectation {index}: {entry}"))
}

/// The lines of `events.jsonl` in `dir` of `kind`.
fn events_of(dir: &Path, kind: &str) -> Vec<Value> {
    fs::read_to_string(dir.join("events.jsonl"))
        .expect("events.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
        .filter(|line| line["kind"] == kind)
        .collect()
}

#[test]
fn the_scripted_example_turns_to_the_head_of_the_bot_and_hits_it() {
    let out = out_dir("headshot");
    let args = ["scenario", HEADSHOT, "--out", arg(&out)];
    let data = success(args[0], &args[1..]);
    let entry = &data["scenarios"][0];
    assert_eq!(entry["outcome"], "passed", "{entry}");
    assert_eq!(
        entry["final_hash"],
        headshot_hash(),
        "the state at its last tick"
    );
    // From the eye to the head: atan2(3, 10) in degrees.
    let yaw = actual(entry, 0, "ViewAngles.yaw");
    assert!((yaw - 16.699_244).abs() < 1e-4, "{yaw}");
    let files: Vec<&str> = entry["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|file| file.as_str().expect("a file"))
        .collect();
    assert!(files.contains(&SESSION_INPUT), "{files:?}");

    // One shot, from the eye, into the head of bot_1.
    let dir = out.join("scenarios").join("headshot_on_course");
    let shots = events_of(&dir, "Shot");
    assert_eq!(shots.len(), 1, "{shots:?}");
    let shot = &shots[0];
    assert_eq!(
        (
            &shot["tick"],
            &shot["by"],
            &shot["entity"],
            &shot["data"]["part"]
        ),
        (
            &json!(16),
            &json!("player"),
            &json!("bot_1"),
            &json!("head")
        ),
        "{shot}"
    );
    // The eye 1.62 m above the feet, which the character controller has settled by a hair.
    let origin: Vec<f64> = shot["data"]["origin"]
        .as_array()
        .expect("an origin")
        .iter()
        .map(|c| c.as_f64().expect("a coordinate"))
        .collect();
    assert!(
        origin[0] == 0.0 && (origin[1] - 1.62).abs() < 1e-4 && origin[2] == 0.0,
        "{shot}"
    );
    assert_eq!(entry["report"]["expectations"][1]["actual"], *shot);

    // The session: the turn of tick 0, the shot with the motion of its tick as its sample, and
    // the release.
    let text = fs::read_to_string(dir.join(SESSION_INPUT)).expect("the session");
    let session = ferro_input::InputRecording::from_ron(&text, SESSION_INPUT).expect("valid");
    assert_eq!(session.ticks, 32);
    let stored: Vec<u64> = session.frames.iter().map(|frame| frame.tick.0).collect();
    assert_eq!(stored, [0, 16, 17]);
    assert_ne!(session.frames[0].mouse, [0.0; 2], "the turn");
    let press = &session.frames[1];
    assert_eq!(press.presses.len(), 1);
    assert_eq!(press.presses[0].action, "Fire");
    assert_eq!(press.presses[0].mouse, press.mouse);

    // Human output, and the same files from a second process.
    let run = ferro(&args);
    assert_eq!(code(&run), Some(0), "{}", stderr(&run));
    assert!(
        stdout(&run).starts_with(
            "PASSED scenarios/headshot_on_course.ron (scene scenes/fps_course.ron, seed 7, 32 \
             ticks)\n"
        ),
        "{}",
        stdout(&run)
    );
    let again = out_dir("headshot_again");
    success("scenario", &[HEADSHOT, "--out", arg(&again)]);
    let a = stable_files(&dir);
    let b = stable_files(&again.join("scenarios").join("headshot_on_course"));
    assert_eq!(a.len(), b.len());
    for ((file, bytes), (_, other)) in a.iter().zip(&b) {
        assert!(bytes == other, "{file} differs between two runs");
    }
}

#[test]
fn the_session_of_a_script_replays_with_the_same_hash_at_every_tick() {
    let content = trainer_copy("replay", &[]);
    let out = out_dir("replay");
    success(
        "scenario",
        &[HEADSHOT, "--content", arg(&content), "--out", arg(&out)],
    );
    let dir = out.join("scenarios").join("headshot_on_course");
    let session = dir.join(SESSION_INPUT);
    let hashes = fs::read_to_string(dir.join("hashes.jsonl")).expect("hashes");

    // `ferro sim --input` with the scenario's scene and seed.
    let sim_out = out_dir("replay_sim");
    let sim = success(
        "sim",
        &[
            "scenes/fps_course.ron",
            "--content",
            arg(&content),
            "--input",
            arg(&session),
            "--seed",
            "7",
            "--hash-every",
            "1",
            "--out",
            arg(&sim_out),
        ],
    );
    assert_eq!(sim["final_hash"], headshot_hash());
    assert_eq!(sim["ticks"], 32, "the length of the session");
    let replayed = fs::read_to_string(sim_out.join("hashes.jsonl")).expect("hashes");
    assert_eq!(replayed, hashes, "the same state at every tick");
    assert_eq!(
        events_of(&sim_out, "Shot"),
        events_of(&dir, "Shot"),
        "the same shot"
    );

    // A scenario that replays the session as a recording of the game.
    let recording = fs::read_to_string(&session).expect("the session");
    write(&content, "recordings/headshot.input.ron", &recording);
    let script = fs::read_to_string(content.join(HEADSHOT)).expect("scenario");
    let start = script.find("    input: Script([").expect("the script");
    let end = start + script[start..].find("    ]),\n").expect("its end") + "    ]),\n".len();
    let replay = format!(
        "{}    input: Recording(\"recordings/headshot.input.ron\"),\n{}",
        &script[..start],
        &script[end..]
    );
    write(&content, "scenarios/headshot_replay.ron", &replay);
    let data = success(
        "scenario",
        &[
            "scenarios/headshot_replay.ron",
            "--content",
            arg(&content),
            "--out",
            arg(&out),
        ],
    );
    let entry = &data["scenarios"][0];
    assert_eq!(entry["outcome"], "passed", "{entry}");
    assert_eq!(entry["final_hash"], headshot_hash());
    let replay_dir = out.join("scenarios").join("headshot_replay");
    assert_eq!(
        fs::read_to_string(replay_dir.join("hashes.jsonl")).expect("hashes"),
        hashes
    );
    assert!(
        !replay_dir.join(SESSION_INPUT).exists(),
        "a recording is its own session"
    );
}

#[test]
fn input_that_does_not_fit_the_game_is_reported_at_its_position_before_anything_runs() {
    let scenario = |input: &str| {
        format!(
            "Scenario(\n    scene: \"scenes/fps_course.ron\",\n    seed: 1,\n    input: \
             {input},\n    run_ticks: 10,\n)\n"
        )
    };
    let content = content_with(
        "bad_input",
        &[
            (
                "scenarios/bad_action.ron",
                &scenario("Script([(tick: 0, action: Shoot)])"),
            ),
            (
                "scenarios/bad_target.ron",
                &scenario("Script([(tick: 0, look_at: \"bot_1/hed\")])"),
            ),
            (
                "scenarios/no_player.ron",
                &scenario("Script([(tick: 0, action: Fire)])")
                    .replace("scenes/fps_course.ron", "scenes/range_a.ron"),
            ),
            (
                "scenarios/no_recording.ron",
                &scenario("Recording(\"recordings/headshot.input.ron\")"),
            ),
            (
                "scenarios/own_eye.ron",
                &scenario("Script([(tick: 0, look_at: \"player/eye\")])"),
            ),
        ],
    );
    let out = out_dir("bad_input");
    let args = [
        "scenario",
        "--all",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ];
    let doc = envelope(1, &args);
    assert_eq!(doc["error"]["kind"], "validation");
    assert_eq!(
        doc["error"]["message"],
        "5 scenarios invalid (5 errors); nothing was run"
    );
    let lines = diagnostic_lines(&doc["error"]["diagnostics"]);
    assert_eq!(lines.len(), 5, "{lines:#?}");
    for (line, start) in lines.iter().zip([
        "scenarios/bad_action.ron:4:38: error: action `Shoot` is not in the game's bindings",
        "scenarios/bad_target.ron:4:39: error: no entity `bot_1/hed` in the scene \
         `scenes/fps_course.ron`, nor an entity `bot_1` with a hitbox `hed`; did you mean \
         `bot_1/head`?",
        "scenarios/no_player.ron:4:12: error: the scene `scenes/range_a.ron` has no controlled \
         entity",
        "scenarios/no_recording.ron:4:22: error: `recordings/headshot.input.ron` does not exist \
         in the content folder",
        "scenarios/own_eye.ron:4:39: error: `player/eye` is a part of the controlled entity \
         `player` (its eye, a child or a hitbox)",
    ]) {
        assert!(line.starts_with(start), "{line}\nexpected: {start}");
    }
    assert!(!out.exists(), "nothing ran, nothing was written");
    // `ferro validate` reports the same problems.
    let validate = envelope(1, &["validate", "--content", arg(&content), "scenarios"]);
    assert_eq!(diagnostic_lines(&validate["error"]["diagnostics"]), lines);
}

#[test]
fn a_broken_file_that_scenarios_use_makes_each_of_them_invalid() {
    let scripted = |tick: u64| {
        format!(
            "Scenario(\n    scene: \"scenes/fps_course.ron\",\n    seed: 1,\n    input: \
             Script([(tick: {tick}, action: Fire)]),\n    run_ticks: 10,\n)\n"
        )
    };
    let (first, second) = (scripted(1), scripted(2));
    let bindings =
        "Bindings(\n    actions: [(name: \"Fire\", kind: Trigger)],\n    bindings: [],\n)\n";
    let content = content_with(
        "broken_bindings",
        &[
            ("scenarios/a.ron", &first),
            ("scenarios/b.ron", &second),
            ("input/bindings.ron", bindings),
        ],
    );
    let doc = envelope(1, &["scenario", "--all", "--content", arg(&content)]);
    assert_eq!(
        doc["error"]["message"],
        "2 scenarios invalid (1 error); nothing was run"
    );
    let lines = diagnostic_lines(&doc["error"]["diagnostics"]);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(
        lines[0].starts_with("input/bindings.ron:2:"),
        "{}",
        lines[0]
    );

    // A sound file the runner loads for every app: the scenario cannot be set up.
    let content = content_with(
        "broken_sound",
        &[
            ("scenarios/a.ron", SPAWNS),
            ("sounds/shot.ron", "SoundDef(fils: [])\n"),
        ],
    );
    let doc = envelope(1, &["scenario", "--all", "--content", arg(&content)]);
    assert_eq!(doc["error"]["kind"], "validation");
    let message = doc["error"]["message"].as_str().expect("a message");
    assert!(
        message.starts_with(
            "the scenario `scenarios/a.ron` cannot be set up: the sounds cannot be loaded: "
        ),
        "{message}"
    );
    assert!(
        diagnostic_lines(&doc["error"]["diagnostics"])[0].starts_with("sounds/shot.ron:1:"),
        "{doc}"
    );
}

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns GPU skips into failures (ADR-0023).
fn gpu_required() -> bool {
    matches!(
        std::env::var("FERRO_GPU_REQUIRE").as_deref().map(str::trim),
        Ok("1" | "true")
    )
}

#[test]
fn screenshots_are_taken_with_a_gpu_and_skipped_with_the_reason_without() {
    let with_shots = SPAWNS.replace(
        "run_ticks: 10,",
        "run_ticks: 10,\n    shots: [5, 9],\n    shot_size: (192, 108),",
    );
    let content = content_with("shots", &[("scenarios/shots.ron", &with_shots)]);
    let out = out_dir("shots");
    let args = [
        "scenario",
        "scenarios/shots.ron",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ];
    let data = success(args[0], &args[1..]);
    let entry = &data["scenarios"][0];
    assert_eq!(
        entry["outcome"], "passed",
        "neither a taken nor a skipped screenshot fails a scenario"
    );
    let shots = &entry["report"]["shots"];
    assert_eq!(shots[0]["tick"], 5);
    let dir = out.join("scenarios").join("shots");
    if data["summary"]["shots_skipped"] == 2 {
        assert!(
            !gpu_required(),
            "no adapter with FERRO_GPU_REQUIRE: {shots}"
        );
        assert_eq!(shots[0]["status"], "skipped");
        let reason = shots[0]["reason"].as_str().expect("a reason");
        assert!(reason.starts_with("no usable GPU adapter"), "{reason}");
        assert!(shots[0].get("path").is_none(), "{shots}");
        let test = std::thread::current()
            .name()
            .unwrap_or("a GPU test")
            .to_owned();
        // The process stderr, past libtest's capture; a failed write has nowhere else to go.
        let _ = writeln!(std::io::stderr(), "skipped {test}: {reason}");
        return;
    }
    // Taken with the scene's primary camera, at the size of the scenario (ADR-0200).
    assert_eq!(data["summary"]["shots_taken"], 2, "{data}");
    assert_eq!(shots[1]["status"], "taken");
    assert_eq!(shots[1]["path"], "shots/cam_player_start_9.png");
    assert!(
        shots[1].get("golden").is_none(),
        "no reference, no comparison"
    );
    let image = ferro_testkit::image_io::load_rgba(&dir.join("shots/cam_player_start_9.png"))
        .expect("the screenshot");
    assert_eq!(image.dimensions(), (192, 108));
    let sidecar: Value = serde_json::from_str(
        &fs::read_to_string(dir.join("shots/cam_player_start_9.json")).expect("the sidecar"),
    )
    .expect("JSON");
    assert_eq!(sidecar["scene"], "scenes/range_a.ron");
    assert_eq!(sidecar["tick"], 9);
    assert_eq!(sidecar["camera"], "cam_player_start");
    let files: Vec<&str> = entry["files"]
        .as_array()
        .expect("files")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(files.contains(&"shots/cam_player_start_5.png"), "{files:?}");
    assert!(
        files.contains(&"shots/cam_player_start_9.json"),
        "{files:?}"
    );
    let run_json: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("run.json")).expect("run.json"))
            .expect("JSON");
    assert!(
        run_json["files"]
            .as_array()
            .expect("files")
            .contains(&json!("shots/cam_player_start_9.png")),
        "{run_json}"
    );
    let run = ferro(&args);
    assert_eq!(code(&run), Some(0));
    let text = stdout(&run);
    assert!(text.contains("\n  screenshot at tick 9: "), "{text}");
    assert!(text.trim_end().ends_with("; 2 screenshots taken"), "{text}");
}

#[test]
fn the_camera_of_the_screenshots_must_be_a_camera_of_the_scene() {
    let wrong = SPAWNS.replace(
        "run_ticks: 10,",
        "run_ticks: 10,\n    shots: [5],\n    shot_camera: \"cam_overveiw\",",
    );
    let content = content_with("shot_camera", &[("scenarios/wrong.ron", &wrong)]);
    let out = out_dir("shot_camera");
    let args = [
        "scenario",
        "scenarios/wrong.ron",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ];
    let doc = envelope(1, &args);
    let lines = diagnostic_lines(&doc["error"]["diagnostics"]);
    assert_eq!(
        lines,
        [
            "scenarios/wrong.ron:6:18: error: no camera `cam_overveiw` in the scene \
             `scenes/range_a.ron`; did you mean `cam_overview`? (field `shot_camera`, expected \
             a camera entity of the scene: cam_player_start, cam_overview, found \
             `cam_overveiw`)"
        ]
    );
    assert_eq!(doc["error"]["diagnostics"][0]["field"], "shot_camera");
    assert!(!out.exists(), "nothing ran");
}

#[test]
fn all_runs_every_scenario_in_path_order() {
    let content = content_with(
        "order",
        &[
            ("scenarios/z_last.ron", SPAWNS),
            ("scenarios/a_first.ron", SPAWNS),
            ("scenarios/sub/b_middle.ron", SPAWNS),
            ("scenarios/notes.txt", "not a scenario"),
        ],
    );
    let out = out_dir("order");
    let args = [
        "scenario",
        "--all",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
    ];
    let data = success(args[0], &args[1..]);
    assert_eq!(names(&data), ["a_first", "sub/b_middle", "z_last"]);
    assert!(
        out.join("scenarios")
            .join("sub")
            .join("b_middle")
            .join("report.json")
            .is_file()
    );
    let run = ferro(&args);
    assert_eq!(code(&run), Some(0));
    let text = stdout(&run);
    let headers: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("PASSED "))
        .collect();
    assert_eq!(
        headers,
        [
            "PASSED scenarios/a_first.ron (scene scenes/range_a.ron, seed 3, 10 ticks)",
            "PASSED scenarios/sub/b_middle.ron (scene scenes/range_a.ron, seed 3, 10 ticks)",
            "PASSED scenarios/z_last.ron (scene scenes/range_a.ron, seed 3, 10 ticks)",
        ]
    );
    assert_eq!(
        text.lines().last(),
        Some(
            "3 scenarios: 3 passed, 0 failed, 0 errors; 6 expectations: 6 passed, 0 failed, 0 \
             errors"
        )
    );

    // Without scenarios there is nothing to run, and that is not a failure.
    let empty = content_with("none", &[]);
    let data = success("scenario", &["--all", "--content", arg(&empty)]);
    assert_eq!(data["scenarios"], json!([]));
    let run = ferro(&["scenario", "--all", "--content", arg(&empty)]);
    assert_eq!(code(&run), Some(0));
    assert!(
        stdout(&run).starts_with("no scenarios to run\n"),
        "{}",
        stdout(&run)
    );
}

#[test]
fn a_scenario_outside_the_content_folder_uses_the_games_content() {
    let dir = temp_dir("ferro_scenario", "outside");
    write(&dir, "quick check.ron", SPAWNS);
    let file = dir.join("quick check.ron");
    let out = out_dir("outside");
    let data = success("scenario", &[arg(&file), "--out", arg(&out)]);
    let entry = &data["scenarios"][0];
    assert_eq!(entry["name"], "quick check");
    assert_eq!(entry["file"], arg(&file).replace('\\', "/"));
    assert_eq!(entry["outcome"], "passed");
    assert!(
        out.join("scenarios")
            .join("quick check")
            .join("report.json")
            .is_file()
    );
}

#[test]
fn missing_files_and_bad_arguments_are_user_errors() {
    let doc = envelope(1, &["scenario", "scenarios/range_spawn.ron"]);
    assert_eq!(doc["error"]["kind"], "not_found");
    let message = doc["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("did you mean `scenarios/range_spawns.ron`?"),
        "{message}"
    );
    // Not a content path and not a file on disk: why it is not a content path.
    for (arg, why) in [
        (
            "scenarios\\range_spawns.ron",
            "asset path `scenarios\\range_spawns.ron` uses `\\`; use forward slashes",
        ),
        (
            "./scenarios/range_spawns.ron",
            "asset path `./scenarios/range_spawns.ron` must not contain `.`, `..` or empty \
             segments",
        ),
    ] {
        let doc = envelope(1, &["scenario", arg]);
        assert_eq!(doc["error"]["kind"], "not_found", "{arg}");
        let message = doc["error"]["message"].as_str().expect("message");
        assert!(message.ends_with(why), "{arg}: {message}");
    }
    for args in [
        vec!["scenario"],
        vec!["scenario", "scenarios/range_spawns.ron", "--all"],
    ] {
        let doc = envelope(1, &args);
        assert_eq!(doc["error"]["kind"], "usage", "{args:?}");
    }
    let dir = temp_dir("ferro_scenario", "out_is_a_file");
    write(&dir, "taken", "a file");
    let doc = envelope(
        1,
        &[
            "scenario",
            "scenarios/range_spawns.ron",
            "--out",
            arg(&dir.join("taken")),
        ],
    );
    assert_eq!(doc["error"]["kind"], "io", "{doc}");
}

/// The bytes of every file of `dir` whose content does not depend on time, by name.
fn stable_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
        .expect("a scenario folder")
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| {
            let name = entry.file_name();
            name != "run.json" && name != "metrics.jsonl"
        })
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, fs::read(entry.path()).expect("a run file"))
        })
        .collect();
    files.sort();
    files
}

#[test]
fn two_runs_write_the_same_reports_and_run_files() {
    let first = out_dir("twice_a");
    let second = out_dir("twice_b");
    for out in [&first, &second] {
        success("scenario", &["--all", "--out", arg(out)]);
    }
    for (name, _) in EXAMPLES {
        let a = stable_files(&first.join("scenarios").join(name));
        let b = stable_files(&second.join("scenarios").join(name));
        let listed: Vec<&str> = a.iter().map(|(file, _)| file.as_str()).collect();
        assert!(listed.contains(&"report.json"), "{listed:?}");
        assert!(listed.contains(&"snapshot_0.json"), "{listed:?}");
        assert_eq!(a.len(), b.len(), "{name}");
        for ((file, bytes), (_, other)) in a.iter().zip(&b) {
            assert!(bytes == other, "{name}/{file} differs between two runs");
        }
    }
}
