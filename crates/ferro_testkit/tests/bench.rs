//! A short bench of a small scene (ADR-0203): the run files, `bench.json` with its statistics
//! and counters, the image of the last frame, the comparison with itself as a baseline, and a
//! frame that cannot be rendered.
//!
//! The tests need a GPU: without a usable adapter they write `skipped <test>: <reason>` on
//! stderr and pass, unless `FERRO_GPU_REQUIRE=1` (ADR-0023).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ferro_app::render::{CameraChoice, Offscreen, ShotSpec, View};
use ferro_app::{App, AppBuilder, Game, Phase};
use ferro_core::{AssetPath, ContentRoot, Transform};
use ferro_ecs::{Component, World};
use ferro_render::AdapterRequest;
use ferro_testkit::bench::{
    self, BENCH_JSON, BenchError, BenchOptions, BenchReport, BuildInfo, TimeStatus, Tolerance,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Turns its entity a little every tick, so the bench has a system to time.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Spin {
    degrees_per_tick: f32,
}

fn spin(world: &mut World) {
    let spinning: Vec<_> = world
        .query::<&Spin>()
        .iter()
        .map(|(entity, spin)| (entity, spin.degrees_per_tick))
        .collect();
    for (entity, degrees) in spinning {
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            transform.rotation *= ferro_core::math::Quat::from_rotation_y(degrees.to_radians());
        }
    }
}

fn setup(builder: &mut AppBuilder) {
    builder
        .register::<Spin>()
        .add_system(Phase::Gameplay, "spin", spin);
}

/// The test game; its content folder is written by each test.
const GAME: Game = Game {
    name: "bench",
    description: "a camera, a floor and a spinning box for the bench tests",
    content_dir: concat!(env!("CARGO_TARGET_TMPDIR"), "/bench_game/content"),
    setup,
};

/// A fresh test folder whose content folder holds `scenes/box.ron`.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("bench")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    for (file, text) in [
        (
            "scenes/box.ron",
            r#"Scene(seed: 3, entities: [
    (name: "floor", components: { "MeshRenderer": (primitive: Plane, material: "materials/grey.ron") },
     transform: (scale: (10, 1, 10))),
    (name: "box", components: { "MeshRenderer": (primitive: Cube, material: "materials/red.ron"),
                                "Spin": (degrees_per_tick: 2.0) },
     transform: (pos: (0, 0.5, -3))),
    (name: "cam", components: { "Camera": (primary: true) },
     transform: (pos: (0, 1.5, 2), pitch_deg: -11.3)),
])"#,
        ),
        (
            "materials/grey.ron",
            "Material(albedo_tint: (0.5, 0.5, 0.5))",
        ),
        (
            "materials/red.ron",
            "Material(albedo_tint: (0.8, 0.05, 0.05))",
        ),
    ] {
        let path = dir.join("content").join(file);
        fs::create_dir_all(path.parent().expect("a folder")).expect("create the folder");
        fs::write(path, text).expect("write the file");
    }
    dir
}

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures.
fn gpu_required() -> bool {
    matches!(
        std::env::var("FERRO_GPU_REQUIRE").as_deref().map(str::trim),
        Ok("1" | "true")
    )
}

/// A renderer for `content`, or `None` (after reporting the skip) without a usable adapter.
fn offscreen(content: &Path) -> Option<Offscreen> {
    match Offscreen::new(&AdapterRequest::from_env(), ContentRoot::new(content)) {
        Ok(offscreen) => Some(offscreen),
        Err(error) if error.is_no_adapter() => {
            assert!(
                !gpu_required(),
                "FERRO_GPU_REQUIRE is set, but no adapter is usable: {error}"
            );
            let test = std::thread::current()
                .name()
                .unwrap_or("a GPU test")
                .to_owned();
            // A failed write to stderr has nowhere else to go.
            let _ = writeln!(std::io::stderr(), "skipped {test}: {error}");
            None
        }
        Err(error) => panic!("GPU setup failed: {error}"),
    }
}

/// The app of the box scene of `dir`.
fn app(dir: &Path) -> App {
    let root = ContentRoot::new(dir.join("content"));
    GAME.scene_app(
        &root,
        &AssetPath::parse("scenes/box.ron").expect("a path"),
        None,
    )
    .expect("the scene loads")
    .app
}

/// A bench of 4 frames after 2 of warmup at 64 x 36, from `camera`, into `dir/out`.
fn options(dir: &Path, camera: Option<&str>) -> BenchOptions {
    BenchOptions {
        frames: 4,
        warmup: 2,
        spec: ShotSpec {
            camera: CameraChoice::from_name(camera),
            view: View::LIT,
            width: 64,
            height: 36,
        },
        out_dir: dir.join("out"),
        command: vec!["ferro".to_owned(), "bench".to_owned()],
        scene: "scenes/box.ron".to_owned(),
        input: None,
        set: Vec::new(),
        build: BuildInfo::current(Vec::new()),
    }
}

