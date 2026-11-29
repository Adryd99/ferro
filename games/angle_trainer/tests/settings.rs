//! The player's settings (ADR-0174): the trainer's `settings.ron` reads with the conversions of
//! Valorant and CS2, an app of a play session gets its look settings before tick 0, and the
//! settings never enter the simulated state.

use std::fs;

use angle_trainer::settings::{self, SETTINGS_FILE};
use angle_trainer::{FovSetting, GAME};
use ferro_app::{EngineInput, EngineOptions};
use ferro_core::{AssetPath, ContentRoot};
use ferro_input::{LookSettings, SensitivitySetting};

#[test]
fn the_trainers_settings_import_valorant() {
    let settings = settings::load(&GAME.content_root()).unwrap_or_else(|p| panic!("{p:?}"));
    assert_eq!(settings.sensitivity, SensitivitySetting::Valorant(0.4));
    assert_eq!(settings.fov, FovSetting::Valorant);
    let look = settings.look_settings().expect("a sensitivity");
    // 0.07° per count × 0.4, in f64: the bits a recording's header keeps.
    assert_eq!(look.sensitivity.degrees_per_count_f64(), 0.07 * 0.4);
    assert!(look.rotates_like(&LookSettings::default()), "Valorant 0.4");
    assert!((settings.vertical_fov_deg() - 70.53).abs() < 0.01);
    assert!(
        settings
            .crosshair
            .validate(SETTINGS_FILE, "crosshair")
            .is_empty()
    );
}

#[test]
fn a_play_session_starts_with_the_look_settings_of_the_file() {
    let root = GAME.content_root();
    let input = settings::live_input(&root).unwrap_or_else(|p| panic!("{p:?}"));
    let expected = settings::load(&root)
        .expect("settings")
        .look_settings()
        .expect("a sensitivity");
    assert!(matches!(input, EngineInput::Live(look) if look == expected));
    let options = EngineOptions {
        input,
        ..EngineOptions::default()
    };
    let mut app = GAME
        .scene_app_with(
            &root,
            &AssetPath::parse("scenes/trainer_map.ron").expect("a path"),
            None,
            options,
        )
        .unwrap_or_else(|error| panic!("{error}"))
        .app;
    assert_eq!(*app.world().resource::<LookSettings>(), expected);
    for _ in 0..8 {
        app.tick();
    }
    assert_eq!(
        *app.world().resource::<LookSettings>(),
        expected,
        "no system changes them"
    );
    // Not simulated state: no entity has the settings.
    let snapshot = app.world().snapshot().expect("snapshot");
    assert!(
        snapshot
            .entities
            .iter()
            .all(|entity| !entity.components.contains_key("Settings"))
    );
}

#[test]
fn a_broken_settings_file_says_where() {
    let dir = tempfile::tempdir().expect("a folder");
    fs::write(
        dir.path().join(SETTINGS_FILE),
        "Prefab(\n    components: {\n        \"Settings\": (\n            sensitivity: Cs2(-1.0),\n            fov: Vertical(10.0),\n        ),\n    },\n)\n",
    )
    .expect("a file");
    let root = ContentRoot::new(dir.path());
    let problems = settings::load(&root).expect_err("two problems");
    let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
    assert_eq!(problems.len(), 2, "{lines:#?}");
    assert!(lines[0].starts_with("settings.ron:4:"), "{lines:#?}");
    assert!(
        lines[0].contains("components.Settings.sensitivity"),
        "{lines:#?}"
    );
    assert!(lines[1].starts_with("settings.ron:5:"), "{lines:#?}");
    assert!(lines[1].contains("30° to 120°"), "{lines:#?}");
    assert!(settings::live_input(&root).is_err());
    let missing =
        settings::load(&ContentRoot::new(dir.path().join("nothing"))).expect_err("no folder");
    assert_eq!(missing.len(), 1);
}
