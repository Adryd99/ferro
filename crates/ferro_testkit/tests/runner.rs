//! The scenario runner (ADR-0160) on a small test game: the state at a tick, the event log,
//! errors and early stops, skipped screenshots, the files of a run and the determinism of two
//! runs.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_app::{AppBuilder, Game, Phase};
use ferro_core::{ContentRoot, SimTime};
use ferro_ecs::{Component, Entity, Event, World};
use ferro_testkit::runner::{
    self, REPORT_JSON, RunnerError, RunnerOptions, SHOTS_NOT_REQUESTED, ScenarioResult, ScenarioRun,
};
use ferro_testkit::scenario::{Outcome, Scenario, ScenarioOutcome, ShotStatus};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Counts up by one every tick.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Counter {
    value: u32,
}

/// Makes the `fragile` system panic at a tick.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Fragile {
    panic_at: u64,
}

/// Makes the `bad_command` system despawn an entity that does not exist at a tick.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct BadCommand {
    at: u64,
}

/// Sent when a counter reaches a multiple of 10.
#[derive(Event, Serialize, JsonSchema, Clone, Debug, PartialEq)]
struct Milestone {
    #[event(entity)]
    counter: Entity,
    value: u32,
}

fn count(world: &mut World) {
    let mut reached = Vec::new();
    for (entity, counter) in &mut world.query::<&mut Counter>() {
        counter.value += 1;
        if counter.value.is_multiple_of(10) {
            reached.push((entity, counter.value));
        }
    }
    for (counter, value) in reached {
        world.send_event(Milestone { counter, value });
    }
}

fn fragile(world: &mut World) {
    let tick = world.resource::<SimTime>().tick.0;
    let doomed = world
        .query::<&Fragile>()
        .iter()
        .any(|(_, fragile)| fragile.panic_at == tick);
    assert!(!doomed, "fragile broke at tick {tick}");
}

fn bad_command(world: &mut World) {
    let tick = world.resource::<SimTime>().tick.0;
    let due = world
        .query::<&BadCommand>()
        .iter()
        .any(|(_, bad)| bad.at == tick);
    if due {
        world.commands().despawn(Entity::from_raw(99, 0));
    }
}

fn setup(builder: &mut AppBuilder) {
    builder
        .register::<Counter>()
        .register::<Fragile>()
        .register::<BadCommand>()
        .register_event::<Milestone>()
        .add_system(Phase::Gameplay, "count", count)
        .add_system(Phase::Gameplay, "fragile", fragile)
        .add_system(Phase::Gameplay, "bad_command", bad_command);
}

/// The test game; its own content folder is only used by `run_file`.
const GAME: Game = Game {
    name: "counting",
    description: "counters for the runner tests",
    content_dir: concat!(env!("CARGO_TARGET_TMPDIR"), "/runner_game/content"),
    setup,
};

const SCENES: [(&str, &str); 3] = [
    (
        "scenes/count.ron",
        r#"Scene(seed: 3, entities: [
            (name: "counter", components: { "Counter": (value: 0) }),
            (name: "other", components: { "Counter": (value: 100) }),
        ])"#,
    ),
    (
        "scenes/fragile.ron",
        r#"Scene(entities: [
            (name: "counter", components: { "Counter": (value: 0) }),
            (name: "fragile", components: { "Fragile": (panic_at: 5) }),
        ])"#,
    ),
    (
        "scenes/commands.ron",
        r#"Scene(entities: [
            (name: "counter", components: { "Counter": (value: 0) }),
            (name: "bad", components: { "BadCommand": (at: 2) }),
        ])"#,
    ),
];

/// A fresh folder under cargo's temporary directory for integration tests.
fn temp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("runner")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create the folder");
    dir
}

/// A content folder with the test scenes.
fn content(dir: &Path) -> ContentRoot {
    for (file, text) in SCENES {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().expect("a folder")).expect("create the folder");
        fs::write(path, text).expect("write the scene");
    }
    ContentRoot::new(dir)
}

fn scenario(text: &str) -> Scenario {
    Scenario::parse(text, "scenarios/test.ron").expect("a valid scenario")
}

