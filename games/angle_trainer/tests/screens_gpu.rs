//! The trainer's screens drawn offscreen over its map (ADR-0112, ADR-0178), through the path a
//! window session takes to the screen (`Offscreen::capture_with_ui` with the session's extract
//! and overlay): the start menu, a live round, the round's panel after the player died, the
//! pause and settings menus, the results of a drill, a kill: the hit marker, the kill banner
//! and the bot falling, then lying on the floor (ADR-0180), and the runner's notice over the
//! opaque start menu (ADR-0176). The images go to `target/tmp/angle_trainer_screens/`
//! (1920 x 1080, the HUD's reference size) to look at them; pixel probes check the player's
//! crosshair, the backdrops of the menus and the notice's bar. Without a usable adapter the test
//! writes `skipped ...` on stderr and passes; with `FERRO_GPU_REQUIRE=1` it fails instead
//! (ADR-0023). No window is opened, and the player's settings file is not touched.

mod aim;
mod content_copy;

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use angle_trainer::{Fallen, GAME};
use ferro_app::render::Offscreen;
use ferro_app::session::{PlayerSettings, Session, SessionInput, SessionOptions};
use ferro_core::{AssetPath, ContentRoot};
use ferro_input::{Key, MouseButton, RawInput};
use ferro_render::{AdapterRequest, Image};
use ferro_ui::{ScreenSize, Value};

/// One frame of eight ticks at 128 Hz (the catch-up limit), in nanoseconds.
const FRAME_NS: u64 = 8 * 7_812_500;

/// The size of the images: the HUD's reference pixels.
const SIZE: ScreenSize = ScreenSize::new(1920, 1080);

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

/// An offscreen renderer of the trainer's content, or `None` after reporting the skip.
fn offscreen(root: &ContentRoot) -> Option<Offscreen> {
    match Offscreen::new(&AdapterRequest::from_env(), root.clone()) {
        Ok(offscreen) => Some(offscreen),
        Err(err) if err.is_no_adapter() => {
            assert!(
                !gpu_required(),
                "FERRO_GPU_REQUIRE is set, but no adapter is usable: {err}"
            );
            let test = std::thread::current()
                .name()
                .unwrap_or("a GPU test")
                .to_owned();
            // A failed write to stderr has nowhere else to go.
            let _ = writeln!(std::io::stderr(), "skipped {test}: {err}");
            None
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    }
}

/// Where the image `name` goes.
fn image_file(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("angle_trainer_screens");
    fs::create_dir_all(&dir).expect("folder");
    dir.join(format!("{name}.png"))
}

/// The session's frame now, its scene and its UI, written as `name.png`.
fn shot(session: &mut Session, offscreen: &mut Offscreen, name: &str) -> Image {
    let frame = session
        .extract(offscreen.renderer_mut())
        .expect("a frame to draw");
    let draw = session.overlay(SIZE);
    let settings = session.render_settings();
    let image = offscreen
        .capture_with_ui(&frame.scene, &settings, (SIZE.width, SIZE.height), &draw)
        .expect("a capture")
        .image;
    let file = image_file(name);
    image.write_png(&file).expect("write the image");
    eprintln!("{name}: {}", file.display());
    image
}

/// 2026-11-29 12:00:00 UTC.
fn noon() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_795_953_600)
}

/// Presses `keys` one millisecond apart from the clock time `at`.
fn press(session: &mut Session, at: Duration, keys: &[Key]) {
    for (step, key) in keys.iter().enumerate() {
        session.input(
            at + Duration::from_millis(step as u64),
            SessionInput::Raw(RawInput::key_down(*key)),
        );
    }
}

/// Frames of eight ticks from `from` until `done` holds (at most `frames` frames); the clock
/// time after them.
fn play(
    session: &mut Session,
    from: Duration,
    frames: u64,
    done: impl Fn(&Session) -> bool,
) -> Duration {
    let mut now = from;
    for _ in 0..frames {
        if done(session) {
            return now;
        }
        now += Duration::from_nanos(FRAME_NS);
        session.advance(now).expect("advance");
    }
    assert!(done(session), "not reached in {frames} frames");
    now
}

