//! Integration, determinism, HUD, hooks and scenario tests for Neon Gauntlet.

use ferro_app::{EngineOptions, OutputReason};
use ferro_core::{AssetPath, SimTime};
use ferro_ecs::With;
use ferro_input::InputControlled;
use ferro_testkit::{compare_hashes, runner};
use ferro_ui::Values;
use neon_gauntlet::{
    ArenaConfig, ArenaEnded, ArenaMode, ArenaPhase, ArenaState, DifficultyPreset, GAME, Health,
    RunSummary, hud, hurt, play,
};

#[test]
fn neon_arena_is_bit_deterministic_over_400_ticks() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/neon_arena.ron").expect("scene path");
    let run_hashes = || {
        let mut built = GAME
            .scene_app_with(&root, &scene, None, EngineOptions::default())
            .expect("neon_arena builds");
        let mut hashes = Vec::with_capacity(400);
        for _ in 0..400 {
            built.app.tick();
            hashes.push(built.app.world().state_hash().expect("state hash").0);
        }
        hashes
    };
    let run_a = run_hashes();
    let run_b = run_hashes();
    let report = compare_hashes(&run_a, &run_b);
    report.assert_deterministic();
}

#[test]
fn all_authored_scenarios_pass() {
    let root = GAME.content_root();
    let dir = AssetPath::parse("scenarios").expect("scenarios dir");
    let files = root
        .list(Some(&dir), Some("ron"))
        .expect("list scenarios")
        .files;
    assert_eq!(files.len(), 5, "expected 5 scenarios, found {:?}", files);
    for file in files {
        let run = runner::run_file(&GAME, file.path())
            .unwrap_or_else(|err| panic!("scenario {file} failed to load/run: {err}"));
        assert!(
            run.result.report.passed,
            "scenario `{file}` failed:\n{:#?}",
            run.result.report.expectations
        );
    }
}

#[test]
fn launch_hook_applies_mode_and_difficulty_and_hud_binds_cleanly() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/neon_arena.ron").expect("scene path");
    let mut built = GAME
        .scene_app_with(&root, &scene, None, EngineOptions::default())
        .expect("scene builds");

    // Verify settings hook parses settings.ron cleanly.
    let settings = neon_gauntlet::settings::live_settings(&root).expect("settings.ron valid");
    assert!(settings.fov_y_degrees.is_some());
    assert!(settings.crosshair.is_some());

    // Apply start menu launch choices (Blitz + Overdrive).
    let mut choices = Values::new();
    choices
        .set(play::MODE_CHOICE, "blitz")
        .set(play::DIFFICULTY_CHOICE, "overdrive");
    play::launch(built.app.world_mut(), &root, &choices).expect("launch hook succeeds");

    let arena = built
        .app
        .world()
        .query::<&ArenaConfig>()
        .entities()
        .into_iter()
        .next()
        .expect("arena entity");
    let cfg = built
        .app
        .world()
        .get::<ArenaConfig>(arena)
        .expect("arena config");
    assert_eq!(cfg.mode, ArenaMode::Blitz);
    assert_eq!(cfg.difficulty, DifficultyPreset::Overdrive);
    assert_eq!(cfg.total_waves, 3);
    drop(cfg);

    // Tick into Wave 1 and check HUD values.
    for _ in 0..165 {
        built.app.tick();
    }
    let values = hud::values(built.app.world());
    assert_eq!(
        values.get("arena.active"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(
        values.get("arena.fighting"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(
        values.get("arena.wave"),
        Some(&ferro_ui::Value::Number(1.0))
    );
    assert_eq!(
        values.get("player.active"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(values.get("dash.ready"), Some(&ferro_ui::Value::Bool(true)));
}

#[test]
fn player_defeat_ends_run_and_writes_json_summary() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/neon_arena.ron").expect("scene path");
    let mut built = GAME
        .scene_app_with(&root, &scene, None, EngineOptions::default())
        .expect("scene builds");

    for _ in 0..160 {
        built.app.tick();
    }
    let player = built
        .app
        .world()
        .query_filtered::<&Health, With<InputControlled>>()
        .entities()
        .into_iter()
        .next()
        .expect("player entity");
    let tick = built.app.world().resource::<SimTime>().tick;
    let killed = hurt(
        built.app.world_mut(),
        player,
        player,
        None,
        500,
        false,
        tick,
    );
    assert!(killed, "lethal damage kills player");

    built.app.tick();
    assert!(
        play::session_ended(built.app.world()),
        "ArenaEnded triggers session_ended hook"
    );
    assert_eq!(built.app.world().events::<ArenaEnded>().len(), 1);
    assert!(!built.app.world().events::<ArenaEnded>()[0].victory);

    let arena = built
        .app
        .world()
        .query::<&ArenaState>()
        .entities()
        .into_iter()
        .next()
        .expect("arena");
    let state = built.app.world().get::<ArenaState>(arena).expect("state");
    assert_eq!(state.phase, ArenaPhase::Defeat);
    drop(state);

    let summary = RunSummary::of(built.app.world(), arena).expect("summary");
    assert!(!summary.victory);
    let files = play::output(built.app.world(), OutputReason::SessionEnded).expect("output hook");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].folder, play::SUMMARY_FOLDER);
    assert_eq!(files[0].extension, "json");
}
