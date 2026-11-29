//! Golden images of the renderer (design §9, ADR-0008, ADR-0070, ADR-0106, ADR-0152): the style
//! reference scene from its four cameras, four diagnostic views of its overview, the demo scene
//! and four frozen frames of the effects reference scene (particles and decals, from its two
//! cameras), at 960x540 with the default settings.
//! References live in `content/golden/<scene>/`.
//!
//! The tests are `#[ignore]`d and compare only in the canonical environment (Linux + lavapipe
//! with the pinned Mesa and the variables of CLAUDE.md); elsewhere every golden is reported as
//! `skipped` on stderr. Run them with `cargo test -p ferro_render -- --ignored golden`;
//! `FERRO_GOLDEN_BLESS=1` rewrites the references after the new images have been opened and
//! checked, `FERRO_GOLDEN_REQUIRE=1` turns skips into failures (CI).

mod support;

use std::path::Path;

use ferro_render::effects::{self, EffectsScene};
use ferro_render::reference::{self, ReferenceScene};
use ferro_render::{
    AdapterInfo, AdapterRequest, DebugView, Gpu, RenderScene, RenderSettings, Renderer, demo,
};
use ferro_testkit::golden::{AdapterIdentity, GateDecision, GoldenSettings};
use ferro_testkit::{GoldenContext, GoldenId, GoldenReport, ImageTolerance, RgbaImage};
use support::gpu_required;

/// Size of every golden image (design §9).
const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;

/// The identity the golden gate checks.
fn identity(info: &AdapterInfo) -> AdapterIdentity {
    AdapterIdentity {
        name: info.name.clone(),
        driver: info.driver.clone(),
        driver_info: info.driver_info.clone(),
        backend: info.backend.name().to_owned(),
    }
}

