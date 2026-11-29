//! GPU tests of the effects reference scene (ADR-0152): every effect shows up where and when
//! it happens, probed in the image. Without a usable adapter every test writes `skipped ...`
//! on the process stderr and passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

mod support;

use ferro_core::math::Vec3;
use ferro_render::effects::{self, BLOOD, IMPACT, MUZZLE, TRACER_SPEED};
use ferro_render::{Capture, RenderSettings, Renderer};
use support::{HEIGHT, WIDTH, luma, pixel_of, renderer};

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
