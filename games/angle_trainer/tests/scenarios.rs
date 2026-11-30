//! The trainer's scenarios run by the scenario runner in the game's own tests (ADR-0160,
//! ADR-0175): every file of `content/scenarios/` passes, the trainer's own ones end with their
//! pinned state hash (the same on Windows and Linux), and the multi-round session gives the same
//! hash at every tick in two runs.

use angle_trainer::GAME;
use ferro_core::{AssetPath, Hash64, StableHasher};
use ferro_testkit::Scenario;
use ferro_testkit::runner::{self, RunnerOptions, ScenarioRun, run_file};

/// The trainer's own scenarios with the hash of their final state: Windows and Linux must agree.
/// They change with the trainer's content and systems: run this test on both systems, then
/// update the table (the test prints the hashes it found). The three examples of the tooling
/// track (`bot_peeks_wide`, `headshot_on_course`, `range_spawns`) are pinned by the CLI's tests.
/// Every hash changed when the trainer met M3's runtime: the scene's `Environment` and the eye's
/// camera are in the state (ADR-0113); and again with the game in a window: the eye's
/// `AudioListener` (ADR-0179), the player's `Feedback` (ADR-0178) and the sounds' requests, which
/// are events of the world (ADR-0063).
const FINAL_HASHES: &[(&str, &str)] = &[
    ("body_shot_does_not_kill", "27c0420179d7ca2b"),
    ("bot_dies_to_headshot", "ed779d9c788dd1d8"),
    ("bot_kills_passive_player", "0238f112e3c2e14c"),
    ("fire_interval_and_reload", "395c75ae9cf2aa34"),
    ("peek_hold", "f3872ed5e8b179ab"),
    ("peek_jiggle", "8a725322d634b807"),
    ("peek_shoulder", "38af5cea79b5e05c"),
    ("peek_wide", "8b0d6a9efd7fe49a"),
    ("preset_easy", "b09b40da9a384954"),
    ("preset_hard", "62d673ef85f1490f"),
    ("preset_medium", "80c233dcd65a1fcb"),
    ("preset_pro", "8051258b50f81ced"),
    ("round_first_tick", "c69a0fca8e3d4cfb"),
    ("stats_scripted_kill", "d565e9b3d5f28072"),
];

/// The multi-round session (ADR-0175), run twice by its own test.
const SESSION: &str = "scenarios/standard_session.ron";

/// State hash at the end of [`SESSION`]; Windows and Linux must agree.
const SESSION_HASH: &str = "09a22c62b5b9915b";

/// Hash of the per-tick hashes of [`SESSION`]; Windows and Linux must agree.
const SESSION_CHAIN: &str = "1daf9da2470f6b1c";

/// Every scenario file of the trainer, in path order.
fn scenario_files() -> Vec<String> {
    let folder = AssetPath::parse("scenarios").expect("a valid path");
    GAME.content_root()
        .list(Some(&folder), Some("ron"))
        .expect("the scenarios are readable")
        .files
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The name of a scenario: its path under `scenarios/` without `.ron` (ADR-0160).
fn name(file: &str) -> &str {
    file.trim_start_matches("scenarios/")
        .trim_end_matches(".ron")
}

fn run(file: &str) -> ScenarioRun {
    run_file(&GAME, file).unwrap_or_else(|error| panic!("{file}: {error}"))
}

fn chain(run: &ScenarioRun) -> Hash64 {
    let mut hasher = StableHasher::new();
    for line in &run.run.hashes {
        hasher.write(line.hash.to_string().as_bytes());
    }
    hasher.finish()
}

#[test]
fn every_scenario_of_the_trainer_passes_with_its_final_state() {
    let mut found = Vec::new();
    // The multi-round session is long: its own test runs it (twice).
    for file in scenario_files().into_iter().filter(|file| file != SESSION) {
        let run = run(&file);
        assert!(
            run.result.report.passed,
            "{file} did not pass:\n{}",
            run.result.report
        );
        assert!(run.warnings.is_empty(), "{file}: {:?}", run.warnings);
        assert_eq!(run.result.completed_ticks, run.result.run_ticks, "{file}");
        let hash = run.result.final_hash.map(|hash| hash.to_string());
        found.push((name(&file).to_owned(), hash.unwrap_or_default()));
    }
    let table: String = found
        .iter()
        .map(|(name, hash)| format!("    (\"{name}\", \"{hash}\"),\n"))
        .collect();
    eprintln!("final hashes:\n{table}");
    for (name, hash) in FINAL_HASHES {
        let actual = found
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, hash)| hash.as_str());
        assert_eq!(actual, Some(*hash), "{name}; every hash:\n{table}");
    }
    for required in [
        "bot_dies_to_headshot",
        "peek_wide",
        "peek_jiggle",
        "peek_shoulder",
        "peek_hold",
        "bot_kills_passive_player",
        "body_shot_does_not_kill",
        "fire_interval_and_reload",
        "stats_scripted_kill",
        "preset_easy",
        "preset_medium",
        "preset_hard",
        "preset_pro",
        "round_first_tick",
    ] {
        assert!(
            FINAL_HASHES.iter().any(|(name, _)| *name == required),
            "{required} has a pinned hash"
        );
    }
}

