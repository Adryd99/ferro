//! The game's files in a scenario run (ADR-0176, ADR-0194): with an output folder the runner
//! asks the game for its files after a tick in which one of its sessions ended and when the run
//! ends, writes them as `<folder>/tick-<N>.<extension>` and lists them in `run.json`; without one
//! it writes nothing.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_app::{AppBuilder, Game, GameFile, OutputReason};
use ferro_core::{ContentRoot, SimTime, Tick};
use ferro_ecs::World;
use ferro_testkit::runner::{self, RunnerOptions};
use ferro_testkit::scenario::{Scenario, ScenarioOutcome};

/// A session of the game ends in tick 4: the clock reads 5 after it.
fn session_ended(world: &World) -> bool {
    world.resource::<SimTime>().tick == Tick(5)
}

/// One text file naming why and when it was asked for.
fn output(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    let tick = world.resource::<SimTime>().tick.0;
    Ok(vec![GameFile {
        folder: "sessions".to_owned(),
        extension: "txt".to_owned(),
        bytes: format!("{reason:?} after {tick} ticks\n").into_bytes(),
    }])
}

fn setup(builder: &mut AppBuilder) {
    let hooks = builder.hooks_mut();
    hooks.session_ended = Some(session_ended);
    hooks.output = Some(output);
}

/// A game whose only content is its hooks.
const GAME: Game = Game {
    name: "sessions",
    description: "a game that ends a session in tick 4 and writes a file for it",
    content_dir: "unused: the tests pass their own content root",
    setup,
};

const SCENARIO: &str = r#"Scenario(
    scene: "scenes/empty.ron",
    seed: 1,
    run_ticks: 10,
    expect: [NoErrors],
)"#;

/// A fresh folder under cargo's temporary directory for integration tests.
fn temp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("runner_game_files")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create the folder");
    dir
}

fn content(dir: &Path) -> ContentRoot {
    let scenes = dir.join("scenes");
    fs::create_dir_all(&scenes).expect("scenes folder");
    fs::write(scenes.join("empty.ron"), "Scene(entities: [])").expect("scene");
    ContentRoot::new(dir)
}

fn options(out_dir: Option<PathBuf>) -> RunnerOptions {
    RunnerOptions {
        file: "scenarios/sessions.ron".to_owned(),
        out_dir,
        command: vec!["ferro".to_owned(), "scenario".to_owned()],
    }
}

#[test]
fn the_runner_writes_the_games_files_with_an_output_folder() {
    let dir = temp_dir("written");
    let root = content(&dir.join("content"));
    let scenario = Scenario::parse(SCENARIO, "scenarios/sessions.ron").expect("a scenario");
    let out = dir.join("out");
    let run = runner::run(&GAME, &root, &scenario, &options(Some(out.clone()))).expect("runs");
    assert_eq!(run.result.outcome, ScenarioOutcome::Passed);
    let read = |name: &str| fs::read_to_string(out.join(name)).expect("written");
    assert_eq!(read("sessions/tick-5.txt"), "SessionEnded after 5 ticks\n");
    assert_eq!(read("sessions/tick-10.txt"), "RunEnded after 10 ticks\n");
    for file in ["sessions/tick-5.txt", "sessions/tick-10.txt"] {
        assert!(
            run.run.files.iter().any(|f| f == file),
            "{:?}",
            run.run.files
        );
        assert!(run.files.iter().any(|f| f == file), "{:?}", run.files);
    }
    let listed = fs::read_to_string(out.join("run.json")).expect("run.json");
    assert!(listed.contains("sessions/tick-5.txt"), "{listed}");

    // Another run in the same folder keeps the files of the first.
    let again = runner::run(&GAME, &root, &scenario, &options(Some(out.clone()))).expect("runs");
    assert!(
        again.run.files.iter().any(|f| f == "sessions/tick-5-2.txt"),
        "{:?}",
        again.run.files
    );
    assert_eq!(read("sessions/tick-5.txt"), "SessionEnded after 5 ticks\n");
}

#[test]
fn without_an_output_folder_nothing_is_written() {
    let dir = temp_dir("not_written");
    let root = content(&dir.join("content"));
    let scenario = Scenario::parse(SCENARIO, "scenarios/sessions.ron").expect("a scenario");
    let run = runner::run(&GAME, &root, &scenario, &options(None)).expect("runs");
    assert_eq!(run.result.outcome, ScenarioOutcome::Passed);
    assert!(run.files.is_empty(), "{:?}", run.files);
    let entries: Vec<_> = fs::read_dir(&dir)
        .expect("the folder")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(entries, ["content"], "only the content folder");
}
