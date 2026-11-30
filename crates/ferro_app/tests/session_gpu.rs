//! The frame of a window session drawn offscreen (ADR-0112): the session's extract and its UI
//! overlay (HUD, menus) captured with `Offscreen::capture_with_ui`, the path the window takes to
//! the screen, checked with pixel probes, and the frame of the first shot, which finds its
//! effects and pipelines ready (ADR-0193). Without a usable adapter every test writes
//! `skipped ...` on the process stderr and passes; with `FERRO_GPU_REQUIRE=1` it fails instead
//! (ADR-0023). No window is opened.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ferro_app::render::Offscreen;
use ferro_app::session::{FrameTimings, Session, SessionInput, SessionOptions};
use ferro_app::{Game, MetricsEntry};
use ferro_core::{AssetPath, ContentRoot};
use ferro_input::{Key, MouseButton, RawInput};
use ferro_render::{AdapterRequest, GpuBackend, Image};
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

/// A range with a wall 6 m ahead of a player whose shots flash, trail and spark (ADR-0155).
const SHOOTING_RANGE: &str = r#"Scene(
    seed: 3,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0), scale: (40, 1, 40)),
         components: {
             "Collider": (shape: Box(half_extents: (20, 0.5, 20))),
             "MeshRenderer": (primitive: Cube, material: "materials/gray.ron"),
         }),
        (name: "wall", transform: (pos: (0, 2, -6), scale: (12, 4, 0.5)),
         components: {
             "Collider": (shape: Box(half_extents: (6, 2, 0.25))),
             "MeshRenderer": (primitive: Cube, material: "materials/gray.ron"),
         }),
        (name: "player", prefab: "prefabs/shooter.ron"),
    ],
)
"#;

const SHOOTER: &str = r#"Prefab(
    components: {
        "CharacterController": (),
        "InputControlled": (),
        "ViewAngles": (yaw: 0, pitch: 0),
        "Hitscan": (range_m: 100.0, eye_height: 1.6),
        "ShotEffects": (
            muzzle: ["particles/flash.ron"],
            muzzle_offset: (0.12, -0.1, -0.6),
            tracer: "particles/tracer.ron",
            impact: ["particles/sparks.ron"],
            hole: (size: 0.1),
        ),
    },
    children: [
        (name: "eye", transform: (pos: (0, 1.6, 0)),
         components: { "Eye": (), "Camera": (primary: true) }),
    ],
)
"#;

/// A hot additive core and a puff of smoke that fades against the scene (sorted, soft: the
/// pipelines of `Alpha` emitters and of the depth they read).
const FLASH: &str = r#"ParticleEffect(emitters: [
    (duration: 0.01, spawn: (bursts: [(time: 0.0, count: 3)]), lifetime: (0.05, 0.05),
     size: [(0.0, 0.2)], color: [(0.0, (20.0, 12.0, 5.0))], blend: Additive),
    (duration: 0.01, spawn: (bursts: [(time: 0.0, count: 3)]), lifetime: (0.6, 0.8),
     size: [(0.0, 0.1), (1.0, 0.4)], opacity: [(0.0, 0.3), (1.0, 0.0)], soft_fade: 0.1),
])
"#;

const TRACER: &str = r#"ParticleEffect(emitters: [
    (duration: 0.01, spawn: (bursts: [(time: 0.0, count: 1)]), lifetime: (0.4, 0.4),
     speed: (250.0, 250.0), shape: Cone(axis: (0, 0, -1), half_angle_degrees: 0.0),
     size: [(0.0, 0.02)], render: Stretched(scale: 0.008), blend: Additive),
])
"#;

const SPARKS: &str = r#"ParticleEffect(emitters: [
    (duration: 0.01, spawn: (bursts: [(time: 0.0, count: 12)]), lifetime: (0.3, 0.5),
     speed: (2.0, 5.0), gravity: (0.0, -9.8, 0.0), size: [(0.0, 0.03)],
     render: Stretched(scale: 0.02), blend: Additive,
     collision: (restitution: 0.3, friction: 0.3)),
])
"#;

/// The median of `values` (sorted in place).
fn median(values: &mut [u64]) -> u64 {
    values.sort_unstable();
    values[values.len() / 2]
}

