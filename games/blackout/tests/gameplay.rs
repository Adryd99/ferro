//! Integration, 400-tick bit-determinism and scenario tests for Blackout.

use blackout::{FLASHLIGHT_ACTION, GAME, MissionPhase, MissionState, MissionSummary};
use ferro_app::{EngineOptions, OutputReason};
use ferro_core::AssetPath;
use ferro_input::{InputFrame, Press};
use ferro_testkit::{compare_hashes, runner};

#[test]
fn settings_load_live_from_content() {
    let root = GAME.content_root();
    let live = blackout::settings::live_settings(&root).expect("settings.ron must load");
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
fn vault_sector_is_bit_deterministic_over_400_ticks() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/vault_sector.ron").expect("valid scene path");

    let run_once = || -> Vec<u64> {
        let mut built = GAME
            .scene_app_with(&root, &scene, Some(401), EngineOptions::default())
            .expect("build scene app");
        let mut hashes = Vec::with_capacity(400);
        for tick in 0..400_u64 {
            let mut frame = InputFrame::empty(ferro_core::Tick(tick));
            if tick == 12 || tick == 180 {
                frame.presses.push(Press::new(FLASHLIGHT_ACTION));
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
fn hud_values_and_json_summary_work_on_loaded_sector() {
    let root = GAME.content_root();
    let scene = AssetPath::parse("scenes/vault_sector.ron").expect("valid scene path");
    let mut built = GAME
        .scene_app_with(&root, &scene, Some(401), EngineOptions::default())
        .expect("build scene app");
    built.app.tick();

    let world = built.app.world();
    let mission = world
        .query::<&MissionState>()
        .entities()
        .into_iter()
        .next()
        .expect("mission entity initialized");
    let state = world.get::<MissionState>(mission).expect("state present");
    assert_eq!(state.phase, MissionPhase::Infiltrating);
    assert_eq!(state.objectives_total, 4);

    let values = blackout::hud::values(world);
    assert_eq!(
        values.get("mission.active"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(
        values.get("mission.in_shadow"),
        Some(&ferro_ui::Value::Bool(true))
    );
    assert_eq!(
        values.get("emp.charges"),
        Some(&ferro_ui::Value::Number(6.0))
    );

    let files = blackout::play::output(world, OutputReason::RunEnded).expect("json export");
    assert_eq!(files.len(), 1);
    let summary: MissionSummary =
        serde_json::from_slice(&files[0].bytes).expect("valid summary json");
    assert_eq!(summary.objectives_total, 4);
    assert!(!summary.extracted);
}
