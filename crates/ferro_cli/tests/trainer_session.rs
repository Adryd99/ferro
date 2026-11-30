//! The trainer's UI screens in a window session (ADR-0112, ADR-0178), without a window: every
//! key of its HUD has a value in a scene without a session, its pause and settings menus drive
//! the session, and the course is played through the player's eye (ADR-0113). The start menu,
//! the results and the history are tested with the trainer (`games/angle_trainer/tests/play.rs`).

use std::time::Duration;

use angle_trainer::GAME;
use ferro_app::render::select_camera;
use ferro_app::session::{Session, SessionInput, SessionOptions};
use ferro_core::AssetPath;
use ferro_input::{Key, RawInput};
use ferro_ui::{DrawList, ScreenSize};

fn texts(draw: &DrawList) -> Vec<String> {
    draw.texts().map(|text| text.text.clone()).collect()
}

fn press(session: &mut Session, millis: u64, key: Key) {
    session.input(
        Duration::from_millis(millis),
        SessionInput::Raw(RawInput::key_down(key)),
    );
}

#[test]
fn the_trainer_hud_and_menus_work_in_a_session() {
    let scene = AssetPath::parse("scenes/range_a.ron").expect("path");
    let mut session = Session::start(GAME, GAME.content_root(), SessionOptions::new(scene))
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        session.notices().is_empty(),
        "{:?}",
        session.notices().keys()
    );
    session.advance(Duration::ZERO).expect("advance");
    // Two ticks at 128 Hz.
    session.advance(Duration::from_millis(20)).expect("advance");
    let size = ScreenSize::new(1920, 1080);
    let hud = session.overlay(size);
    // The range has neither a session nor a player: the HUD reads none of their keys
    // (ADR-0178).
    assert!(hud.missing_values.is_empty(), "{:?}", hud.missing_values);
    let text = |id: &str| -> Vec<String> { hud.texts_of(id).map(|t| t.text.clone()).collect() };
    for id in ["round", "health", "ammo", "magazine"] {
        assert!(
            text(id).is_empty(),
            "no `{id}` without a session and a player"
        );
    }
    assert!(hud.quads_of("health_panel").next().is_none());
    assert!(text("hint")[0].starts_with("ESC"), "{:?}", text("hint"));
    assert_eq!(hud.texts_of("recording").count(), 0, "not recording");
    assert!(hud.quads_of("crosshair").count() > 0);

    press(&mut session, 30, Key::Escape);
    let pause = texts(&session.overlay(size));
    for label in [
        "PAUSA",
        "RIPRENDI",
        "IMPOSTAZIONI",
        "TORNA ALL'AVVIO",
        "ESCI",
    ] {
        assert!(
            pause.iter().any(|text| text == label),
            "{label} in {pause:?}"
        );
    }
    press(&mut session, 31, Key::ArrowDown);
    press(&mut session, 32, Key::Enter);
    assert_eq!(session.menus().current(), Some("settings"));
    let settings = session.overlay(size);
    assert!(
        settings.missing_values.is_empty(),
        "{:?}",
        settings.missing_values
    );
    let shown = texts(&settings);
    // Without the trainer's settings (`ferro run` gives them): the camera's 70° vertical are
    // 102° horizontal at 16:9.
    for value in [
        "Sensibilità (Valorant)",
        "0.40",
        "Sensibilità (CS2)",
        "1.27",
        "Campo visivo (16:9)",
        "102°",
        "100%",
        "< Nessuno >",
        "< Sì >",
        "INDIETRO",
    ] {
        assert!(
            shown.iter().any(|text| text == value),
            "{value} in {shown:?}"
        );
    }
    // VSYNC is the thirteenth row.
    for time in 33..45 {
        press(&mut session, time, Key::ArrowDown);
    }
    press(&mut session, 45, Key::ArrowRight);
    assert_eq!(session.take_vsync_change(), Some(false), "vsync off");
    press(&mut session, 46, Key::ArrowDown);
    press(&mut session, 47, Key::Enter);
    assert_eq!(session.menus().current(), Some("pause"), "INDIETRO");
    // The pause menu kept its focus on IMPOSTAZIONI: ESCI is two rows down.
    press(&mut session, 48, Key::ArrowDown);
    press(&mut session, 49, Key::ArrowDown);
    press(&mut session, 50, Key::Enter);
    assert!(session.should_quit(), "ESCI");
    let report = session.finish().expect("finish");
    assert_eq!(report.run.completed_ticks, 2);
}