fn options(out_dir: Option<PathBuf>) -> RunnerOptions {
    RunnerOptions {
        file: "scenarios/test.ron".to_owned(),
        out_dir,
        command: vec!["ferro".to_owned(), "scenario".to_owned()],
    }
}

/// Runs `text` on the test game with the scenes in `name`'s content folder.
fn run(name: &str, text: &str, out: bool) -> Result<ScenarioRun, RunnerError> {
    let dir = temp_dir(name);
    let root = content(&dir.join("content"));
    let out_dir = out.then(|| dir.join("out"));
    runner::run(&GAME, &root, &scenario(text), &options(out_dir))
}

const COUNTING: &str = r#"Scenario(
    scene: "scenes/count.ron",
    seed: 11,
    run_ticks: 30,
    expect: [
        At(tick: 0, entity: "counter", check: "Counter.value == 1"),
        At(tick: 9, entity: "counter", check: "Counter.value == 10 && Counter.value < 11"),
        At(tick: 9, entity: "other", check: "Counter.value == 110"),
        Event(kind: "Milestone", entity: "counter", within_ticks: (9, 9)),
        Event(kind: "Spawned", entity: "other", within_ticks: (0, 0)),
        NoErrors,
    ],
    shots: [5],
)"#;

#[test]
fn the_state_at_a_tick_is_the_world_after_that_tick() {
    let run = run("counting", COUNTING, false).expect("the scenario runs");
    let result = &run.result;
    assert_eq!(result.outcome, ScenarioOutcome::Passed, "{}", result.report);
    assert!(result.report.passed);
    assert_eq!(result.report.counts.passed, 6);
    assert_eq!(
        (result.seed, result.run_ticks, result.completed_ticks),
        (11, 30, 30)
    );
    assert_eq!(result.scene.path(), "scenes/count.ron");
    assert_eq!(result.final_hash, run.run.final_hash);
    assert!(result.final_hash.is_some());
    // Only the ticks of `At`, with every named entity and its components.
    let ticks: Vec<u64> = run.record.snapshots.iter().map(|s| s.tick).collect();
    assert_eq!(ticks, [0, 9]);
    let counter = &run.record.snapshots[0].entities["counter"];
    assert_eq!(counter["Counter"], json!({"value": 1}));
    assert!(
        counter.get("Transform").is_some(),
        "every scene entity has one"
    );
    assert!(counter.get("Name").is_none(), "the name is the key");
    // The hash of every tick, for the tick-by-tick determinism check.
    assert_eq!(run.run.hashes.len(), 30);
    assert_eq!(run.run.seed, 11);
    let at = &result.report.expectations[1];
    assert_eq!(at.tick, Some(9));
    assert_eq!(
        at.message,
        "`Counter.value == 10 && Counter.value < 11` holds for `counter` at tick 9 \
         (Counter.value = 10)"
    );
    assert!(run.files.is_empty(), "no output directory");
}

#[test]
fn events_are_the_lines_of_the_event_log() {
    let run = run("events", COUNTING, false).expect("the scenario runs");
    let events = &run.record.events;
    // The spawns of the scene belong to tick 0 (ADR-0013), then a milestone every 10 counts.
    let spawned: Vec<(u64, Option<&str>)> = events
        .iter()
        .filter(|e| e.kind == "Spawned")
        .map(|e| (e.tick, e.entity.as_deref()))
        .collect();
    assert_eq!(spawned, [(0, Some("counter")), (0, Some("other"))]);
    let milestones: Vec<(u64, Option<&str>)> = events
        .iter()
        .filter(|e| e.kind == "Milestone")
        .map(|e| (e.tick, e.entity.as_deref()))
        .collect();
    assert_eq!(
        milestones,
        [
            (9, Some("counter")),
            (9, Some("other")),
            (19, Some("counter")),
            (19, Some("other")),
            (29, Some("counter")),
            (29, Some("other"))
        ]
    );
    let first = &events[0];
    assert!(first.fields.contains_key("seq") && first.fields.contains_key("entity_id"));
    let found = &run.result.report.expectations[3];
    assert_eq!(found.tick, Some(9));
    assert_eq!(
        found.actual.as_ref().map(|a| a["data"]["value"].clone()),
        Some(json!(10))
    );
}

