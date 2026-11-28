//! The run files of ADR-0014, written by `run_headless` into an output directory.

use std::fs;
use std::num::NonZeroU64;
use std::path::PathBuf;

use ferro_app::demo::arena;
use ferro_app::output::{EVENTS_JSONL, HASHES_JSONL, METRICS_JSONL, RUN_JSON};
use ferro_app::{
    App, EventLine, IssueKind, MetricsLine, Phase, RunOptions, RunReport, TickHash, run_headless,
};
use ferro_core::SimTime;

/// A fresh directory under cargo's temporary directory for integration tests.
fn out_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("ferro_app_runs")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn lines<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Vec<T> {
    fs::read_to_string(path)
        .expect("the file exists")
        .lines()
        .map(|line| serde_json::from_str(line).expect("every line is one JSON object"))
        .collect()
}

fn options(ticks: u64, hash_every: Option<u64>, dir: &std::path::Path) -> RunOptions {
    RunOptions {
        ticks,
        hash_every: hash_every.and_then(NonZeroU64::new),
        out_dir: Some(dir.to_path_buf()),
        command: vec![
            "ferro".to_owned(),
            "sim".to_owned(),
            "builtin:arena".to_owned(),
        ],
        scene: arena::SCENE.id(),
    }
}

#[test]
fn a_run_writes_the_four_files() {
    let dir = out_dir("four_files");
    let mut app = arena::SCENE.build(None).expect("build");
    let report = run_headless(&mut app, &options(500, Some(100), &dir)).expect("run");
    assert!(report.completed);
    assert_eq!(
        report.files,
        ["events.jsonl", "hashes.jsonl", "metrics.jsonl", "run.json"]
    );

    // run.json is the report itself (hashes excepted).
    let text = fs::read_to_string(dir.join(RUN_JSON)).expect("run.json");
    let written: RunReport = serde_json::from_str(&text).expect("run.json parses");
    assert_eq!(
        written,
        RunReport {
            hashes: Vec::new(),
            ..report.clone()
        }
    );
    assert!(text.ends_with("}\n"));
    assert_eq!(written.command[0], "ferro");
    assert_eq!(written.scene, "builtin:arena");
    assert_eq!(written.ticks, 500);

    // hashes.jsonl: every 100th tick, the last one being the final hash.
    let hashes: Vec<TickHash> = lines(&dir.join(HASHES_JSONL));
    let ticks: Vec<u64> = hashes.iter().map(|h| h.tick.0).collect();
    assert_eq!(ticks, [99, 199, 299, 399, 499]);
    assert_eq!(hashes.last().map(|h| h.hash), report.final_hash);

    // events.jsonl: one line per logged event, in (tick, seq) order.
    let events: Vec<EventLine> = lines(&dir.join(EVENTS_JSONL));
    assert_eq!(events.len() as u64, report.events);
    assert!(
        events
            .windows(2)
            .all(|w| (w[0].tick, w[0].seq) < (w[1].tick, w[1].seq))
    );
    let kinds: std::collections::BTreeSet<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert!(
        kinds.is_superset(&["Shot", "Spawned"].into_iter().collect()),
        "{kinds:?}"
    );
    // The startup units are logged too, in tick 0, from the first sequence number on.
    assert_eq!(events.first().map(|e| (e.tick.0, e.seq)), Some((0, 0)));
    let startup = events
        .iter()
        .filter(|e| e.tick.0 == 0 && e.kind == "Spawned")
        .count();
    assert!(startup >= 12, "{startup} spawns in tick 0");
    let spawn = events
        .iter()
        .find(|e| e.kind == "Spawned")
        .expect("a spawn");
    assert_eq!(spawn.entity.as_deref(), Some("unit_1"), "names in `entity`");
    assert_eq!(
        spawn.data["entity"],
        spawn.entity_id.expect("the handle").to_string()
    );
    let shot = events.iter().find(|e| e.kind == "Shot").expect("a shot");
    assert!(
        shot.by.as_deref().is_some_and(|n| n.starts_with("unit_")),
        "the shooter's name in `by`: {shot:?}"
    );
    assert_eq!(
        shot.data["shooter"],
        shot.by_id.expect("the shooter").to_string()
    );

    // metrics.jsonl: one line per tick with every system that ran, in execution order.
    let metrics: Vec<MetricsLine> = lines(&dir.join(METRICS_JSONL));
    assert_eq!(metrics.len(), 500);
    let first: Vec<&str> = metrics[0].systems.keys().map(String::as_str).collect();
    assert_eq!(
        first,
        [
            "spawn_units",
            "reload",
            "fire",
            "integrate",
            "apply_damage",
            "age",
            "apply_commands"
        ]
    );
    assert!(metrics[99].hash_ns.is_some() && metrics[98].hash_ns.is_none());
    let events_per_tick: u64 = metrics.iter().map(|m| m.events).sum();
    assert_eq!(events_per_tick, report.events);
    assert_eq!(metrics[499].entities, report.entities);
}

