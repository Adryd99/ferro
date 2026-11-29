//! GPU tests of the effects reference scene (ADR-0152, ADR-0153): every effect and decal shows
//! up where and when it happens, probed in the image. Without a usable adapter every test
//! writes `skipped ...` on the process stderr and passes; with `FERRO_GPU_REQUIRE=1` it fails
//! instead (ADR-0023).

mod support;

use ferro_core::math::Vec3;
use ferro_render::effects::{self, ARROW, BLOOD, IMPACT, MUZZLE, SCORCH, TRACER_SPEED};
use ferro_render::{Capture, RenderScene, RenderSettings, Renderer};
use support::{HEIGHT, WIDTH, luma, pixel_of, renderer};

/// The darkest luma of the 3x3 pixels around `point` in `capture` of `scene`.
fn darkest(capture: &Capture, scene: &RenderScene, point: Vec3) -> f32 {
    let (x, y) = pixel_of(scene, point);
    let mut best = f32::MAX;
    for py in y.saturating_sub(1)..=(y + 1).min(HEIGHT - 1) {
        for px in x.saturating_sub(1)..=(x + 1).min(WIDTH - 1) {
            best = best.min(luma(capture.image.pixel(px, py)));
        }
    }
    best
}

/// How much more red and green than blue the 3x3 pixels around `point` show at most: the
/// yellow of the painted arrow.
fn yellowness(capture: &Capture, scene: &RenderScene, point: Vec3) -> i32 {
    let (x, y) = pixel_of(scene, point);
    let mut best = i32::MIN;
    for py in y.saturating_sub(1)..=(y + 1).min(HEIGHT - 1) {
        for px in x.saturating_sub(1)..=(x + 1).min(WIDTH - 1) {
            let [r, g, b, _] = capture.image.pixel(px, py).map(i32::from);
            best = best.max((r - b).min(g - b));
        }
    }
    best
}

/// The brightest luma of the 3x3 pixels around `point` in `capture` of `scene`.
fn brightest(capture: &Capture, scene: &ferro_render::RenderScene, point: Vec3) -> f32 {
    let (x, y) = pixel_of(scene, point);
    let mut best = 0.0_f32;
    for py in y.saturating_sub(1)..=(y + 1).min(HEIGHT - 1) {
        for px in x.saturating_sub(1)..=(x + 1).min(WIDTH - 1) {
            best = best.max(luma(capture.image.pixel(px, py)));
        }
    }
    best
}

fn shot(renderer: &mut Renderer, scene: &effects::EffectsScene, tick: u64) -> Capture {
    renderer
        .capture(
            &scene.at(effects::tick_time(tick)),
            &RenderSettings::default(),
            WIDTH,
            HEIGHT,
        )
        .expect("capture")
}

#[test]
fn every_reference_effect_shows_where_and_when_it_happens() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = effects::build(&mut renderer).expect("effects scene");
    let frame = scene.at(0.0);

    // Tick 1: the flash at the muzzle and the tracer on its way are bright, the wall where the
    // round will hit is not yet.
    let first = shot(&mut renderer, &scene, 1);
    let aim = (IMPACT - MUZZLE).normalize();
    let head = TRACER_SPEED * effects::tick_time(1) as f32;
    let tracer = MUZZLE + aim * (0.5 * head);
    assert!(brightest(&first, &frame, MUZZLE) > 220.0, "muzzle flash");
    assert!(brightest(&first, &frame, tracer) > 220.0, "tracer");
    let wall = brightest(&first, &frame, IMPACT);
    assert!(wall < 170.0, "no impact before the round arrives: {wall}");
    let metrics = &first.info.metrics;
    assert!(metrics.live_particles > 0);
    assert_eq!(
        metrics.pass("transparent").map(|pass| pass.draw_calls),
        Some(metrics.particle_draw_calls),
        "the scene has no transparent meshes: every draw of the pass is an emitter"
    );

    // Tick 5: the tracer is gone, the impact flashes and the blood mist is red.
    let impact = shot(&mut renderer, &scene, 5);
    assert!(
        brightest(&impact, &frame, tracer) < 200.0,
        "the tracer is gone"
    );
    assert!(
        brightest(&impact, &frame, IMPACT) > 200.0,
        "impact flash and sparks"
    );
    let (x, y) = pixel_of(&frame, BLOOD);
    let [r, g, b, _] = impact.image.pixel(x, y);
    assert!(
        i32::from(r) > i32::from(g) + 60 && i32::from(r) > i32::from(b) + 60,
        "blood mist: {:?}",
        [r, g, b]
    );

    // Tick 40: the flash is over; the smoke, dust, sparks and droplets live on.
    let late = shot(&mut renderer, &scene, 40);
    let flash = brightest(&late, &frame, MUZZLE);
    assert!(flash < 200.0, "the flash is over: {flash}");
    assert!(late.info.metrics.live_particles > 40);
}