/// A renderer on the adapter chosen by the environment, or why there is none (a failure with
/// `FERRO_GPU_REQUIRE=1`).
fn open_renderer() -> Result<Renderer, String> {
    match Gpu::new(&AdapterRequest::from_env()) {
        Ok(gpu) => Ok(Renderer::new(gpu).expect("renderer on a working adapter")),
        Err(err) if err.is_no_adapter() => {
            assert!(
                !gpu_required(),
                "FERRO_GPU_REQUIRE is set, but no adapter is usable: {err}"
            );
            Err(format!("no usable GPU adapter: {err}"))
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    }
}

/// Renders `scene` with `settings` at the golden size.
fn render(renderer: &mut Renderer, scene: &RenderScene, settings: &RenderSettings) -> RgbaImage {
    let capture = renderer
        .capture(scene, settings, WIDTH, HEIGHT)
        .expect("capture");
    let image = capture.image;
    RgbaImage::from_raw(image.width(), image.height(), image.pixels().to_vec())
        .expect("an RGBA8 image")
}

/// Checks the goldens `names` of `scene` at tick 0, rendering each with `draw` only when this
/// machine compares goldens; every outcome is reported before the test fails on the bad ones.
fn check_goldens(
    scene: &str,
    names: &[String],
    mut draw: impl FnMut(&mut Renderer, &str) -> RgbaImage,
) {
    let frames: Vec<(String, u64)> = names.iter().map(|name| (name.clone(), 0)).collect();
    check_golden_frames(scene, &frames, |renderer, name, _| draw(renderer, name));
}

/// Checks the goldens `(name, tick)` of `scene` like [`check_goldens`], drawing each frame with
/// `draw(renderer, name, tick)`.
fn check_golden_frames(
    scene: &str,
    frames: &[(String, u64)],
    mut draw: impl FnMut(&mut Renderer, &str, u64) -> RgbaImage,
) {
    let settings = GoldenSettings::from_env().expect("FERRO_GOLDEN_* variables");
    let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("content");
    let (golden, mut renderer) = match open_renderer() {
        Ok(renderer) => {
            let adapter = identity(renderer.adapter_info());
            (
                GoldenContext::new(&content, settings, &adapter),
                Some(renderer),
            )
        }
        Err(reason) => {
            let gate = GateDecision::Skip {
                mismatches: vec![reason],
            };
            (GoldenContext::with_gate(&content, settings, gate), None)
        }
    };
    let reports: Vec<GoldenReport> = frames
        .iter()
        .map(|(name, tick)| {
            let id = GoldenId::new(scene, name, *tick).expect("golden name");
            match renderer.as_mut() {
                Some(renderer) if golden.should_render() => {
                    let image = draw(renderer, name, *tick);
                    golden.check(&id, &image, &ImageTolerance::default())
                }
                _ => golden.skipped(&id),
            }
            .expect("golden check")
        })
        .collect();
    let failures: Vec<&GoldenReport> = reports
        .iter()
        .filter(|report| report.status.is_failure())
        .collect();
    for report in reports.iter().filter(|r| !r.status.is_failure()) {
        report.assert_ok();
    }
    assert!(
        failures.is_empty(),
        "{} of {} goldens failed:\n{}",
        failures.len(),
        reports.len(),
        failures
            .iter()
            .map(|r| format!("- {} {}: {}", r.status, r.id, r.message))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The reference scene, built on first use by the renderer that draws it.
fn reference_scene<'a>(
    built: &'a mut Option<ReferenceScene>,
    renderer: &mut Renderer,
) -> &'a ReferenceScene {
    built.get_or_insert_with(|| reference::build(renderer).expect("reference scene"))
}

#[test]
#[ignore = "golden: `cargo test -p ferro_render -- --ignored golden` (canonical lavapipe, ADR-0008)"]
fn golden_style_reference_cameras_960x540() {
    let names: Vec<String> = reference::cameras()
        .iter()
        .map(|camera| camera.name.to_owned())
        .collect();
    let mut built = None;
    check_goldens(reference::SCENE, &names, |renderer, name| {
        let scene = reference_scene(&mut built, renderer)
            .seen_from(name)
            .expect("a reference camera");
        render(renderer, &scene, &RenderSettings::default())
    });
}

/// Diagnostic views of the overview golden: lighting alone, ambient occlusion, shadow cascades
/// and light clusters.
const OVERVIEW_VIEWS: [DebugView; 4] = [
    DebugView::Lighting,
    DebugView::Ao,
    DebugView::ShadowCascades,
    DebugView::LightClusters,
];

#[test]
#[ignore = "golden: `cargo test -p ferro_render -- --ignored golden` (canonical lavapipe, ADR-0008)"]
fn golden_style_reference_debug_views_960x540() {
    let names: Vec<String> = OVERVIEW_VIEWS
        .iter()
        .map(|view| format!("overview-{view}"))
        .collect();
    let mut built = None;
    check_goldens(reference::SCENE, &names, |renderer, name| {
        let view = OVERVIEW_VIEWS
            .into_iter()
            .find(|view| name == format!("overview-{view}"))
            .expect("a listed view");
        let scene = reference_scene(&mut built, renderer)
            .seen_from("overview")
            .expect("the overview camera");
        render(renderer, &scene, &RenderSettings::with_view(view))
    });
}

#[test]
#[ignore = "golden: `cargo test -p ferro_render -- --ignored golden` (canonical lavapipe, ADR-0008)"]
fn golden_demo_scene_960x540() {
    check_goldens("demo", &["main".to_owned()], |renderer, _| {
        let scene = demo::build(renderer).expect("demo scene");
        render(renderer, &scene, &RenderSettings::default())
    });
}

#[test]
#[ignore = "golden: `cargo test -p ferro_render -- --ignored golden` (canonical lavapipe, ADR-0008)"]
fn golden_effects_960x540() {
    let frames: Vec<(String, u64)> = effects::FRAMES
        .iter()
        .map(|&(camera, tick)| (camera.to_owned(), tick))
        .collect();
    let mut built: Option<EffectsScene> = None;
    check_golden_frames(effects::SCENE, &frames, |renderer, camera, tick| {
        let scene = built
            .get_or_insert_with(|| effects::build(renderer).expect("effects scene"))
            .frame(camera, effects::tick_time(tick))
            .expect("a camera of the scene");
        render(renderer, &scene, &RenderSettings::default())
    });
}
