//! Determinism of the loop (design §4, §11 M1): the arena demo, run twice for 10,000 ticks
//! with the same seed, has the same state hash at every tick; another seed diverges.

use std::num::NonZeroU64;

use ferro_app::demo::arena;
use ferro_app::{RunOptions, RunReport, TickHash, run_headless};

/// Runs the arena for `ticks` ticks with `seed`, hashing every tick.
fn run(seed: u64, ticks: u64) -> RunReport {
    let mut app = arena::SCENE.build(Some(seed)).expect("the arena builds");
    let options = RunOptions {
        ticks,
        hash_every: NonZeroU64::new(1),
        ..RunOptions::default()
    };
    let report = run_headless(&mut app, &options).expect("no output files, no I/O");
    assert!(report.completed, "{:?}", report.failure());
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    report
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
        Some("96cf59543670ae08")
    );
}

#[test]
fn another_seed_diverges_from_the_first_tick() {
    let base = run(arena::SEED, 1_000);
    let other = run(arena::SEED + 1, 1_000);
    assert_eq!(
        first_divergence(&base.hashes, &other.hashes),
        Some(0),
        "the seed is part of the state (WorldRng)"
    );
    let differing = base
        .hashes
        .iter()
        .zip(&other.hashes)
        .filter(|(a, b)| a.hash != b.hash)
        .count();
    assert_eq!(differing, 1_000, "every tick differs");
    assert_ne!(base.events, 0);
}

#[test]
fn ticks_can_be_split_across_runs() {
    // Running 600 + 400 ticks gives the same states as 1,000 ticks in one go: the runner
    // keeps no state of its own between calls.
    let whole = run(arena::SEED, 1_000);
    let mut app = arena::SCENE.build(None).expect("build");
    let options = |ticks| RunOptions {
        ticks,
        hash_every: NonZeroU64::new(1),
        ..RunOptions::default()
    };
    let first = run_headless(&mut app, &options(600)).expect("run");
    let rest = run_headless(&mut app, &options(400)).expect("run");
    assert_eq!(
        rest.hashes.first().map(|line| line.tick.0),
        Some(600),
        "ticks are numbered from the world clock, not per run"
    );
    let split: Vec<TickHash> = first.hashes.into_iter().chain(rest.hashes).collect();
    assert_eq!(split, whole.hashes);
}