#[test]
fn the_holes_and_floor_decals_show_where_they_are_and_the_dummy_takes_none() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = effects::build(&mut renderer).expect("effects scene");
    let settings = RenderSettings::default();
    let mut capture = |frame: &RenderScene| {
        renderer
            .capture(frame, &settings, WIDTH, HEIGHT)
            .expect("capture")
    };
    let without_decals = |frame: &RenderScene| {
        let mut bare = frame.clone();
        bare.decals.clear();
        bare.bullet_holes.clear();
        bare
    };

    // Five seconds after the shot the particles at the wall are gone: the round's hole is a
    // dark spot in the plaster; at tick 1 the round has not arrived and there is no hole yet.
    let close = scene
        .frame("decals", effects::tick_time(640))
        .expect("close-up");
    let holes = capture(&close);
    let plaster = capture(&without_decals(&close));
    let hole = darkest(&holes, &close, IMPACT);
    let wall = darkest(&plaster, &close, IMPACT);
    assert!(hole + 40.0 < wall, "hole {hole}, plaster {wall}");
    let early = scene
        .frame("decals", effects::tick_time(1))
        .expect("close-up");
    let before = darkest(&capture(&early), &early, IMPACT);
    assert!(
        (before - wall).abs() < 4.0,
        "no hole yet: {before} against {wall}"
    );
    // Ten holes (the oldest has faded out, the dummy's is behind the camera) and the dirt along
    // the foot of the wall, whose bounding sphere reaches into the view.
    assert_eq!(holes.info.metrics.visible_decals, 11);

    // From the shot camera: the yellow arrow on the floor and the scorch under the smoke; the
    // dummy's material takes no decals, so the hole on it changes no pixel.
    let wide = scene.frame("shot", 5.0).expect("shot camera");
    let with = capture(&wide);
    let bare = capture(&without_decals(&wide));
    let arrow = ARROW + Vec3::new(0.0, 0.0, 0.15);
    let (painted, floor) = (
        yellowness(&with, &wide, arrow),
        yellowness(&bare, &wide, arrow),
    );
    assert!(painted > floor + 30, "arrow {painted}, floor {floor}");
    let soot = SCORCH + Vec3::new(0.1, 0.0, 0.15);
    let (scorched, clean) = (darkest(&with, &wide, soot), darkest(&bare, &wide, soot));
    assert!(scorched + 5.0 < clean, "scorch {scorched}, floor {clean}");
    // Without the post chain: the bloom spreads the other decals' changes over the image.
    let local = RenderSettings::default().without_post();
    let mut capture_local = |frame: &RenderScene| {
        renderer
            .capture(frame, &local, WIDTH, HEIGHT)
            .expect("capture")
    };
    let (with, bare) = (capture_local(&wide), capture_local(&without_decals(&wide)));
    let (x, y) = pixel_of(&wide, BLOOD);
    for py in y - 3..=y + 3 {
        for px in x - 3..=x + 3 {
            assert_eq!(
                with.image.pixel(px, py),
                bare.image.pixel(px, py),
                "the dummy at ({px}, {py})"
            );
        }
    }
}
