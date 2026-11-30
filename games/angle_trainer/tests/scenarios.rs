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
/// camera are in the state (ADR-0113); again with the player's shot effects of M8, a registered
/// component whose gunshot request takes an event number at every shot (ADR-0156); again with the
/// game in a window: the eye's `AudioListener` (ADR-0179), the player's `Feedback` (ADR-0178) and
/// the sounds' requests, which are events of the world (ADR-0063); and with the bots' highlight
/// and the fall of the dead bots (ADR-0180). The scenarios on `scenes/fps_course.ron` also
/// changed with the course's light probes, its `Environment` gaining `probes` and
/// `probe_volume` (ADR-0192).
const FINAL_HASHES: &[(&str, &str)] = &[
    ("body_shot_does_not_kill", "2531e4ca394d14be"),
    ("bot_dies_to_headshot", "605971f80213dc6e"),
    ("bot_kills_passive_player", "314ba219b4b0c926"),
    ("dead_bot_falls", "06c4d2ab0ab10545"),
    ("dead_player_stays", "06a05f7deb983bed"),
    ("fire_interval_and_reload", "cf2b1a2e6e195e73"),
    ("m8_shot_effects", "12be3869bedd90a3"),
    ("peek_hold", "a9093c8b6b9431e4"),
    ("peek_jiggle", "de58bcf52373a22e"),
    ("peek_shoulder", "0e8e346bc75beb8a"),
    ("peek_wide", "2513276e689e53d0"),
    ("preset_easy", "998a5df602abea61"),
    ("preset_hard", "49ba7212548b8a1e"),
    ("preset_medium", "a4e2383c51dab0e5"),
    ("preset_pro", "640c5628f4936eed"),
    ("round_first_tick", "82d56bbc513ec93c"),
    ("stats_scripted_kill", "c15ba4076e63c19d"),
    ("window_session", "8f1d0e422dadf958"),
];

/// The multi-round session (ADR-0175), run twice by its own test.
const SESSION: &str = "scenarios/standard_session.ron";

/// State hash at the end of [`SESSION`]; Windows and Linux must agree.
const SESSION_HASH: &str = "e135b6e951101b4a";

/// Hash of the per-tick hashes of [`SESSION`]; Windows and Linux must agree.
const SESSION_CHAIN: &str = "c062aad50284e471";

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
        "m8_shot_effects",
        "stats_scripted_kill",
        "preset_easy",
        "preset_medium",
        "preset_hard",
        "preset_pro",
        "round_first_tick",
        "dead_bot_falls",
        "dead_player_stays",
        "window_session",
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