#[test]
fn screenshots_are_skipped_with_the_reason_never_taken() {
    let run = run("shots", COUNTING, false).expect("the scenario runs");
    let shots = &run.result.report.shots;
    assert_eq!(shots.len(), 1);
    assert_eq!((shots[0].tick, shots[0].status), (5, ShotStatus::Skipped));
    assert_eq!(shots[0].reason.as_deref(), Some(SHOTS_NOT_REQUESTED));
    assert!(run.record.shots.is_empty());
    assert_eq!(run.result.report.skipped_shots(), 1);
    let text = run.result.report.to_string();
    assert!(
        text.starts_with("6 passed, 0 failed, 0 errors; 1 screenshot skipped"),
        "{text}"
    );
    assert!(text.contains("screenshot at tick 5 skipped: "), "{text}");
}

#[test]
fn a_false_check_fails_with_the_values_found() {
    let run = run(
        "failing",
        r#"Scenario(scene: "scenes/count.ron", seed: 1, run_ticks: 12, expect: [
            At(tick: 9, entity: "counter", check: "Counter.value == 11"),
            At(tick: 9, entity: "nobody", check: "Counter.value == 1"),
            Event(kind: "Milestone", entity: "counter", within_ticks: (0, 5)),
        ])"#,
        false,
    )
    .expect("the scenario runs");
    let report = &run.result.report;
    assert_eq!(run.result.outcome, ScenarioOutcome::Failed);
    assert_eq!(
        (
            report.counts.passed,
            report.counts.failed,
            report.counts.errors
        ),
        (0, 3, 0)
    );
    assert_eq!(
        report.expectations[0].message,
        "`Counter.value == 11` is false for `counter` at tick 9 (Counter.value = 10)"
    );
    assert_eq!(
        report.expectations[0].actual,
        Some(json!({"Counter.value": 10}))
    );
    assert_eq!(
        report.expectations[1].message,
        "entity `nobody` does not exist at tick 9 (entities: counter, other)"
    );
    assert!(
        report.expectations[2].message.starts_with(
            "no `Milestone` event on `counter` within ticks 0..=5; `Milestone` events: tick 9"
        ),
        "{}",
        report.expectations[2].message
    );
}

#[test]
fn a_panic_stops_the_run_and_fails_the_scenario() {
    let run = run(
        "panic",
        r#"Scenario(scene: "scenes/fragile.ron", seed: 2, run_ticks: 20, expect: [
            At(tick: 3, entity: "counter", check: "Counter.value == 4"),
            At(tick: 10, entity: "counter", check: "Counter.value == 11"),
            Event(kind: "Milestone", entity: "counter"),
            NoErrors,
        ])"#,
        false,
    )
    .expect("the scenario runs");
    let result = &run.result;
    assert_eq!(result.outcome, ScenarioOutcome::Failed);
    assert_eq!((result.completed_ticks, result.final_hash), (5, None));
    let outcomes: Vec<Outcome> = result
        .report
        .expectations
        .iter()
        .map(|e| e.outcome)
        .collect();
    assert_eq!(
        outcomes,
        [
            Outcome::Passed,
            Outcome::Failed,
            Outcome::Failed,
            Outcome::Failed
        ]
    );
    assert_eq!(
        result.report.expectations[1].message,
        "no state at tick 10: the run stopped at tick 5: system `fragile` panicked: fragile \
         broke at tick 5"
    );
    assert!(
        result.report.expectations[2]
            .message
            .ends_with("(the run stopped at tick 5)"),
        "{}",
        result.report.expectations[2].message
    );
    let stop = result.report.stopped.as_ref().expect("the stop");
    assert_eq!(stop.tick, Some(5));
    assert_eq!(run.record.stopped_at, Some(5));
    assert_eq!(run.record.errors.len(), 1);

    // Even when every expectation holds, a run that stopped does not pass.
    let early = self::run(
        "panic_early",
        r#"Scenario(scene: "scenes/fragile.ron", seed: 2, run_ticks: 20, expect: [
            At(tick: 3, entity: "counter", check: "Counter.value == 4"),
        ])"#,
        false,
    )
    .expect("the scenario runs");
    assert_eq!(early.result.report.counts.passed, 1);
    assert!(!early.result.report.passed);
    assert_eq!(early.result.outcome, ScenarioOutcome::Failed);
    assert!(
        early
            .result
            .report
            .to_string()
            .contains("\nthe run stopped at tick 5: system `fragile` panicked"),
        "{}",
        early.result.report
    );
}

