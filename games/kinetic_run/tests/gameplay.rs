//! Integration, bit-determinism, speedrun hooks, HUD and scenario tests for Kinetic Run.

use ferro_app::{EngineOptions, OutputReason};
use ferro_core::{AssetPath, Transform};
use ferro_ecs::With;
use ferro_input::InputControlled;
use ferro_testkit::{compare_hashes, runner};
use kinetic_run::{CoursePhase, CourseState, GAME, Medal, RunFinished, SpeedrunSummary, hud, play};

#[test]
fn sky_gauntlet_is_bit_deterministic_over_400_ticks() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/sky_gauntlet.ron").expect("scene path");
    let run_hashes = || {
        let mut built = GAME
            .scene_app_with(&root, &scene, None, EngineOptions::default())
            .expect("sky_gauntlet builds");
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
fn settings_hud_and_finish_summary_hooks_work_end_to_end() {
    let root = GAME.content_root();
    let settings = kinetic_run::settings::live_settings(&root).expect("settings.ron valid");
    assert!(settings.fov_y_degrees.is_some());
    assert!(settings.crosshair.is_some());

    let scene = AssetPath::parse("scenes/sprint_trial.ron").expect("scene path");
    let mut built = GAME
        .scene_app_with(&root, &scene, None, EngineOptions::default())
        .expect("sprint_trial builds");
    built.app.tick();

    let values = hud::values(built.app.world());
    assert_eq!(
        values.get("course.active"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(
        values.get("course.ready"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(values.get("dash.ready"), Some(&ferro_ui::Value::Bool(true)));

    // Move player across start arch then finish arch to verify RunFinished & JSON export.
    let player = built
        .app
        .world()
        .query_filtered::<&Transform, With<InputControlled>>()
        .entities()
        .into_iter()
        .next()
        .expect("player");
    built
        .app
        .world_mut()
        .get_mut::<Transform>(player)
        .expect("tr")
        .translation
        .z = -4.0;
    built.app.tick();

    built
        .app
        .world_mut()
        .get_mut::<Transform>(player)
        .expect("tr")
        .translation
        .z = -60.0;
    built.app.tick();

    assert!(play::session_ended(built.app.world()));
    assert_eq!(built.app.world().events::<RunFinished>().len(), 1);

    let course = built
        .app
        .world()
        .query::<&CourseState>()
        .entities()
        .into_iter()
        .next()
        .expect("course");
    let state = built.app.world().get::<CourseState>(course).expect("state");
    assert_eq!(state.phase, CoursePhase::Finished);
    assert_eq!(state.medal, Medal::Ferro);
    drop(state);

    let summary = SpeedrunSummary::of(built.app.world(), course).expect("summary");
    assert_eq!(summary.medal, Medal::Ferro);
    let files = play::output(built.app.world(), OutputReason::SessionEnded).expect("output");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].folder, play::SUMMARY_FOLDER);
    assert_eq!(files[0].extension, "json");
}
