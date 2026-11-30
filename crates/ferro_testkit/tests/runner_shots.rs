//! Screenshots of the scenario runner (ADR-0200): skipped with the reason without a capture or
//! an output folder; with a GPU taken into `shots/` with their sidecars, compared with their
//! golden references, and failed when their camera is gone.
//!
//! The tests with a GPU write `skipped <test>: <reason>` on stderr and pass without a usable
//! adapter, unless `FERRO_GPU_REQUIRE=1` (ADR-0023).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ferro_app::render::Offscreen;
use ferro_app::{AppBuilder, Game, Phase};
use ferro_core::{ContentRoot, SimTime};
use ferro_ecs::{Component, Entity, World};
use ferro_render::AdapterRequest;
use ferro_testkit::golden::gate::GateDecision;
use ferro_testkit::golden::{GoldenContext, GoldenSettings, GoldenStatus};
use ferro_testkit::runner::{
    self, GoldenMode, RunnerOptions, SHOTS_NEED_A_FOLDER, SHOTS_NOT_REQUESTED, ScenarioRun,
    ShotCapture, Shots,
};
use ferro_testkit::scenario::{Scenario, ScenarioOutcome, ShotStatus};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Despawns its entity at the end of tick `at`.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Doomed {
    at: u64,
}

fn doom(world: &mut World) {
    let tick = world.resource::<SimTime>().tick.0;
    let due: Vec<Entity> = world
        .query::<&Doomed>()
        .iter()
        .filter(|(_, doomed)| doomed.at == tick)
        .map(|(entity, _)| entity)
        .collect();
    for entity in due {
        world.commands().despawn(entity);
    }
}

fn setup(builder: &mut AppBuilder) {
    builder
        .register::<Doomed>()
        .add_system(Phase::Gameplay, "doom", doom);
}

/// The test game; its content folder is written by each test.
const GAME: Game = Game {
    name: "shots",
    description: "a camera, a floor and a box for the screenshot tests",
    content_dir: concat!(env!("CARGO_TARGET_TMPDIR"), "/runner_shots_game/content"),
    setup,
};

/// A scene seen by the primary camera `cam`; `doomed` despawns the camera after tick 3.
fn scene(doomed: bool) -> String {
    let doom = if doomed { ", \"Doomed\": (at: 3)" } else { "" };
    format!(
        r#"Scene(seed: 2, entities: [
    (name: "floor", components: {{ "MeshRenderer": (primitive: Plane, material: "materials/grey.ron") }},
     transform: (scale: (10, 1, 10))),
    (name: "box", components: {{ "MeshRenderer": (primitive: Cube, material: "materials/red.ron") }},
     transform: (pos: (0, 0.5, -3), yaw_deg: 30)),
    (name: "cam", components: {{ "Camera": (primary: true){doom} }},
     transform: (pos: (0, 1.5, 2), pitch_deg: -11.3)),
])"#
    )
}

/// A fresh test folder with a content folder holding the two scenes.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("runner_shots")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    let content = dir.join("content");
    for (file, text) in [
        ("scenes/still.ron", scene(false)),
        ("scenes/doomed.ron", scene(true)),
        (
            "materials/grey.ron",
            "Material(albedo_tint: (0.5, 0.5, 0.5))".to_owned(),
        ),
        (
            "materials/red.ron",
            "Material(albedo_tint: (0.8, 0.05, 0.05))".to_owned(),
        ),
    ] {
        let path = content.join(file);
        fs::create_dir_all(path.parent().expect("a folder")).expect("create the folder");
        fs::write(path, text).expect("write the file");
    }
    dir
}

/// A scenario of `scene` with screenshots after ticks 1 and 4, at 64 x 36.
fn scenario(scene: &str) -> Scenario {
    let text = format!(
        "Scenario(scene: \"scenes/{scene}.ron\", seed: 2, run_ticks: 6, shots: [1, 4], \
         shot_size: (64, 36), expect: [NoErrors])"
    );
    Scenario::parse(&text, "scenarios/test.ron").expect("a valid scenario")
}

