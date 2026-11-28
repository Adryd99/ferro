//! The frame of a window session drawn offscreen (ADR-0112): the session's extract and its UI
//! overlay (HUD, menus) captured with `Offscreen::capture_with_ui`, the path the window takes to
//! the screen, checked with pixel probes. Without a usable adapter every test writes
//! `skipped ...` on the process stderr and passes; with `FERRO_GPU_REQUIRE=1` it fails instead
//! (ADR-0023). No window is opened.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferro_app::Game;
use ferro_app::render::Offscreen;
use ferro_app::session::{Session, SessionInput, SessionOptions};
use ferro_core::{AssetPath, ContentRoot};
use ferro_input::{Key, RawInput};
use ferro_render::{AdapterRequest, Image};
use ferro_ui::ScreenSize;

const GAME: Game = Game {
    name: "session_gpu_test",
    description: "the engine's content alone",
    content_dir: "unused: the tests pass their own content root",
    setup: |_| {},
};

const SCENE: &str = r#"Scene(
    seed: 1,
    entities: [
        (name: "floor", transform: (pos: (0, 0, 0), scale: (40, 1, 40)),
         components: { "MeshRenderer": (primitive: Plane, material: "materials/gray.ron") }),
        (name: "cam", components: { "Camera": (primary: true) },
         transform: (pos: (0, 1.6, 6))),
    ],
)
"#;

/// A HUD with a magenta crosshair dot at the center of the screen.
const HUD: &str = r##"Screen(nodes: [
    Crosshair(id: "crosshair", style: (color: "#FF00FF", thickness: 4, length: 0, gap: 0, dot: true,
              outline: None)),
])
"##;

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

/// An offscreen renderer of `content`, or `None` after reporting the skip.
fn offscreen(content: &Path) -> Option<Offscreen> {
    match Offscreen::new(&AdapterRequest::from_env(), ContentRoot::new(content)) {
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

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    fs::write(path, text).expect("write");
}

/// Where the images of these tests go, to look at them.
fn image_file(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ferro_app_session_gpu");
    fs::create_dir_all(&dir).expect("folder");
    dir.join(format!("{name}.png"))
}

/// The session's frame now: its scene and its UI, captured at `size`.
fn capture(session: &mut Session, offscreen: &mut Offscreen, size: ScreenSize) -> Image {
    let frame = session
        .extract(offscreen.renderer_mut())
        .expect("a frame to draw");
    let draw = session.overlay(size);
    let settings = session.render_settings();
    offscreen
        .capture_with_ui(&frame.scene, &settings, (size.width, size.height), &draw)
        .expect("a capture")
        .image
}

fn luminance(pixel: [u8; 4]) -> u32 {
    u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
}

#[test]
fn the_hud_and_the_pause_menu_are_drawn_over_the_frame() {
    let dir = tempfile::tempdir().expect("folder");
    write(dir.path(), "scenes/range.ron", SCENE);
    write(
        dir.path(),
        "materials/gray.ron",
        "Material(albedo_tint: (0.5, 0.5, 0.5))",
    );
    write(dir.path(), "ui/hud.ron", HUD);
    let Some(mut offscreen) = offscreen(dir.path()) else {
        return;
    };
    let scene = AssetPath::parse("scenes/range.ron").expect("path");
    let mut session = Session::start(
        GAME,
        ContentRoot::new(dir.path()),
        SessionOptions::new(scene),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    session.advance(Duration::ZERO).expect("advance");
    let size = ScreenSize::new(480, 270);

    let playing = capture(&mut session, &mut offscreen, size);
    playing
        .write_png(image_file("playing"))
        .expect("write the image");
    // Thickness 4 at a 0.25 scale is 1 pixel, at floor((W - 1) / 2), floor((H - 1) / 2).
    let center = playing.pixel(239, 134);
    assert!(
        center[0] > 200 && center[1] < 60 && center[2] > 200,
        "the magenta dot at the center: {center:?}"
    );
    let corner = playing.pixel(10, 10);
    assert!(
        luminance(corner) > 300,
        "bright sky in the corner: {corner:?}"
    );

    session.input(
        Duration::from_millis(1),
        SessionInput::Raw(RawInput::key_down(Key::Escape)),
    );
    assert!(session.is_paused());
    let paused = capture(&mut session, &mut offscreen, size);
    paused
        .write_png(image_file("paused"))
        .expect("write the image");
    let dimmed = paused.pixel(10, 10);
    assert!(
        luminance(dimmed) * 4 < luminance(corner) * 3,
        "the pause menu dims the frame: {dimmed:?} vs {corner:?}"
    );
}
