//! GPU tests of baked light probes (ADR-0190): grids baked on the CPU, uploaded with
//! `add_probe_grid` and seen through the `probes` debug view. Pixel probes check the bounced
//! color of a sunlit red wall against the CPU evaluation of the same grid, and grids baked from
//! the sky alone against the renderer's own environment light (procedural sky, rotated HDR map).
//! Without a usable adapter every test reports `skipped` and passes; with `FERRO_GPU_REQUIRE=1`
//! it fails instead (ADR-0023).

mod support;

use ferro_core::Transform;
use ferro_core::math::{Mat4, Vec3};
use ferro_render::bake::{
    self, BakeEnvironment, BakeMaterial, BakeScene, BakeSettings, EquirectImage,
};
use ferro_render::{
    DebugView, Environment, MaterialDesc, MaterialModel, ProbeGrid, RenderScene, RenderSettings,
    Sky, Sun, procedural, sh,
};
use support::{HEIGHT, WIDTH, instance, linear, linear_of, lit, pixel_of, renderer, scene};

/// Linear settings showing the diffuse indirect light of a white surface.
fn probes_view() -> RenderSettings {
    RenderSettings {
        debug_view: DebugView::Probes,
        ..linear()
    }
}

/// The diffuse light (irradiance / π) of `grid` at `position` inside it for the unit `normal`,
/// as `probe_irradiance` in `shaders/indirect.wgsl` blends it: the eight nearest probes,
/// trilinear, each convolved and evaluated at the normal.
fn grid_diffuse(grid: &ProbeGrid, position: Vec3, normal: Vec3) -> Vec3 {
    let counts = grid.counts.map(|c| c as usize);
    let mut base = [0usize; 3];
    let mut fraction = [0.0f32; 3];
    for axis in 0..3 {
        if counts[axis] > 1 {
            let last = (counts[axis] - 1) as f32;
            let spacing = (grid.max[axis] - grid.min[axis]) / last;
            let local = ((position[axis] - grid.min[axis]) / spacing).clamp(0.0, last);
            base[axis] = (local.floor() as usize).min(counts[axis] - 2);
            fraction[axis] = local - base[axis] as f32;
        }
    }
    let mut value = Vec3::ZERO;
    for corner in 0..8 {
        let offset = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
        let mut weight = 1.0;
        let mut cell = [0usize; 3];
        for axis in 0..3 {
            cell[axis] = (base[axis] + offset[axis]).min(counts[axis] - 1);
            weight *= if offset[axis] == 1 {
                fraction[axis]
            } else {
                1.0 - fraction[axis]
            };
        }
        let index = (cell[2] * counts[1] + cell[1]) * counts[0] + cell[0];
        let probe = sh::convolve(&grid.coefficients[index]);
        value += Vec3::from(sh::evaluate(&probe, normal)) * weight;
    }
    value.max(Vec3::ZERO)
}

/// The linear color of the pixel showing `point`.
fn linear_at(capture: &ferro_render::Capture, scene: &RenderScene, point: Vec3) -> Vec3 {
    let (x, y) = pixel_of(scene, point);
    let pixel = capture.image.pixel(x, y);
    Vec3::new(
        linear_of(pixel[0]),
        linear_of(pixel[1]),
        linear_of(pixel[2]),
    )
}