fn options(out_dir: Option<PathBuf>) -> RunnerOptions {
    RunnerOptions {
        file: "scenarios/test.ron".to_owned(),
        out_dir,
        command: vec!["ferro".to_owned(), "scenario".to_owned()],
    }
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

/// Runs `scenario` in `dir` (content in `dir/content`, files in `dir/out`) with `shots`.
fn run(dir: &Path, scenario: &Scenario, shots: &mut Shots<'_>) -> ScenarioRun {
    let root = ContentRoot::new(dir.join("content"));
    runner::run_with_shots(
        &GAME,
        &root,
        scenario,
        &options(Some(dir.join("out"))),
        shots,
    )
    .expect("the scenario runs")
}

#[test]
fn screenshots_without_a_capture_are_skipped_with_the_reason() {
    let dir = folder("skipped");
    let root = ContentRoot::new(dir.join("content"));
    let still = scenario("still");
    let plain = runner::run(&GAME, &root, &still, &options(None)).expect("it runs");
    let shots = &plain.result.report.shots;
    assert_eq!(shots.len(), 2);
    assert!(
        shots.iter().all(|shot| shot.status == ShotStatus::Skipped
            && shot.reason.as_deref() == Some(SHOTS_NOT_REQUESTED)),
        "{shots:?}"
    );
    assert_eq!(plain.result.outcome, ScenarioOutcome::Passed);
    let mut skip = Shots::Skip("no adapter here".to_owned());
    let skipped = run(&dir, &still, &mut skip);
    assert_eq!(
        skipped.result.report.shots[1].reason.as_deref(),
        Some("no adapter here")
    );
    assert!(skipped.record.shots.is_empty() && skipped.goldens.is_empty());
    assert!(!dir.join("out").join("shots").exists());
}

#[test]
fn screenshots_are_taken_into_the_shots_folder() {
    let dir = folder("taken");
    let content = dir.join("content");
    let Some(mut offscreen) = offscreen(&content) else {
        return;
    };
    let still = scenario("still");
    // Without an output folder there is nowhere to write them.
    let mut shots = Shots::Capture(ShotCapture {
        offscreen: &mut offscreen,
        golden: None,
        mode: GoldenMode::IfReference,
    });
    let root = ContentRoot::new(&content);
    let nowhere =
        runner::run_with_shots(&GAME, &root, &still, &options(None), &mut shots).expect("it runs");
    assert_eq!(
        nowhere.result.report.shots[0].reason.as_deref(),
        Some(SHOTS_NEED_A_FOLDER)
    );
    // A stale screenshot of an earlier run is removed.
    let shots_dir = dir.join("out").join("shots");
    fs::create_dir_all(&shots_dir).expect("the folder");
    fs::write(shots_dir.join("old_7.png"), "x").expect("a stale file");
    let taken = run(&dir, &still, &mut shots);
    let report = &taken.result.report;
    assert_eq!(taken.result.outcome, ScenarioOutcome::Passed, "{report}");
    let found: Vec<(u64, ShotStatus, Option<String>)> = report
        .shots
        .iter()
        .map(|shot| {
            (
                shot.tick,
                shot.status,
                shot.path.as_ref().map(|p| p.display().to_string()),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (1, ShotStatus::Taken, Some("shots/cam_1.png".to_owned())),
            (4, ShotStatus::Taken, Some("shots/cam_4.png".to_owned())),
        ]
    );
    assert!(
        !shots_dir.join("old_7.png").exists(),
        "the stale file is gone"
    );
    let image =
        ferro_testkit::image_io::load_rgba(&shots_dir.join("cam_4.png")).expect("the image");
    assert_eq!(image.dimensions(), (64, 36));
    // The red box is in the middle of the view, the grey floor below it.
    let middle = image.get_pixel(32, 18).0;
    assert!(middle[0] > middle[1] + 40, "the box: {middle:?}");
    let sidecar: Value = serde_json::from_str(
        &fs::read_to_string(shots_dir.join("cam_4.json")).expect("the sidecar"),
    )
    .expect("JSON");
    assert_eq!(sidecar["scene"], "scenes/still.ron");
    assert_eq!(
        (sidecar["tick"].as_u64(), sidecar["camera"].as_str()),
        (Some(4), Some("cam"))
    );
    assert_eq!(
        (sidecar["width"].as_u64(), sidecar["height"].as_u64()),
        (Some(64), Some(36))
    );
    for file in ["shots/cam_1.png", "shots/cam_1.json", "shots/cam_4.png"] {
        assert!(taken.files.iter().any(|f| f == file), "{:?}", taken.files);
        assert!(
            taken.run.files.iter().any(|f| f == file),
            "run.json lists {file}"
        );
    }
    assert!(taken.goldens.is_empty(), "no golden context");
    let text = report.to_string();
    assert!(
        !text.contains("screenshot at tick"),
        "taken screenshots need no line: {text}"
    );

    // The captures read the world and never write it (ADR-0200): the same run without
    // screenshots has the same state at every tick, the same events and the same outcome.
    let plain_dir = dir.join("plain");
    let plain = runner::run(&GAME, &root, &still, &options(Some(plain_dir.clone())))
        .expect("the scenario runs without screenshots");
    assert_eq!(plain.result.final_hash, taken.result.final_hash);
    assert_eq!(plain.result.completed_ticks, taken.result.completed_ticks);
    assert_eq!(plain.result.outcome, taken.result.outcome);
    assert_eq!(plain.result.report.counts, report.counts);
    assert_eq!(plain.record.events, taken.record.events);
    assert_eq!(plain.record.snapshots, taken.record.snapshots);
    assert_eq!(plain.run.hashes.len(), 6, "a hash per tick");
    assert_eq!(plain.run.hashes, taken.run.hashes);
    for file in ["hashes.jsonl", "events.jsonl"] {
        let read = |folder: &Path| fs::read_to_string(folder.join(file)).expect("a run file");
        assert_eq!(read(&plain_dir), read(&dir.join("out")), "{file}");
    }
}

#[test]
fn screenshots_are_compared_with_their_golden_references() {
    let dir = folder("goldens");
    let content = dir.join("content");
    let Some(mut offscreen) = offscreen(&content) else {
        return;
    };
    let still = scenario("still");
    let output = dir.join("golden-output");
    // Every adapter compares here: the references are rendered by this one.
    let context = |bless: bool| {
        GoldenContext::with_gate(
            &content,
            GoldenSettings {
                bless,
                ..GoldenSettings::new(&output)
            },
            GateDecision::Run,
        )
    };
    let compare = context(false);
    let capture = |offscreen: &mut Offscreen, mode: GoldenMode| {
        run(
            &dir,
            &still,
            &mut Shots::Capture(ShotCapture {
                offscreen,
                golden: Some(&compare),
                mode,
            }),
        )
    };
    // No reference yet: `ferro scenario` (IfReference) takes them without comparing.
    let first = capture(&mut offscreen, GoldenMode::IfReference);
    assert!(first.record.shot_goldens.is_empty() && first.goldens.is_empty());
    let reference = content.join("golden/scenario-test/cam_1.png");
    fs::create_dir_all(reference.parent().expect("a folder")).expect("the golden folder");
    fs::copy(dir.join("out/shots/cam_1.png"), &reference).expect("the reference");

    let second = capture(&mut offscreen, GoldenMode::IfReference);
    let golden = second.result.report.shots[0]
        .golden
        .clone()
        .expect("compared");
    assert_eq!(golden.status, GoldenStatus::Passed, "{}", golden.message);
    assert_eq!(golden.reference, "golden/scenario-test/cam_1.png");
    assert!(
        !golden.message.contains(&*content.to_string_lossy()),
        "no absolute paths in report.json: {}",
        golden.message
    );
    assert!(golden.comparison.is_some());
    assert!(
        second.result.report.shots[1].golden.is_none(),
        "no reference"
    );
    assert_eq!(second.goldens.len(), 1);
    assert!(output.join("scenario-test/cam_1.json").is_file());
    assert_eq!(second.result.outcome, ScenarioOutcome::Passed);

    // `ferro golden` (Always): the screenshot without a reference is missing.
    let always = capture(&mut offscreen, GoldenMode::Always);
    let missing = always.result.report.shots[1]
        .golden
        .as_ref()
        .expect("checked");
    assert_eq!(missing.status, GoldenStatus::Missing);
    assert_eq!(always.result.outcome, ScenarioOutcome::Failed);

    // A reference that differs fails the scenario, with the diff in the output folder.
    let mut changed = ferro_testkit::image_io::load_rgba(&reference).expect("the reference");
    for x in 0..32 {
        for y in 0..18 {
            changed.put_pixel(x, y, ferro_testkit::Rgba([255, 0, 255, 255]));
        }
    }
    ferro_testkit::image_io::save_png(&reference, &changed).expect("save");
    let third = capture(&mut offscreen, GoldenMode::IfReference);
    let failed = third.result.report.shots[0]
        .golden
        .as_ref()
        .expect("checked");
    assert_eq!(failed.status, GoldenStatus::Failed);
    assert_eq!(third.result.outcome, ScenarioOutcome::Failed);
    assert!(output.join("scenario-test/cam_1.diff.png").is_file());
    assert!(
        third
            .result
            .report
            .to_string()
            .contains("screenshot at tick 1: golden failed"),
        "{}",
        third.result.report
    );

    // Blessing rewrites the existing reference (canonical environment only, here forced).
    let bless = context(true);
    let blessed = run(
        &dir,
        &still,
        &mut Shots::Capture(ShotCapture {
            offscreen: &mut offscreen,
            golden: Some(&bless),
            mode: GoldenMode::IfReference,
        }),
    );
    assert_eq!(
        blessed.result.report.shots[0]
            .golden
            .as_ref()
            .map(|g| g.status),
        Some(GoldenStatus::Blessed)
    );
    assert_eq!(blessed.result.outcome, ScenarioOutcome::Passed);
    let rewritten = ferro_testkit::image_io::load_rgba(&reference).expect("the reference");
    assert_ne!(
        rewritten, changed,
        "the render replaced the changed reference"
    );

    // A reference that cannot be read (a Git LFS pointer) is a failed golden of a taken
    // screenshot, with what to do.
    fs::write(
        &reference,
        "version https://git-lfs.github.com/spec/v1\noid sha256:00\nsize 1\n",
    )
    .expect("a pointer");
    let pointer = capture(&mut offscreen, GoldenMode::IfReference);
    let shot = &pointer.result.report.shots[0];
    assert_eq!(shot.status, ShotStatus::Taken);
    let golden = shot.golden.as_ref().expect("checked");
    assert_eq!(golden.status, GoldenStatus::Failed);
    assert!(
        golden.message.contains("git lfs pull"),
        "{}",
        golden.message
    );
    assert_eq!(pointer.result.outcome, ScenarioOutcome::Failed);
}

#[test]
fn a_camera_that_is_gone_fails_its_screenshot() {
    let dir = folder("gone");
    let content = dir.join("content");
    let Some(mut offscreen) = offscreen(&content) else {
        return;
    };
    let doomed = run(
        &dir,
        &scenario("doomed"),
        &mut Shots::Capture(ShotCapture {
            offscreen: &mut offscreen,
            golden: None,
            mode: GoldenMode::IfReference,
        }),
    );
    let report = &doomed.result.report;
    assert_eq!(report.shots[0].status, ShotStatus::Taken);
    assert_eq!(report.shots[1].status, ShotStatus::Failed);
    let reason = report.shots[1].reason.as_deref().unwrap_or_default();
    assert!(reason.starts_with("the screenshot failed: "), "{reason}");
    assert_eq!(doomed.result.outcome, ScenarioOutcome::Failed, "{report}");
    assert!(!report.passed);
    assert_eq!(report.counts.passed, 1, "the expectations still pass");
}