#[test]
fn failed_commands_are_run_errors_and_the_run_goes_on() {
    let run = run(
        "commands",
        r#"Scenario(scene: "scenes/commands.ron", seed: 2, run_ticks: 6, expect: [
            At(tick: 5, entity: "counter", check: "Counter.value == 6"),
            NoErrors,
        ])"#,
        false,
    )
    .expect("the scenario runs");
    let report = &run.result.report;
    assert_eq!(report.expectations[0].outcome, Outcome::Passed);
    let errors = &report.expectations[1];
    assert_eq!(errors.outcome, Outcome::Failed);
    assert_eq!(errors.tick, Some(2));
    assert!(
        errors
            .message
            .starts_with("1 error(s), the first at tick 2: command #0 (despawn 99v0)"),
        "{}",
        errors.message
    );
    assert_eq!(run.result.completed_ticks, 6);
    assert!(report.stopped.is_none());
}

/// The files of a run, by name.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("the output folder")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn the_run_files_snapshots_and_report_are_written() {
    let dir = temp_dir("files");
    let root = content(&dir.join("content"));
    let out = dir.join("out");
    fs::create_dir_all(&out).expect("create the output folder");
    fs::write(out.join("snapshot_99.json"), "{}").expect("a stale snapshot");
    fs::write(out.join("notes.txt"), "mine").expect("a file of the user");
    let run = runner::run(
        &GAME,
        &root,
        &scenario(COUNTING),
        &options(Some(out.clone())),
    )
    .expect("the scenario runs");
    assert_eq!(
        run.files,
        [
            "events.jsonl",
            "hashes.jsonl",
            "metrics.jsonl",
            "report.json",
            "run.json",
            "snapshot.json",
            "snapshot_0.json",
            "snapshot_9.json"
        ]
    );
    let mut on_disk = files(&out);
    on_disk.retain(|name| name != "notes.txt");
    assert_eq!(on_disk, run.files, "the stale snapshot is gone");
    // The snapshots are those of `ferro inspect --out`: `ferro diff` and `sim --from` read them.
    let state = ferro_ecs::Snapshot::load(&out.join("snapshot_9.json")).expect("a snapshot");
    let counter = state.entity("counter").expect("the counter");
    assert_eq!(counter.components["Counter"], json!({"value": 10}));
    let report: ScenarioResult =
        serde_json::from_str(&fs::read_to_string(out.join(REPORT_JSON)).expect("report.json"))
            .expect("a scenario result");
    assert_eq!(report, run.result);
    let hashes = fs::read_to_string(out.join("hashes.jsonl")).expect("hashes");
    assert_eq!(hashes.lines().count(), 30, "one hash per tick");
}

#[test]
fn two_runs_give_the_same_result_and_files() {
    let first = temp_dir("twice_a");
    let second = temp_dir("twice_b");
    let mut results = Vec::new();
    for dir in [&first, &second] {
        let root = content(&dir.join("content"));
        let run = runner::run(
            &GAME,
            &root,
            &scenario(COUNTING),
            &options(Some(dir.join("out"))),
        )
        .expect("the scenario runs");
        results.push(run);
    }
    assert_eq!(results[0].result, results[1].result);
    assert_eq!(results[0].run.hashes, results[1].run.hashes);
    for name in [
        "events.jsonl",
        "hashes.jsonl",
        "report.json",
        "snapshot.json",
        "snapshot_0.json",
        "snapshot_9.json",
    ] {
        let read = |dir: &Path| fs::read(dir.join("out").join(name)).expect("a run file");
        assert_eq!(
            read(&first),
            read(&second),
            "{name} differs between two runs"
        );
    }
}