#[test]
fn baked_probes_light_the_floor_with_the_red_wall_s_bounce() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let floor_mesh = procedural::plane(8.0, 8.0);
    let wall_mesh = procedural::block(Vec3::new(0.2, 2.5, 4.0));
    let wall_at = Mat4::from_translation(Vec3::new(1.6, 1.25, 0.0));
    let sun = Sun {
        direction: Vec3::new(0.6, -0.8, 0.0),
        color: [1.0; 3],
        intensity: 3.0,
    };
    let sky = Sky::uniform([0.0; 3]);

    // The bake: a white floor and a red wall in the sun, under a black sky.
    let mut baked = BakeScene {
        materials: vec![
            BakeMaterial::diffuse([0.7; 3]),
            BakeMaterial::diffuse([0.8, 0.1, 0.1]),
        ],
        sun,
        environment: BakeEnvironment::Sky(sky),
        ..BakeScene::default()
    };
    baked
        .add_mesh(&floor_mesh, Mat4::IDENTITY, 0)
        .expect("floor");
    baked.add_mesh(&wall_mesh, wall_at, 1).expect("wall");
    // The lowest layer is under the floor: those probes see its back and take the light of
    // the layer above (ADR-0190), so the floor between the two layers gets that light.
    let settings = BakeSettings {
        samples_per_probe: 512,
        threads: 3,
        ..BakeSettings::new([-2.5, -0.25, -1.5], [1.25, 1.75, 1.5], [6, 5, 4])
    };
    let output = bake::bake_with_progress(&baked, &settings, &|_| {}).expect("bake");
    let under_the_floor: Vec<usize> = (0..4)
        .flat_map(|z| (0..6).map(move |x| z * 5 * 6 + x))
        .collect();
    assert_eq!(output.report.invalid_probes, under_the_floor);
    let grid = output.grid;
    let probes = renderer.add_probe_grid("test/baked", &grid).expect("grid");

    // The same geometry on the GPU, seen from above the floor.
    let floor = renderer.add_mesh("test/floor", &floor_mesh).expect("mesh");
    let wall = renderer.add_mesh("test/wall", &wall_mesh).expect("mesh");
    let white = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.7; 3]),
    );
    let red = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.8, 0.1, 0.1]),
    );
    let mut view = scene(
        Vec3::new(-1.0, 3.0, 3.5),
        Vec3::new(0.2, 0.0, 0.0),
        vec![
            instance(floor, white, Transform::IDENTITY),
            instance(
                wall,
                red,
                Transform::from_translation(Vec3::new(1.6, 1.25, 0.0)),
            ),
        ],
    );
    view.sun = sun;
    view.sky = sky;
    view.probes = Some(probes);
    let capture = renderer
        .capture(&view, &probes_view(), WIDTH, HEIGHT)
        .expect("capture");

    let near = Vec3::new(1.15, 0.0, 0.3);
    let middle = Vec3::new(-0.4, 0.0, -0.9);
    let far = Vec3::new(-2.2, 0.0, 0.3);
    let near_gpu = linear_at(&capture, &view, near);
    let far_gpu = linear_at(&capture, &view, far);
    // The floor beside the wall is lit red by it; far from it there is little bounce.
    assert!(
        near_gpu.x > 0.06 && near_gpu.x > 2.5 * near_gpu.y,
        "red bounce beside the wall: {near_gpu}"
    );
    assert!(near_gpu.x > 2.0 * far_gpu.x, "{near_gpu} vs {far_gpu}");
    // The GPU shows the CPU's grid: the same blend of the same probes.
    for point in [near, middle, far] {
        let gpu = linear_at(&capture, &view, point);
        let cpu = grid_diffuse(&grid, point, Vec3::Y);
        assert!(
            gpu.abs_diff_eq(cpu, 0.012 + 0.04 * cpu.max_element()),
            "{point}: GPU {gpu}, CPU {cpu}"
        );
    }
}

/// A point of the sphere of radius `radius` around the origin, on the side facing +Z.
fn on_sphere(radius: f32, x: f32, y: f32) -> Vec3 {
    Vec3::new(x, y, (radius * radius - x * x - y * y).sqrt())
}

/// Bakes `environment` alone into a 2 x 2 x 2 grid around the origin.
fn sky_only_grid(environment: BakeEnvironment) -> ProbeGrid {
    let scene = BakeScene {
        environment,
        ..BakeScene::default()
    };
    let settings = BakeSettings {
        samples_per_probe: 2048,
        threads: 2,
        ..BakeSettings::new([-1.0; 3], [1.0; 3], [2, 2, 2])
    };
    bake::bake(&scene, &settings).expect("bake")
}

#[test]
fn probes_baked_from_the_sky_alone_match_the_renderer_s_environment_light() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(0.5, 64, 32))
        .expect("mesh");
    let white = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [1.0; 3]),
    );
    let mut view = scene(
        Vec3::new(0.0, 0.0, 2.5),
        Vec3::ZERO,
        vec![instance(sphere, white, Transform::IDENTITY)],
    );
    let points = [
        on_sphere(0.5, 0.0, 0.0),
        on_sphere(0.5, 0.0, 0.4),
        on_sphere(0.5, 0.0, -0.4),
        on_sphere(0.5, 0.4, 0.0),
        on_sphere(0.5, -0.4, 0.1),
    ];

    // The procedural sky, which the renderer bakes into its own environment maps.
    let sky = Sky {
        intensity: 1.3,
        ..Sky::default()
    };
    view.sky = sky;
    // A compass map rotated by 90 degrees and doubled, as an `Environment`.
    let compass = procedural::equirect(128, |d| {
        [
            0.1 + d.x.max(0.0),
            0.1 + d.y.max(0.0) * 0.6,
            0.1 + (-d.z).max(0.0),
        ]
    });
    let map = renderer
        .add_environment("test/compass", &compass)
        .expect("environment");
    let environment = Environment {
        intensity: 2.0,
        rotation_degrees: 90.0,
        ..Environment::new(map)
    };
    let cases = [
        (None, BakeEnvironment::Sky(sky)),
        (
            Some(environment),
            BakeEnvironment::Map {
                image: EquirectImage::from_texture(&compass).expect("map"),
                intensity: 2.0,
                rotation_degrees: 90.0,
            },
        ),
    ];
    for (renderer_environment, baked_environment) in cases {
        view.environment = renderer_environment;
        view.probes = None;
        let reference = renderer
            .capture(&view, &probes_view(), WIDTH, HEIGHT)
            .expect("capture");
        let grid = sky_only_grid(baked_environment);
        view.probes = Some(renderer.add_probe_grid("test/sky", &grid).expect("grid"));
        let baked = renderer
            .capture(&view, &probes_view(), WIDTH, HEIGHT)
            .expect("capture");
        for point in points {
            let expected = linear_at(&reference, &view, point);
            let found = linear_at(&baked, &view, point);
            assert!(
                found.abs_diff_eq(expected, 0.01 + 0.03 * expected.max_element()),
                "{renderer_environment:?} at {point}: probes {found}, environment {expected}"
            );
        }
    }
}
