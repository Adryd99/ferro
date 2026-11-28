//! Determinism of the loop (design §4, §11 M1): the arena demo, run twice for 10,000 ticks
//! with the same seed, has the same state hash at every tick; another seed diverges, in the
//! entities themselves and not only in the serialized seed.

use std::num::NonZeroU64;

use ferro_app::demo::arena;
use ferro_app::{App, RunOptions, RunReport, TickHash, run_headless};
use ferro_core::Hash64;

/// Options that hash every one of `ticks` ticks, without output files.
fn every_tick(ticks: u64) -> RunOptions {
    RunOptions {
        ticks,
        hash_every: NonZeroU64::new(1),
        ..RunOptions::default()
    }
}

/// Runs the arena for `ticks` ticks with `seed`, hashing every tick.
fn run(seed: u64, ticks: u64) -> RunReport {
    let mut app = arena::SCENE.build(Some(seed)).expect("the arena builds");
    let report = run_headless(&mut app, &every_tick(ticks)).expect("no output files, no I/O");
    assert!(report.completed, "{:?}", report.failure());
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    report
}

/// Hash of the entities of `app` alone: no resources (so not `WorldRng.seed`) and no
/// counters, only what the systems made of the random numbers.
fn entity_hash(app: &App) -> Hash64 {
    let snapshot = app.world().snapshot().expect("snapshot");
    let entities = serde_json::to_value(&snapshot.entities).expect("entities as JSON");
    Hash64::of(ferro_ecs::canonical_json(&entities).as_bytes())
}

/// The first tick at which two hash sequences differ.
fn first_divergence(a: &[TickHash], b: &[TickHash]) -> Option<usize> {
    a.iter().zip(b).position(|(x, y)| x != y)
}

#[test]
fn same_seed_same_hash_at_every_one_of_10_000_ticks() {
    let first = run(arena::SEED, 10_000);
    let second = run(arena::SEED, 10_000);
    assert_eq!(first.hashes.len(), 10_000);
    assert_eq!(second.hashes.len(), 10_000);
    if let Some(tick) = first_divergence(&first.hashes, &second.hashes) {
        panic!(
            "the runs diverge at tick {tick}: {} vs {}",
            first.hashes[tick].hash, second.hashes[tick].hash
        );
    }
    assert_eq!(first.final_hash, second.final_hash);
    assert_eq!(first.events, second.events);
    assert!(
        first.events > 1_000,
        "the demo must exercise events: {}",
        first.events
    );
    // Pinned final state of the demo: the same on Windows and Linux, because the demo uses
    // only basic f32 arithmetic (no libm functions). Changing the demo, the RNG or the
    // snapshot format changes this value: update it after checking both platforms.
    assert_eq!(
        first.final_hash.map(|hash| hash.to_string()).as_deref(),
        Some("13477c35397795eb")
    );
}

#[test]
fn another_seed_gives_other_entities() {
    let base = run(arena::SEED, 1_000);
    let other = run(arena::SEED + 1, 1_000);
    assert_eq!(
        first_divergence(&base.hashes, &other.hashes),
        Some(0),
        "the full state hash differs from the first tick"
    );
    // The seed itself is part of the state (`WorldRng.seed`), so the full hash would differ
    // even if the streams ignored it: compare the entities alone, right after the startup
    // spawns and after 1,000 ticks.
    let mut a = arena::SCENE.build(Some(arena::SEED)).expect("build");
    let mut b = arena::SCENE.build(Some(arena::SEED + 1)).expect("build");
    assert_ne!(entity_hash(&a), entity_hash(&b), "startup units differ");
    run_headless(&mut a, &every_tick(1_000)).expect("run");
    run_headless(&mut b, &every_tick(1_000)).expect("run");
    assert_ne!(entity_hash(&a), entity_hash(&b), "and so does the fight");
    assert_ne!(base.events, 0);
}

#[test]
fn ticks_can_be_split_across_runs() {
    // Running 600 + 400 ticks gives the same states as 1,000 ticks in one go: the runner
    // keeps no state of its own between calls, and logs every event exactly once.
    let whole = run(arena::SEED, 1_000);
    let mut app = arena::SCENE.build(None).expect("build");
    let first = run_headless(&mut app, &every_tick(600)).expect("run");
    let rest = run_headless(&mut app, &every_tick(400)).expect("run");
    assert_eq!(
        rest.hashes.first().map(|line| line.tick.0),
        Some(600),
        "ticks are numbered from the world clock, not per run"
    );
    assert_eq!(first.events + rest.events, whole.events);
    let split: Vec<TickHash> = first.hashes.into_iter().chain(rest.hashes).collect();
    assert_eq!(split, whole.hashes);
}
