//! End-to-end tests of `ferro run` and `ferro record` (ADR-0112) that never open a window: the
//! argument checks, the errors found before the window opens (scene, camera, `--set`,
//! settings) and the answer of a headless build. Playing in the window is checked by hand
//! (`docs/milestones/M3.md`); the session itself is tested in `ferro_app/tests/session.rs`.

mod common;

use common::{arg, copy_dir, failure, temp_dir, trainer_content};

#[test]
fn builtin_scenes_cannot_be_played() {
    for command in ["run", "record"] {
        let error = failure(1, &[command, "builtin:arena"]);
        assert_eq!(error["kind"], "usage");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("try `ferro sim builtin:arena`")),
            "{error}"
        );
    }
}

#[test]
fn a_missing_scene_is_not_found() {
    let error = failure(1, &["run", "scenes/range_b.ron"]);
    assert_eq!(error["kind"], "not_found");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("range_a.ron")),
        "the message suggests the existing scene: {error}"
    );
}

#[test]
fn settings_out_of_range_are_usage_errors() {
    for (flag, value, expected) in [
        ("--sensitivity", "0", "--sensitivity 0"),
        ("--fov", "200", "--fov 200"),
        ("--volume", "150", "--volume 150"),
    ] {
        let error = failure(1, &["run", "scenes/range_a.ron", flag, value]);
        assert_eq!(error["kind"], "usage", "{flag}");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.starts_with(expected)),
            "{error}"
        );
    }
    let size = failure(1, &["run", "scenes/range_a.ron", "--size", "0x720"]);
    assert_eq!(size["kind"], "usage");
}

#[cfg(feature = "window")]
mod window {
    use super::common::{
        arg, copy_dir, diagnostic_lines, failure, temp_dir, trainer_content, write,
    };

    #[test]
    fn an_unknown_camera_is_found_before_the_window_opens() {
        let error = failure(
            1,
            &["run", "scenes/range_a.ron", "--camera", "cam_ovreview"],
        );
        assert_eq!(error["kind"], "not_found");
        assert_eq!(
            error["message"],
            "no entity is called `cam_ovreview`; cameras: cam_player_start, cam_overview"
        );
    }

    #[test]
    fn a_wrong_set_is_reported_before_the_window_opens() {
        let error = failure(
            1,
            &["record", "scenes/range_a.ron", "--set", "bot_1:Health.mx=3"],
        );
        assert_eq!(error["kind"], "usage");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("did you mean `max`?")),
            "{error}"
        );
    }

    #[test]
    fn a_broken_scene_is_a_validation_error_with_its_positions() {
        let dir = temp_dir("ferro_cli_run", "broken_scene");
        copy_dir(&trainer_content(), &dir);
        write(
            &dir,
            "scenes/range_a.ron",
            "Scene(entities: [(name: \"bot_1\", prefab: \"prefabs/bto.ron\")])",
        );
        let error = failure(1, &["--content", arg(&dir), "run", "scenes/range_a.ron"]);
        assert_eq!(error["kind"], "validation");
        let lines = diagnostic_lines(&error["diagnostics"]);
        assert!(
            lines[0]
                .starts_with("scenes/range_a.ron:1:42: error: `prefabs/bto.ron` does not exist"),
            "{lines:?}"
        );
    }
}

#[cfg(not(feature = "window"))]
#[test]
fn a_headless_build_says_it_has_no_window() {
    for command in ["run", "record"] {
        let error = failure(1, &[command, "scenes/range_a.ron"]);
        assert_eq!(error["kind"], "usage");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("without the `window` feature")),
            "{error}"
        );
    }
}

#[test]
fn record_checks_the_scene_before_choosing_a_file() {
    let dir = temp_dir("ferro_cli_run", "record_missing");
    copy_dir(&trainer_content(), &dir);
    // The trainer has recordings of its own (M6): none may be added.
    let recordings = || {
        let mut names: Vec<String> = std::fs::read_dir(dir.join("recordings"))
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    };
    let before = recordings();
    let error = failure(1, &["--content", arg(&dir), "record", "scenes/nope.ron"]);
    assert_eq!(error["kind"], "not_found");
    assert_eq!(recordings(), before, "nothing is written");
}