#[test]
fn the_multi_round_session_is_the_same_twice() {
    let first = run(SESSION);
    assert!(
        first.result.report.passed,
        "{SESSION} did not pass:\n{}",
        first.result.report
    );
    assert!(first.warnings.is_empty(), "{:?}", first.warnings);
    let second = run(SESSION);
    assert_eq!(first.run.hashes.len() as u64, first.result.run_ticks);
    if let Some(at) = first
        .run
        .hashes
        .iter()
        .zip(&second.run.hashes)
        .position(|(a, b)| a != b)
    {
        panic!("the two runs differ from tick {at}");
    }
    assert_eq!(first.result, second.result, "the same report");
    let last = first.result.final_hash.map(|hash| hash.to_string());
    let chained = chain(&first);
    eprintln!("{SESSION}: final hash {last:?}, chain {chained}");
    assert_eq!(last.as_deref(), Some(SESSION_HASH));
    assert_eq!(chained.to_string(), SESSION_CHAIN);
}

/// The scenario of the standard session with a script that fires at the head of `bot_1` 10 ticks
/// after it shows in `fire_at`, run until `run_ticks`.
fn session_scenario(fire_at: &[u64], run_ticks: u64, expect: &str) -> String {
    let steps: String = fire_at
        .iter()
        .map(|tick| format!("        (tick: {tick}, look_at: \"bot_1/head\", action: Fire),\n"))
        .collect();
    format!(
        "Scenario(\n    scene: \"scenes/trainer_map.ron\",\n    seed: 9,\n    input: Script([\n{steps}    ]),\n    run_ticks: {run_ticks},\n    expect: [\n{expect}    ],\n)\n"
    )
}

/// Writes the script of [`SESSION`] (`cargo test -p angle_trainer --test scenarios -- --ignored
/// --nocapture`): round by round, the player shoots the bot's head 10 ticks after it shows, except
/// in every third round, where the bot is left to kill the player or the round times out. Run it
/// again when the map, the standard session, the medium preset or the trainer's systems change,
/// and copy the steps and the end of the session it prints into the scenario.
#[test]
#[ignore = "writes the script of the multi-round session scenario"]
fn generate_the_multi_round_session_script() {
    let root = GAME.content_root();
    let mut fire_at: Vec<u64> = Vec::new();
    for round in 1..=10_u64 {
        let text = session_scenario(&fire_at, 12_000, "");
        let scenario = Scenario::parse(&text, SESSION).unwrap_or_else(|error| panic!("{error}"));
        let options = RunnerOptions {
            file: SESSION.to_owned(),
            ..RunnerOptions::default()
        };
        let run = runner::run(&GAME, &root, &scenario, &options)
            .unwrap_or_else(|error| panic!("{error}"));
        let ended = run
            .record
            .events
            .iter()
            .find(|event| event.kind == "RoundEnded" && event.fields["data"]["round"] == round)
            .unwrap_or_else(|| panic!("round {round} never ended"));
        let data = &ended.fields["data"];
        let visible = data["stats"]["visible_at"].as_u64();
        eprintln!(
            "round {round}: {} {} at tick {}, visible at {visible:?}",
            data["peek"], data["outcome"], ended.tick
        );
        if round % 3 != 0
            && let Some(visible) = visible
        {
            fire_at.push(visible + 10);
        }
    }
    let text = session_scenario(&fire_at, 12_000, "");
    let scenario = Scenario::parse(&text, SESSION).unwrap_or_else(|error| panic!("{error}"));
    let options = RunnerOptions {
        file: SESSION.to_owned(),
        ..RunnerOptions::default()
    };
    let run =
        runner::run(&GAME, &root, &scenario, &options).unwrap_or_else(|error| panic!("{error}"));
    for event in run
        .record
        .events
        .iter()
        .filter(|e| e.kind == "SessionEnded")
    {
        eprintln!(
            "session ended at tick {}: {}",
            event.tick, event.fields["data"]
        );
    }
    println!("{}", session_scenario(&fire_at, 0, ""));
}