#[test]
fn the_course_is_played_through_the_players_eye() {
    let scene = AssetPath::parse("scenes/fps_course.ron").expect("path");
    let mut session = Session::start(GAME, GAME.content_root(), SessionOptions::new(scene))
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        session.notices().is_empty(),
        "{:?}",
        session.notices().keys()
    );
    session.advance(Duration::ZERO).expect("advance");
    session.advance(Duration::from_millis(20)).expect("advance");
    let request = session.request();
    let camera = select_camera(session.world(), &request.camera).expect("a camera");
    assert_eq!(
        session.world().name_of(camera),
        Some("player/eye"),
        "the primary camera of the player prefab (ADR-0113)"
    );
    assert!(
        request.rotation.is_some(),
        "the view follows the mouse between ticks"
    );
    let hud = session.overlay(ScreenSize::new(1280, 720));
    assert!(hud.missing_values.is_empty(), "{:?}", hud.missing_values);
}

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures.
fn gpu_required() -> bool {
    match std::env::var("FERRO_GPU_REQUIRE") {
        Err(std::env::VarError::NotPresent) => false,
        Ok(value) => match value.trim() {
            "1" | "true" => true,
            "" | "0" | "false" => false,
            other => {
                panic!("FERRO_GPU_REQUIRE must be 1, true, 0, false or empty, found `{other}`")
            }
        },
        Err(err) => panic!("FERRO_GPU_REQUIRE: {err}"),
    }
}

/// The frame of `session` now with its UI, as the window draws it, written to
/// `<target>/tmp/ferro_cli_trainer_session/<name>.png`.
fn shoot(
    session: &mut Session,
    offscreen: &mut ferro_app::render::Offscreen,
    name: &str,
) -> ferro_render::Image {
    let size = ScreenSize::new(960, 540);
    let frame = session
        .extract(offscreen.renderer_mut())
        .expect("a frame to draw");
    let draw = session.overlay(size);
    let image = offscreen
        .capture_with_ui(
            &frame.scene,
            &session.render_settings(),
            (size.width, size.height),
            &draw,
        )
        .expect("a capture")
        .image;
    let dir =
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ferro_cli_trainer_session");
    std::fs::create_dir_all(&dir).expect("folder");
    image
        .write_png(dir.join(format!("{name}.png")))
        .expect("write the image");
    image
}

#[test]
fn the_trainer_frame_shows_its_hud_and_menus() {
    let offscreen = ferro_app::render::Offscreen::new(
        &ferro_render::AdapterRequest::from_env(),
        GAME.content_root(),
    );
    let mut offscreen = match offscreen {
        Ok(offscreen) => offscreen,
        Err(err) if err.is_no_adapter() => {
            assert!(!gpu_required(), "FERRO_GPU_REQUIRE is set: {err}");
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                format!("skipped the_trainer_frame_shows_its_hud_and_menus: {err}\n").as_bytes(),
            );
            return;
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    };
    let scene = AssetPath::parse("scenes/range_a.ron").expect("path");
    let mut session = Session::start(GAME, GAME.content_root(), SessionOptions::new(scene))
        .unwrap_or_else(|error| panic!("{error}"));
    // Half a second of play, eight ticks per frame at most.
    for frame in 0..=8u64 {
        session
            .advance(Duration::from_nanos(frame * 8 * 7_812_500))
            .expect("advance");
    }
    let hud = shoot(&mut session, &mut offscreen, "hud");
    // The crosshair's dot: 1 pixel at a 0.5 scale, in the middle of the screen.
    let [r, g, b, _] = hud.pixel(479, 269);
    assert!(
        r < 80 && g > 180 && b > 180,
        "the cyan crosshair: {:?}",
        [r, g, b]
    );
    press(&mut session, 1_000, Key::Escape);
    shoot(&mut session, &mut offscreen, "pause");
    press(&mut session, 1_001, Key::ArrowDown);
    press(&mut session, 1_002, Key::Enter);
    let settings = shoot(&mut session, &mut offscreen, "settings");
    let [r, g, b, _] = settings.pixel(479, 269);
    assert!(
        !(r < 80 && g > 180 && b > 180),
        "the settings panel covers the crosshair"
    );

    // The course through the player's eye, with the HUD: the crosshair over the wall.
    let scene = AssetPath::parse("scenes/fps_course.ron").expect("path");
    let mut course = Session::start(GAME, GAME.content_root(), SessionOptions::new(scene))
        .unwrap_or_else(|error| panic!("{error}"));
    for frame in 0..=8u64 {
        course
            .advance(Duration::from_nanos(frame * 8 * 7_812_500))
            .expect("advance");
    }
    let view = shoot(&mut course, &mut offscreen, "course");
    let [r, g, b, _] = view.pixel(479, 269);
    assert!(
        r < 80 && g > 180 && b > 180,
        "the crosshair: {:?}",
        [r, g, b]
    );
    let [r, g, b, _] = view.pixel(479, 5);
    assert!(b > r + 20, "the sky above the wall: {:?}", [r, g, b]);
}