#[test]
fn a_second_run_replaces_the_files_and_reproduces_events_and_hashes() {
    let dir = out_dir("rerun");
    let mut app = arena::SCENE.build(None).expect("build");
    run_headless(&mut app, &options(300, Some(1), &dir)).expect("run");
    let events = fs::read(dir.join(EVENTS_JSONL)).expect("events");
    let hashes = fs::read(dir.join(HASHES_JSONL)).expect("hashes");

    let mut again = arena::SCENE.build(None).expect("build");
    run_headless(&mut again, &options(300, Some(1), &dir)).expect("run");
    assert_eq!(fs::read(dir.join(EVENTS_JSONL)).expect("events"), events);
    assert_eq!(fs::read(dir.join(HASHES_JSONL)).expect("hashes"), hashes);

    // A shorter run without --hash-every leaves no line of the previous run behind.
    let mut short = arena::SCENE.build(None).expect("build");
    run_headless(&mut short, &options(10, None, &dir)).expect("run");
    let hashes: Vec<TickHash> = lines(&dir.join(HASHES_JSONL));
    assert_eq!(hashes.len(), 1);
    assert_eq!(hashes[0].tick.0, 9);
    let metrics: Vec<MetricsLine> = lines(&dir.join(METRICS_JSONL));
    assert_eq!(metrics.len(), 10);
}

#[test]
fn a_panicking_system_still_writes_run_json() {
    let dir = out_dir("panic");
    let mut builder = App::builder();
    builder.add_system(Phase::Gameplay, "explodes", |world| {
        if world.resource::<SimTime>().tick.0 == 5 {
            panic!("exploded on purpose");
        }
    });
    let mut app = builder.build().expect("build");
    let report = run_headless(&mut app, &options(20, None, &dir)).expect("run");
    assert!(!report.completed);
    let written: RunReport =
        serde_json::from_str(&fs::read_to_string(dir.join(RUN_JSON)).expect("run.json"))
            .expect("parse");
    assert!(!written.completed);
    assert_eq!(written.completed_ticks, 5);
    assert_eq!(written.final_hash, None);
    let failure = written.failure().expect("the cause");
    assert_eq!(failure.kind, IssueKind::Panic);
    assert_eq!(failure.system.as_deref(), Some("explodes"));
    assert_eq!(failure.tick.map(|t| t.0), Some(5));
    assert_eq!(failure.message, "exploded on purpose");
    let metrics: Vec<MetricsLine> = lines(&dir.join(METRICS_JSONL));
    assert_eq!(metrics.len(), 5, "the ticks that completed");
}

#[test]
fn an_unusable_output_directory_is_an_error() {
    let dir = out_dir("not_a_dir");
    fs::create_dir_all(dir.parent().expect("parent")).expect("parent dir");
    fs::write(&dir, "a file, not a directory").expect("file");
    let mut app = App::builder().build().expect("build");
    let error = run_headless(&mut app, &options(1, None, &dir)).expect_err("a file");
    assert!(
        error
            .to_string()
            .starts_with("cannot create the output directory"),
        "{error}"
    );
}