#[test]
fn an_app_built_without_the_input_of_its_scenario_is_refused() {
    let dir = temp_dir("run_app_input");
    let root = content(&dir);
    for (input, named) in [
        (
            r#"Script([(tick: 0, action: Fire)])"#,
            "a script of 1 step(s)",
        ),
        (
            r#"Recording("recordings/peek.input.ron")"#,
            "the recording `recordings/peek.input.ron`",
        ),
    ] {
        let text = format!(
            r#"Scenario(scene: "scenes/count.ron", seed: 1, run_ticks: 5, input: {input})"#
        );
        let scripted = scenario(&text);
        let mut app = GAME
            .scene_app(&root, &scripted.scene, Some(1))
            .expect("app")
            .app;
        let error = runner::run_app(&mut app, &scripted, &options(None)).expect_err("refused");
        let RunnerError::App(message) = &error else {
            panic!("expected an app error, found {error:?}");
        };
        assert!(message.contains(named), "{message}");
        assert!(
            message.contains("`runner::run` builds the app with it"),
            "{message}"
        );
    }
}

#[test]
fn invalid_scenarios_missing_scenes_and_wrong_apps_are_errors() {
    let error = run(
        "invalid",
        r#"Scenario(scene: "scenes/count.ron", seed: 1, run_ticks: 5, expect: [
            At(tick: 5, entity: "counter", check: "Counter.value == 1"),
        ])"#,
        false,
    )
    .expect_err("tick outside the run");
    let RunnerError::Invalid { diagnostics, .. } = &error else {
        panic!("expected an invalid scenario, found {error:?}");
    };
    assert_eq!(diagnostics[0].field.as_deref(), Some("expect[0].tick"));
    assert_eq!(diagnostics[0].file.as_deref(), Some("scenarios/test.ron"));

    let error = run(
        "missing_scene",
        r#"Scenario(scene: "scenes/cuont.ron", seed: 1, run_ticks: 5)"#,
        false,
    )
    .expect_err("no such scene");
    let RunnerError::Scene { diagnostics, .. } = &error else {
        panic!("expected a scene error, found {error:?}");
    };
    assert!(
        diagnostics[0]
            .message
            .contains("did you mean `scenes/count.ron`?"),
        "{}",
        diagnostics[0]
    );

    let dir = temp_dir("wrong_app");
    let root = content(&dir);
    let counting = scenario(COUNTING);
    let path = counting.scene.clone();
    let mut other_seed = GAME.scene_app(&root, &path, Some(12)).expect("app").app;
    let error =
        runner::run_app(&mut other_seed, &counting, &options(None)).expect_err("another seed");
    assert!(error.to_string().contains("seed 12"), "{error}");
    let mut started = GAME.scene_app(&root, &path, Some(11)).expect("app").app;
    started.tick();
    let error = runner::run_app(&mut started, &counting, &options(None)).expect_err("ran");
    assert!(error.to_string().contains("already run 1 ticks"), "{error}");
    let mut fresh = GAME.scene_app(&root, &path, Some(11)).expect("app").app;
    let run = runner::run_app(&mut fresh, &counting, &options(None)).expect("a fresh app");
    assert_eq!(run.result.outcome, ScenarioOutcome::Passed);
}

#[test]
fn a_game_runs_its_own_scenario_files() {
    let root = PathBuf::from(GAME.content_dir);
    let _ = fs::remove_dir_all(&root);
    content(&root);
    let file = root.join("scenarios/counting.ron");
    fs::create_dir_all(file.parent().expect("a folder")).expect("create the folder");
    fs::write(&file, COUNTING).expect("write the scenario");
    let run = runner::run_file(&GAME, "scenarios/counting.ron").expect("the scenario runs");
    run.result.report.assert_passed();
    assert_eq!(run.result.file, "scenarios/counting.ron");
    let error = runner::run_file(&GAME, "scenarios/countnig.ron").expect_err("no such file");
    assert!(
        error
            .to_string()
            .contains("did you mean `scenarios/counting.ron`?"),
        "{error}"
    );
}