/// `count` frames of eight ticks from `from`; the clock time after them.
fn frames(session: &mut Session, from: Duration, count: u32) -> Duration {
    let mut now = from;
    for _ in 0..count {
        now += Duration::from_nanos(FRAME_NS);
        session.advance(now).expect("advance");
    }
    now
}

/// Whether the trainer's flag `key` is true now.
fn flag(session: &Session, key: &str) -> bool {
    angle_trainer::hud::values(session.world()).get(key) == Some(&Value::Bool(true))
}

fn luminance(pixel: [u8; 4]) -> u32 {
    u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
}

/// The crosshair of the trainer's settings (cyan, 2 pixels thick, lines of 5 at 2 from the
/// center at 1920 x 1080, ADR-0080): its right line covers x 963..968 on rows 539 and 540.
fn assert_crosshair(image: &Image, name: &str) {
    for x in [963, 965, 967] {
        let pixel = image.pixel(x, 539);
        assert!(
            pixel[0] < 60 && pixel[1] > 200 && pixel[2] > 200,
            "{name}: the player's cyan crosshair at ({x}, 539): {pixel:?}"
        );
    }
}

#[test]
fn the_trainer_screens_over_the_map() {
    let root = GAME.content_root();
    let Some(mut offscreen) = offscreen(&root) else {
        return;
    };
    let out = tempfile::tempdir().expect("folder");
    let mut session = Session::start(
        GAME,
        root.clone(),
        SessionOptions {
            settings: PlayerSettings::for_game(&GAME, &root).expect("the trainer's settings"),
            start_menu: true,
            out_dir: Some(out.path().to_path_buf()),
            started_at: Some(noon()),
            ..SessionOptions::new(AssetPath::parse("scenes/trainer_map.ron").expect("a path"))
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    session.advance(Duration::ZERO).expect("advance");

    let start = shot(&mut session, &mut offscreen, "start");

    // GIOCA: the standard session of the map.
    press(
        &mut session,
        Duration::from_millis(1),
        &[Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    assert!(!session.is_paused(), "{:?}", session.notices().keys());
    let now = play(&mut session, Duration::from_millis(5), 400, |session| {
        flag(session, "session.live") && flag(session, "round.visible")
    });
    let live = shot(&mut session, &mut offscreen, "round_live");
    assert_crosshair(&live, "round_live");
    // The player has not moved: the same corner of the sky, without and with the start menu.
    let sky = luminance(live.pixel(8, 8));
    assert!(sky > 300, "the map without a menu: {:?}", live.pixel(8, 8));
    assert!(
        luminance(start.pixel(8, 8)) * 2 < sky,
        "the start menu's backdrop: {:?}",
        start.pixel(8, 8)
    );

    // The passive player dies: the round's panel and the veil until the next round.
    let now = play(&mut session, now, 400, |session| {
        flag(session, "round.ended")
    });
    let ended = shot(&mut session, &mut offscreen, "round_end");
    assert_crosshair(&ended, "round_end");

    press(&mut session, now, &[Key::Escape]);
    assert_eq!(session.menus().current(), Some("pause"));
    let pause = shot(&mut session, &mut offscreen, "pause");
    // The UI blends in linear space: 65 % of black leaves about 60 % of an sRGB value.
    assert!(
        luminance(pause.pixel(8, 8)) * 4 < luminance(ended.pixel(8, 8)) * 3,
        "the pause menu dims the frame: {:?} over {:?}",
        pause.pixel(8, 8),
        ended.pixel(8, 8)
    );
    press(
        &mut session,
        now + Duration::from_millis(10),
        &[Key::ArrowDown, Key::Enter],
    );
    assert_eq!(session.menus().current(), Some("settings"));
    shot(&mut session, &mut offscreen, "settings");

    // Back to the pause, TORNA ALL'AVVIO, then the duel (the last drill, one to the left of the
    // standard session) and GIOCA: the bot kills the passive player and the results open.
    press(
        &mut session,
        now + Duration::from_millis(20),
        &[Key::Escape, Key::ArrowDown, Key::Enter],
    );
    assert_eq!(session.menus().current(), Some("start"));
    press(
        &mut session,
        now + Duration::from_millis(30),
        &[Key::ArrowLeft, Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    assert_eq!(session.scene().to_string(), "scenes/drills/duel.ron");
    let resumed = now + Duration::from_millis(40);
    play(&mut session, resumed, 60, Session::is_paused);
    assert_eq!(session.menus().current(), Some("results"));
    let results = shot(&mut session, &mut offscreen, "results");
    assert!(
        luminance(results.pixel(8, 8)) * 2 < sky,
        "the results' backdrop: {:?}",
        results.pixel(8, 8)
    );
    session.finish().expect("finish");
}

#[test]
fn a_kill_shows_its_feedback_and_the_bot_falls_over_the_map() {
    let root = GAME.content_root();
    let Some(mut offscreen) = offscreen(&root) else {
        return;
    };
    let out = tempfile::tempdir().expect("folder");
    let settings = PlayerSettings::for_game(&GAME, &root).expect("the trainer's settings");
    let look = settings.look();
    let mut session = Session::start(
        GAME,
        root.clone(),
        SessionOptions {
            settings,
            out_dir: Some(out.path().to_path_buf()),
            started_at: Some(noon()),
            ..SessionOptions::new(AssetPath::parse("scenes/trainer_map.ron").expect("a path"))
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    session.advance(Duration::ZERO).expect("advance");
    let now = play(&mut session, Duration::from_millis(1), 400, |session| {
        flag(session, "session.live") && flag(session, "round.visible")
    });
    // Turn to the head and click in the same tick: the shot takes the aim at the click, with the
    // motion before it (ADR-0009).
    let [x, y] = aim::counts_to_head(session.world(), &look);
    session.input(
        now + Duration::from_millis(1),
        SessionInput::Raw(RawInput::motion(x, y)),
    );
    session.input(
        now + Duration::from_millis(2),
        SessionInput::Raw(RawInput::mouse_down(MouseButton::Left)),
    );
    let now = play(&mut session, now + Duration::from_millis(3), 4, |session| {
        flag(session, "feedback.kill")
    });
    assert!(flag(&session, "feedback.headshot"), "one headshot kills");
    let bot = session.world().find_by_name("bot_1").expect("the bot");
    assert!(session.world().contains::<Fallen>(bot), "the bot falls");
    // Three frames (24 ticks) into the fall of 52: the hit marker, the banner, the bot tipping.
    let now = frames(&mut session, now, 3);
    let falling = shot(&mut session, &mut offscreen, "kill_falling");
    assert_crosshair(&falling, "kill_falling");
    // Flat on the floor, the round's panel with the kill.
    frames(&mut session, now, 5);
    assert!(flag(&session, "round.kill"));
    shot(&mut session, &mut offscreen, "kill_down");
    session.finish().expect("finish");
}

#[test]
fn a_notice_shows_over_the_opaque_start_menu() {
    let content = content_copy::content_copy();
    content_copy::break_file(
        content.path(),
        "difficulty/hard.ron",
        "accuracy: 0.5",
        "acuracy: 0.5",
    );
    let root = ContentRoot::new(content.path());
    let Some(mut offscreen) = offscreen(&root) else {
        return;
    };
    let out = tempfile::tempdir().expect("folder");
    let mut session = Session::start(
        GAME,
        root.clone(),
        SessionOptions {
            settings: PlayerSettings::for_game(&GAME, &root).expect("the trainer's settings"),
            start_menu: true,
            out_dir: Some(out.path().to_path_buf()),
            started_at: Some(noon()),
            ..SessionOptions::new(AssetPath::parse("scenes/trainer_map.ron").expect("a path"))
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    session.advance(Duration::ZERO).expect("advance");
    // Difficile (three to the right of the scene's own), then GIOCA: the preset does not load.
    press(
        &mut session,
        Duration::from_millis(1),
        &[
            Key::ArrowDown,
            Key::ArrowRight,
            Key::ArrowRight,
            Key::ArrowRight,
            Key::ArrowDown,
            Key::Enter,
        ],
    );
    assert_eq!(session.menus().current(), Some("start"));
    assert!(session.notices().contains("launch"));
    let image = shot(&mut session, &mut offscreen, "start_notice");
    // The notice's red bar (24..30 at the bottom-left) over the start menu's dark backdrop.
    let bar = image.pixel(27, 1040);
    assert!(
        bar[0] > 200 && bar[1] < 120 && bar[2] < 140,
        "the notice's bar over the backdrop: {bar:?}"
    );
    session.finish().expect("finish");
}
