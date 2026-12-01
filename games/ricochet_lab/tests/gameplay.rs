//! Integration, 400-tick bit-determinism and scenario tests for Ricochet Lab.

use ferro_app::{EngineOptions, OutputReason};
use ferro_core::AssetPath;
use ferro_input::{InputFrame, Press};
use ferro_testkit::{compare_hashes, runner};
use ricochet_lab::{
    ChamberPhase, ChamberState, FIRE_ACTION, GAME, GRAVITY_ACTION, IMPULSE_ACTION, LabSummary,
};

#[test]
fn settings_load_live_from_content() {
    let root = GAME.content_root();
    let live = ricochet_lab::settings::live_settings(&root).expect("settings.ron must load");
    assert!(live.fov_y_degrees.is_some());
    assert!(live.crosshair.is_some());
}

#[test]
fn all_authored_scenarios_pass() {
    let root = GAME.content_root();
    let dir = AssetPath::parse("scenarios").expect("scenarios dir");
    let files = root
        .list(Some(&dir), Some("ron"))
        .expect("list scenarios")
        .files;
    assert_eq!(files.len(), 5, "expected 5 scenarios, found {files:?}");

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
fn chamber_demolition_is_bit_deterministic_over_400_ticks() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/chamber_demolition.ron").expect("valid scene path");

    let run_once = || -> Vec<u64> {
        let mut built = GAME
            .scene_app_with(&root, &scene, Some(301), EngineOptions::default())
            .expect("build scene app");
        let mut hashes = Vec::with_capacity(400);
        for tick in 0..400_u64 {
            let mut frame = InputFrame::empty(ferro_core::Tick(tick));
            if tick == 10 {
                frame.presses.push(Press::new(GRAVITY_ACTION));
            }
            if tick == 20 {
                frame.presses.push(Press::new(IMPULSE_ACTION));
            }
            if tick == 45 || tick == 100 {
                frame.presses.push(Press::new(FIRE_ACTION));
            }
            built.app.world_mut().insert_resource(frame);
            built.app.tick();
            hashes.push(built.app.world().state_hash().expect("world state hash").0);
        }
        hashes
    };

    let a = run_once();
    let b = run_once();
    compare_hashes(&a, &b).assert_deterministic();
}

#[test]
fn hud_values_and_json_summary_work_on_loaded_chamber() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/chamber_ricochet.ron").expect("valid scene path");
    let mut built = GAME
        .scene_app_with(&root, &scene, Some(302), EngineOptions::default())
        .expect("build scene app");
    built.app.tick();

    let world = built.app.world();
    let chamber = world
        .query::<&ChamberState>()
        .entities()
        .into_iter()
        .next()
        .expect("chamber entity initialized");
    let state = world.get::<ChamberState>(chamber).expect("state present");
    assert_eq!(state.phase, ChamberPhase::Active);
    assert_eq!(state.objectives_total, 3);

    let values = ricochet_lab::hud::values(world);
    assert_eq!(
        values.get("chamber.active"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(
        values.get("launcher.impulse_ready"),
        Some(&ferro_ui::Value::Bool(true))
    );

    let files = ricochet_lab::play::output(world, OutputReason::RunEnded).expect("json export");
    assert_eq!(files.len(), 1);
    let summary: LabSummary = serde_json::from_slice(&files[0].bytes).expect("valid summary json");
    assert_eq!(summary.objectives_total, 3);
    assert!(!summary.solved);
}
