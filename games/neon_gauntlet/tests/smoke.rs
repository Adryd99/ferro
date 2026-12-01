//! Smoke test of the game created by `ferro new`: the empty scene loads and runs.

use ferro_app::{RunOptions, run_headless};
use ferro_core::AssetPath;

use neon_gauntlet::GAME;

#[test]
fn the_empty_scene_loads_and_runs() {
    let scene = AssetPath::parse("scenes/empty.ron").expect("a content path");
    let mut built = GAME
        .scene_app(&GAME.content_root(), &scene, None)
        .expect("the empty scene loads");
    let options = RunOptions {
        ticks: 128,
        ..RunOptions::default()
    };
    let report = run_headless(&mut built.app, &options).expect("no output files");
    assert!(report.completed, "{:?}", report.failure());
}