#[test]
fn the_first_shot_frame_compiles_nothing_and_is_no_outlier() {
    let dir = tempfile::tempdir().expect("folder");
    for (file, text) in [
        ("scenes/range.ron", SHOOTING_RANGE),
        ("prefabs/shooter.ron", SHOOTER),
        ("particles/flash.ron", FLASH),
        ("particles/tracer.ron", TRACER),
        ("particles/sparks.ron", SPARKS),
        (
            "materials/gray.ron",
            "Material(albedo_tint: (0.5, 0.5, 0.5))",
        ),
    ] {
        write(dir.path(), file, text);
    }
    let Some(mut offscreen) = offscreen(dir.path()) else {
        return;
    };
    let out = dir.path().join("out");
    let scene = AssetPath::parse("scenes/range.ron").expect("path");
    let mut session = Session::start(
        GAME,
        ContentRoot::new(dir.path()),
        SessionOptions {
            out_dir: Some(out.clone()),
            ..SessionOptions::new(scene)
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let size = ScreenSize::new(320, 180);
    // A 60 Hz window with a fake clock: the window's frame path (ADR-0112), offscreen.
    let frame_time = Duration::from_micros(16_667);
    let (frames, click) = (30_u32, 18_u32);
    let mut pipelines = Vec::new();
    let mut particles = Vec::new();
    for index in 0..frames {
        let now = frame_time * index;
        if index == click {
            let pressed = now - Duration::from_millis(4);
            session.input(
                pressed,
                SessionInput::Raw(RawInput::mouse_down(MouseButton::Left)),
            );
            session.input(
                pressed + Duration::from_millis(1),
                SessionInput::Raw(RawInput::mouse_up(MouseButton::Left)),
            );
        }
        session.advance(now).expect("advance");
        let started = Instant::now();
        let frame = session
            .extract(offscreen.renderer_mut())
            .expect("a frame to draw");
        let extract = started.elapsed();
        let started = Instant::now();
        let draw = session.overlay(size);
        let settings = session.render_settings();
        let capture = offscreen
            .capture_with_ui(&frame.scene, &settings, (size.width, size.height), &draw)
            .expect("a capture");
        let render = started.elapsed();
        session
            .presented(
                FrameTimings { extract, render },
                Some(&capture.info.metrics),
            )
            .expect("the frame's metrics");
        pipelines.push(offscreen.renderer().pipeline_count());
        particles.push(capture.info.metrics.live_particles);
    }
    session.finish().expect("finish");

    let shot = particles
        .iter()
        .position(|&live| live > 0)
        .expect("the shot's particles are drawn");
    assert!(
        shot >= click as usize,
        "particles before the click: {particles:?}"
    );
    assert_eq!(
        pipelines[shot],
        pipelines[shot - 1],
        "the frame of the first shot compiles no pipeline: {pipelines:?}"
    );
    assert_eq!(
        pipelines.last(),
        pipelines.get(1),
        "no frame after the first compiles one: {pipelines:?}"
    );

    // The session's own frame metrics (`metrics.jsonl`, ADR-0112): the first shot's frame is
    // not an outlier among the frames after the world's first one, which loads everything.
    let text = fs::read_to_string(out.join("metrics.jsonl")).expect("metrics.jsonl");
    let times: Vec<u64> = text
        .lines()
        .filter_map(
            |line| match serde_json::from_str(line).expect("a metrics line") {
                MetricsEntry::Frame(frame) => Some(frame.extract_ns + frame.render_ns),
                MetricsEntry::Tick(_) => None,
            },
        )
        .collect();
    assert_eq!(times.len(), frames as usize, "one line per frame");
    let first_shot = times[shot];
    let mut others: Vec<u64> = times[1..]
        .iter()
        .enumerate()
        .filter(|(index, _)| index + 1 != shot)
        .map(|(_, time)| *time)
        .collect();
    let typical = median(&mut others);
    // The numbers, for the reports (visible with `--nocapture`).
    eprintln!(
        "first shot frame {:.2} ms, median of the frames after the first {:.2} ms, first frame \
         {:.2} ms",
        first_shot as f64 / 1e6,
        typical as f64 / 1e6,
        times[0] as f64 / 1e6
    );
    // WARP, the DX12 software rasterizer of Windows (the GitHub Windows runners have no GPU),
    // translates a shader to CPU code the first time a draw uses it, not when the pipeline is
    // created: a first use costs seconds there even with every pipeline created in advance, so
    // only the pipeline count above says anything on WARP (ADR-0193). lavapipe compiles at
    // pipeline creation and keeps the timing check.
    let adapter = offscreen.adapter();
    if adapter.is_software() && adapter.backend == GpuBackend::Dx12 {
        eprintln!(
            "timing check skipped on {} (WARP compiles shaders at their first use)",
            adapter.name
        );
        return;
    }
    // A pipeline compiled in that frame costs tens of milliseconds on a GPU and seconds on
    // lavapipe; the bound leaves room for a busy machine.
    let bound = typical * 4 + 30_000_000;
    assert!(
        first_shot <= bound,
        "the first shot's frame took {:.1} ms, the median of the others {:.1} ms",
        first_shot as f64 / 1e6,
        typical as f64 / 1e6
    );
}