#[test]
fn a_bench_measures_ticks_systems_passes_and_counters() {
    let dir = folder("measured");
    let Some(mut offscreen) = offscreen(&dir.join("content")) else {
        return;
    };
    let mut app = app(&dir);
    let run = bench::run(&mut app, &mut offscreen, &options(&dir, None)).expect("the bench runs");
    let report = &run.report;
    let setup = &report.setup;
    assert_eq!(
        (setup.camera.as_str(), setup.width, setup.height),
        ("cam", 64, 36)
    );
    assert_eq!((setup.frames, setup.warmup, setup.seed), (4, 2, 3));
    assert_eq!(setup.view, "lit");
    assert_eq!(
        app.current_tick().0,
        6,
        "warmup and measured frames, one tick each"
    );
    // Times of the measured ticks and frames only.
    assert_eq!(report.cpu.tick_ms.samples, 4);
    assert_eq!(report.cpu.capture_ms.samples, 4);
    let spin = report
        .cpu
        .systems
        .iter()
        .find(|system| system.name == "spin")
        .expect("the game's system is timed");
    assert_eq!((spin.phase, spin.ms.samples), (Phase::Gameplay, 4));
    let passes: Vec<&str> = report.gpu.passes.iter().map(|p| p.name.as_str()).collect();
    assert!(
        passes.starts_with(&["shadow"]) && passes.ends_with(&["tonemap"]),
        "{passes:?}"
    );
    if report.adapter.timestamp_queries {
        let frame = report.gpu.frame_ms.expect("timed");
        assert_eq!(frame.samples, 4);
        assert!(frame.median > 0.0 && report.gpu.fps_median.is_some());
    } else {
        assert_eq!(report.gpu.frame_ms, None);
        assert!(run.warnings.iter().any(|w| w == bench::NO_TIMESTAMPS));
    }
    assert_eq!(
        report.counters["instances"].median, 2,
        "the floor and the box"
    );
    assert!(report.counters["texture_bytes"].max > 0);
    assert_eq!(report.adapter.key, bench::adapter_key(offscreen.adapter()));

    // The files: the run files, bench.json and the last frame with its sidecar.
    let out = dir.join("out");
    for file in [
        "run.json",
        "events.jsonl",
        "metrics.jsonl",
        "hashes.jsonl",
        "snapshot.json",
        BENCH_JSON,
        "shots/cam_5.png",
        "shots/cam_5.json",
    ] {
        assert!(out.join(file).is_file(), "{file}");
        assert!(
            run.run.files.iter().any(|listed| listed == file),
            "{file} in run.json"
        );
    }
    let text = fs::read_to_string(out.join(BENCH_JSON)).expect("bench.json");
    let read = BenchReport::from_json(&text, "bench.json").expect("a report");
    assert_eq!(&read, report);

    // Compared with itself it passes; a baseline four times faster makes it regress (the
    // comparison reads the minimum of each series).
    let same = bench::compare(&read, report, Tolerance::default()).expect("comparable");
    assert!(same.passed());
    let mut faster = read.clone();
    faster.cpu.capture_ms.min /= 4.0;
    let tolerance = Tolerance {
        relative: 0.25,
        noise_floor_ms: 0.0,
    };
    let slower = bench::compare(&faster, report, tolerance).expect("comparable");
    assert!(!slower.passed());
    assert_eq!(
        slower
            .with_status(TimeStatus::Regressed)
            .map(|change| change.series.as_str())
            .collect::<Vec<_>>(),
        ["cpu.capture"]
    );
}

#[test]
fn a_frame_that_cannot_be_rendered_ends_the_bench_with_its_files() {
    let dir = folder("no_camera");
    let Some(mut offscreen) = offscreen(&dir.join("content")) else {
        return;
    };
    let mut app = app(&dir);
    // The report of an earlier bench in the same folder must not pass for this one's.
    let stale = dir.join("out").join(BENCH_JSON);
    fs::create_dir_all(stale.parent().expect("a folder")).expect("the output folder");
    fs::write(&stale, "{\"version\": 1}").expect("a stale report");
    let error = bench::run(&mut app, &mut offscreen, &options(&dir, Some("nobody")))
        .expect_err("no such camera");
    assert!(
        matches!(error, BenchError::Shot { tick: 0, .. }),
        "the first frame: {error}"
    );
    let run: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir.join("out").join("run.json")).expect("run.json is written"),
    )
    .expect("JSON");
    assert_eq!(run["completed"], false);
    assert!(!dir.join("out").join(BENCH_JSON).exists());
    assert!(
        run["files"]
            .as_array()
            .is_some_and(|files| !files.iter().any(|file| file == BENCH_JSON)),
        "run.json does not list a report that was not written: {run}"
    );
    let mut zero = options(&dir, None);
    zero.frames = 0;
    assert!(matches!(
        bench::run(&mut app, &mut offscreen, &zero),
        Err(BenchError::NoFrames)
    ));
}
