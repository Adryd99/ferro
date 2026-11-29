//! Scenes with known answers for the light probe bake (ADR-0190): white furnaces, a sun disc in
//! HDR maps of several sizes, a floor under a uniform sky, under the sun and under a point light
//! and a spot (against a quadrature), a red wall's color bleeding, a closed box that must stay
//! black, a glowing box that counts the bounces, probes inside walls, and the determinism of
//! the result across thread counts and platforms. CPU only.

use std::sync::atomic::{AtomicUsize, Ordering};

use ferro_assets::MeshData;
use ferro_core::Hash64;
use ferro_core::math::{Mat4, Quat, Vec3};
use ferro_render::bake::{
    self, BakeEnvironment, BakeError, BakeMaterial, BakeScene, BakeSettings, EquirectImage,
};
use ferro_render::sh::{self, ShCoefficients};
use ferro_render::{Light, PointLight, ProbeGrid, Sky, SpotLight, Sun, procedural};

/// The diffuse light (irradiance / π) a probe gives a surface facing `normal`, as the renderer
/// computes it after `add_probe_grid` convolves the coefficients.
fn diffuse(probe: &ShCoefficients, normal: Vec3) -> Vec3 {
    Vec3::from(sh::evaluate(&sh::convolve(probe), normal))
}

fn no_sun() -> Sun {
    Sun {
        intensity: 0.0,
        ..Sun::default()
    }
}

/// One probe at `position`.
fn single_probe(position: Vec3, samples: u32, bounces: u32) -> BakeSettings {
    BakeSettings {
        samples_per_probe: samples,
        bounces,
        threads: 2,
        ..BakeSettings::new(position.to_array(), position.to_array(), [1, 1, 1])
    }
}

#[track_caller]
fn assert_near(found: Vec3, expected: Vec3, tolerance: f32) {
    assert!(
        found.abs_diff_eq(expected, tolerance),
        "{found} expected {expected} ± {tolerance}"
    );
}

/// Asserts that `probe` is the projection of a uniform radiance `radiance`: Y00 within 1e-5
/// (relative), the higher bands within 2% of Y00.
#[track_caller]
fn assert_uniform(probe: &ShCoefficients, radiance: [f32; 3]) {
    let exact = sh::uniform(radiance);
    for channel in 0..3 {
        let y00 = exact[0][channel];
        assert!(
            (probe[0][channel] - y00).abs() <= 1e-5 * y00.max(1e-3),
            "Y00[{channel}] = {} expected {y00}",
            probe[0][channel]
        );
        for (band, rgb) in probe.iter().enumerate().skip(1) {
            assert!(
                rgb[channel].abs() <= 0.02 * y00,
                "coefficient {band}[{channel}] = {} for Y00 {y00}",
                rgb[channel]
            );
        }
    }
}

#[test]
fn a_white_furnace_without_geometry_gives_the_sky_back() {
    let radiance = [0.5, 1.0, 2.0];
    let map = EquirectImage::from_texture(&procedural::equirect(64, |_| radiance)).expect("map");
    let environments = [
        BakeEnvironment::Sky(Sky::uniform(radiance)),
        BakeEnvironment::Map {
            image: map,
            intensity: 0.5,
            rotation_degrees: 30.0,
        },
    ];
    for (environment, scale) in environments.into_iter().zip([1.0, 0.5]) {
        let scene = BakeScene {
            environment,
            ..BakeScene::default()
        };
        let settings = BakeSettings {
            samples_per_probe: 1024,
            threads: 2,
            ..BakeSettings::new([0.0; 3], [1.0, 0.0, 0.0], [2, 1, 1])
        };
        let grid = bake::bake(&scene, &settings).expect("bake");
        let expected = radiance.map(|c| c * scale);
        for probe in &grid.coefficients {
            assert_uniform(probe, expected);
            // The renderer's white furnace: a white surface shows the sky's radiance.
            for normal in [Vec3::Y, Vec3::NEG_X, Vec3::new(0.6, 0.0, -0.8)] {
                assert_near(
                    diffuse(probe, normal),
                    Vec3::from(expected),
                    0.02 * 2.0 * scale,
                );
            }
        }
    }
}

#[test]
fn a_sun_disc_in_the_map_lights_neighbouring_probes_alike() {
    // A uniform sky with a small bright disc like the reference sky's sun (ADR-0106). The bake
    // reads the map through its 64 x 32 copy (ADR-0190), where the disc is spread over a few
    // strata of every probe instead of being a rare and very bright sample: read at full
    // resolution, one of the 1024 rays of a probe hitting the disc makes it 6.5% brighter than a
    // probe whose rays all miss it (the probes then differ by 6.5%), and the floor shows the
    // probes as blotches. The copy is 64 x 32 for any map size: power-of-two widths and others
    // (2000 and 3000 wide maps used to halve only down to odd heights, 1536 to 48 x 24).
    let to_sun = Vec3::new(-0.45, 0.75, 0.5).normalize();
    // Radiance of the sky and of the disc, cosine of the disc's angular radius (1.2 degrees).
    let (sky, disc, cos_radius) = (0.6f32, 40.0f32, 0.999_78f32);
    let disc_light = disc * std::f32::consts::TAU * (1.0 - cos_radius);
    let exact = 0.282_095 * (sky * 4.0 * std::f32::consts::PI + disc_light);
    let settings = BakeSettings {
        threads: 3,
        ..BakeSettings::new([-3.0, 1.0, -3.0], [3.0, 1.0, 3.0], [6, 1, 6])
    };
    for width in [1024, 1536, 2000, 3000] {
        let image = procedural::equirect(width, |d| {
            let value = if d.dot(to_sun) > cos_radius {
                sky + disc
            } else {
                sky
            };
            [value; 3]
        });
        let scene = BakeScene {
            environment: BakeEnvironment::Map {
                image: EquirectImage::from_texture(&image).expect("map"),
                intensity: 1.0,
                rotation_degrees: 0.0,
            },
            ..BakeScene::default()
        };
        let grid = bake::bake(&scene, &settings).expect("bake");
        let y00: Vec<f32> = grid.coefficients.iter().map(|probe| probe[0][0]).collect();
        let low = y00.iter().copied().fold(f32::INFINITY, f32::min);
        let high = y00.iter().copied().fold(0.0, f32::max);
        let mean = y00.iter().sum::<f32>() / y00.len() as f32;
        // The probes differ by less than 2.5% of the exact light (1.9% for each of these sizes;
        // the disc alone is 0.73% of it) and their mean is within 0.5% of it.
        assert!(
            (high - low) / exact < 0.025 && (mean / exact - 1.0).abs() < 0.005,
            "{width}: Y00 from {low} to {high}, mean {mean} (exact {exact})"
        );
    }
}

#[test]
fn a_white_convex_solid_in_the_furnace_disappears() {
    // A convex body of albedo 1 under a uniform sky sees only the sky: every point of it sends
    // the sky's radiance back, so the probes around it see that radiance everywhere. Any
    // self-intersection of the bounce rays would show as a darker probe.
    let mut scene = BakeScene {
        materials: vec![BakeMaterial::diffuse([1.0; 3])],
        sun: no_sun(),
        environment: BakeEnvironment::Sky(Sky::uniform([0.8; 3])),
        ..BakeScene::default()
    };
    let transform = Mat4::from_rotation_translation(
        Quat::from_euler(ferro_core::math::EulerRot::YXZ, 0.4, 0.3, 0.2),
        Vec3::new(0.1, 0.0, -0.2),
    );
    scene
        .add_mesh(&procedural::cube(1.0), transform, 0)
        .expect("cube");
    for bounces in [1, 3] {
        let settings = BakeSettings {
            samples_per_probe: 1024,
            bounces,
            threads: 2,
            ..BakeSettings::new([-1.5; 3], [1.5; 3], [2, 2, 2])
        };
        let output = bake::bake_with_progress(&scene, &settings, &|_| {}).expect("bake");
        assert!(output.report.invalid_probes.is_empty());
        for probe in &output.grid.coefficients {
            assert_uniform(probe, [0.8; 3]);
        }
    }
}

/// A floor `size` meters wide facing up at y = 0 with material 0.
fn floor(scene: &mut BakeScene, size: f32) {
    scene
        .add_mesh(&procedural::plane(size, size), Mat4::IDENTITY, 0)
        .expect("floor");
}

#[test]
fn a_floor_under_a_uniform_sky_reflects_its_albedo_below() {
    // The probe sees the sky L above and the floor below; the floor sees only the sky, so it
    // sends back ρL whatever the bounces. E(n)/π = L(1 + cos θ)/2 + ρL(1 - cos θ)/2.
    let sky = 1.2;
    let albedo = Vec3::new(0.5, 0.25, 0.75);
    let mut scene = BakeScene {
        materials: vec![BakeMaterial::diffuse(albedo.to_array())],
        sun: no_sun(),
        environment: BakeEnvironment::Sky(Sky::uniform([sky; 3])),
        ..BakeScene::default()
    };
    floor(&mut scene, 2000.0);
    for bounces in [1, 4] {
        let grid = bake::bake(
            &scene,
            &single_probe(Vec3::new(0.0, 1.0, 0.0), 1024, bounces),
        )
        .expect("bake");
        let probe = &grid.coefficients[0];
        let up = Vec3::splat(sky);
        let down = albedo * sky;
        assert_near(diffuse(probe, Vec3::Y), up, 0.015 * sky);
        assert_near(diffuse(probe, Vec3::NEG_Y), down, 0.015 * sky);
        for side in [Vec3::X, Vec3::NEG_Z] {
            assert_near(diffuse(probe, side), (up + down) * 0.5, 0.015 * sky);
        }
    }
    // Without bounces the floor is black: it only hides the sky.
    let grid = bake::bake(&scene, &single_probe(Vec3::new(0.0, 1.0, 0.0), 1024, 0)).expect("bake");
    assert_near(
        diffuse(&grid.coefficients[0], Vec3::NEG_Y),
        Vec3::ZERO,
        0.015 * sky,
    );
    assert_near(
        diffuse(&grid.coefficients[0], Vec3::Y),
        Vec3::splat(sky),
        0.015 * sky,
    );
}

#[test]
fn sunlight_bounces_off_a_white_floor() {
    // Under a black sky the floor's radiance is ρ/π · E_sun · cos θ_sun, seen from below only.
    let albedo = 0.6;
    let sun = Sun {
        direction: Vec3::new(0.6, -0.8, 0.0),
        color: [1.0, 0.9, 0.8],
        intensity: 5.0,
    };
    let mut scene = BakeScene {
        materials: vec![BakeMaterial::diffuse([albedo; 3])],
        sun,
        environment: BakeEnvironment::Sky(Sky::uniform([0.0; 3])),
        ..BakeScene::default()
    };
    floor(&mut scene, 2000.0);
    let floor_radiance =
        Vec3::from(sun.color) * (albedo * sun.intensity * 0.8 * std::f32::consts::FRAC_1_PI);
    for bounces in [1, 3] {
        let grid = bake::bake(
            &scene,
            &single_probe(Vec3::new(2.0, 1.5, -1.0), 1024, bounces),
        )
        .expect("bake");
        let probe = &grid.coefficients[0];
        assert_near(diffuse(probe, Vec3::NEG_Y), floor_radiance, 0.015);
        assert_near(diffuse(probe, Vec3::Y), Vec3::ZERO, 0.015);
        assert_near(diffuse(probe, Vec3::Z), floor_radiance * 0.5, 0.015);
    }
    // A roof over the probe puts the floor below it in the shade: much less light.
    let mut shaded = scene.clone();
    shaded.materials.push(BakeMaterial::diffuse([0.0; 3]));
    shaded
        .add_mesh(
            &procedural::block(Vec3::new(6.0, 0.1, 6.0)),
            Mat4::from_translation(Vec3::new(2.0, 3.0, -1.0)),
            1,
        )
        .expect("roof");
    let grid =
        bake::bake(&shaded, &single_probe(Vec3::new(2.0, 1.5, -1.0), 1024, 1)).expect("bake");
    let below = diffuse(&grid.coefficients[0], Vec3::NEG_Y);
    assert!(
        below.x < 0.6 * floor_radiance.x,
        "{below} vs {floor_radiance}"
    );
}

/// Y00 of the light that a floor of `albedo` at y = 0 sends to a probe at `probe` when `light`
/// alone lights it: `0.282095 ∫ (ρ/π) E(p) h / r³ dA`, with `E(p)` the light's irradiance
/// times the cosine at the floor point `p`, `r` the distance from `p` to the probe and `h` the
/// probe's height (`h / r³ dA` is the solid angle of `dA` seen from the probe). Midpoint
/// quadrature on a 1 cm grid over the square that holds the light's range.
fn floor_quadrature(light: &Light, albedo: f32, probe: Vec3) -> Vec3 {
    let (center, range) = match light {
        Light::Point(point) => (point.position, point.range),
        Light::Spot(spot) => (spot.position, spot.range),
    };
    let cell = 0.01f32;
    let cells = (2.0 * range / cell).ceil() as usize;
    let mut sum = [0.0f64; 3];
    for i in 0..cells {
        for k in 0..cells {
            let p = Vec3::new(
                center.x - range + (i as f32 + 0.5) * cell,
                0.0,
                center.z - range + (k as f32 + 0.5) * cell,
            );
            let to_light = center - p;
            let cos_light = to_light.y / to_light.length();
            let to_probe = probe - p;
            let r = to_probe.length();
            let solid_angle = f64::from(probe.y / (r * r * r)) * f64::from(cell * cell);
            let irradiance = light.irradiance_at(p);
            for (total, channel) in sum.iter_mut().zip(irradiance) {
                *total += f64::from(channel * cos_light.max(0.0)) * solid_angle;
            }
        }
    }
    let radiance_scale = f64::from(sh::basis(Vec3::Y)[0] * albedo) / std::f64::consts::PI;
    Vec3::from(sum.map(|total| (total * radiance_scale) as f32))
}

#[test]
fn point_and_spot_lights_bounce_off_the_floor_as_a_quadrature_says() {
    // A floor of albedo 0.8 under a black sky, lit by one local light, and a black roof facing
    // down above the light: it hides the sky only, so a shadow ray must stop at the light.
    let albedo = 0.8;
    let probe = Vec3::new(0.2, 1.0, -0.3);
    let lights = [
        Light::Point(PointLight {
            position: Vec3::new(-1.0, 2.0, 0.5),
            color: [1.0, 0.8, 0.6],
            intensity: 10.0,
            range: 6.0,
        }),
        Light::Spot(SpotLight {
            position: Vec3::new(1.0, 2.5, -0.5),
            direction: Vec3::new(0.3, -1.0, 0.2),
            color: [0.7, 0.9, 1.0],
            intensity: 30.0,
            range: 7.0,
            inner_angle_degrees: 20.0,
            outer_angle_degrees: 35.0,
        }),
    ];
    for light in lights {
        let mut scene = BakeScene {
            materials: vec![
                BakeMaterial::diffuse([albedo; 3]),
                BakeMaterial::diffuse([0.0; 3]),
            ],
            sun: no_sun(),
            lights: vec![light],
            environment: BakeEnvironment::Sky(Sky::uniform([0.0; 3])),
            ..BakeScene::default()
        };
        floor(&mut scene, 40.0);
        scene
            .add_mesh(
                &procedural::plane(40.0, 40.0),
                Mat4::from_rotation_translation(
                    Quat::from_rotation_x(std::f32::consts::PI),
                    Vec3::new(0.0, 3.5, 0.0),
                ),
                1,
            )
            .expect("roof");
        // 16 384 directions: the edge of the spot's cone leaves 1.8% of noise with 1024.
        let grid = bake::bake(&scene, &single_probe(probe, 16_384, 2)).expect("bake");
        let found = Vec3::from(grid.coefficients[0][0]);
        let expected = floor_quadrature(&light, albedo, probe);
        assert!(expected.min_element() > 0.05, "a lit floor: {expected}");
        assert_near(found, expected, 0.01 * expected.max_element());
    }
}

/// The red/green ratio of a color.
fn redness(color: Vec3) -> f32 {
    color.x / color.y.max(1e-6)
}

#[test]
fn a_sunlit_red_wall_bleeds_onto_the_probes_beside_it() {
    let mut scene = BakeScene {
        materials: vec![
            BakeMaterial::diffuse([0.7; 3]),
            BakeMaterial::diffuse([0.8, 0.1, 0.1]),
        ],
        sun: Sun {
            direction: Vec3::new(0.7, -0.7, 0.1),
            ..Sun::default()
        },
        environment: BakeEnvironment::Sky(Sky::uniform([0.3; 3])),
        ..BakeScene::default()
    };
    floor(&mut scene, 40.0);
    scene
        .add_mesh(
            &procedural::block(Vec3::new(0.2, 3.0, 6.0)),
            Mat4::from_translation(Vec3::new(2.1, 1.5, 0.0)),
            1,
        )
        .expect("wall");
    let settings = BakeSettings {
        samples_per_probe: 512,
        threads: 3,
        ..BakeSettings::new([-2.0, 1.0, 0.0], [1.5, 1.0, 0.0], [8, 1, 1])
    };
    let grid = bake::bake(&scene, &settings).expect("bake");
    let near = &grid.coefficients[7];
    let far = &grid.coefficients[0];
    let near_wall = diffuse(near, Vec3::X);
    let near_away = diffuse(near, Vec3::NEG_X);
    let far_wall = diffuse(far, Vec3::X);
    assert!(
        redness(near_wall) > 2.0 * redness(near_away),
        "the side facing the wall is redder: {near_wall} vs {near_away}"
    );
    assert!(
        redness(near_wall) > 1.5 * redness(far_wall),
        "closer to the wall is redder: {near_wall} vs {far_wall}"
    );
    assert!(near_wall.x > far_wall.x, "{near_wall} vs {far_wall}");
    // Along the row the red grows towards the wall.
    let reds: Vec<f32> = grid
        .coefficients
        .iter()
        .map(|probe| redness(diffuse(probe, Vec3::X)))
        .collect();
    assert!(
        reds.windows(2).all(|pair| pair[1] > pair[0] * 0.98),
        "{reds:?}"
    );
}

/// `mesh` turned inside out: the faces of a room seen from inside.
fn inward(mut mesh: MeshData) -> MeshData {
    for triangle in mesh.indices.as_chunks_mut::<3>().0 {
        triangle.swap(1, 2);
    }
    for normal in &mut mesh.normals {
        *normal = normal.map(|c| -c);
    }
    mesh
}

/// A closed 4 m room turned and moved off the axes, with material 0 on every wall.
fn room(scene: &mut BakeScene) -> Mat4 {
    let transform = Mat4::from_rotation_translation(
        Quat::from_euler(ferro_core::math::EulerRot::YXZ, 0.7, -0.35, 0.25),
        Vec3::new(1.3, 2.1, -0.7),
    );
    scene
        .add_mesh(&inward(procedural::cube(4.0)), transform, 0)
        .expect("room");
    transform
}

/// Probes well inside the room of [`room`].
fn inside_the_room(samples: u32, bounces: u32) -> BakeSettings {
    let center = Vec3::new(1.3, 2.1, -0.7);
    BakeSettings {
        samples_per_probe: samples,
        bounces,
        threads: 3,
        ..BakeSettings::new(
            (center - 0.8).to_array(),
            (center + 0.8).to_array(),
            [3, 3, 3],
        )
    }
}

#[test]
fn a_closed_box_is_black_inside() {
    // Sun, sky and a lamp outside a closed room: not a single ray may leak in through the
    // edges and corners of its triangles (watertight intersection, robust ray origins).
    let mut scene = BakeScene {
        materials: vec![BakeMaterial::diffuse([0.9; 3])],
        environment: BakeEnvironment::Sky(Sky::uniform([2.0; 3])),
        lights: vec![Light::Point(PointLight {
            position: Vec3::new(1.3, 5.5, -0.7),
            intensity: 50.0,
            range: 20.0,
            ..PointLight::default()
        })],
        ..BakeScene::default()
    };
    room(&mut scene);
    let output =
        bake::bake_with_progress(&scene, &inside_the_room(1024, 4), &|_| {}).expect("bake");
    assert!(
        output.report.invalid_probes.is_empty(),
        "the walls face inwards"
    );
    for (index, probe) in output.grid.coefficients.iter().enumerate() {
        assert!(
            probe.iter().flatten().all(|&c| c == 0.0),
            "probe {index} is not black: {probe:?}"
        );
    }
    assert!(
        output.report.rays > 27 * 1024 * 4,
        "every path bounced: {}",
        output.report.rays
    );
}

#[test]
fn bounces_count_the_reflections_inside_a_glowing_box() {
    // Every wall emits E and reflects ρ: a path that reflects k times collects E · Σ ρ^i for
    // i ≤ k, exactly, whatever its directions (no randomness without Russian roulette).
    let (emitted, albedo) = (1.0f32, 0.5f32);
    let mut scene = BakeScene {
        materials: vec![BakeMaterial {
            albedo: [albedo; 3],
            emissive: [emitted; 3],
            double_sided: false,
        }],
        sun: no_sun(),
        ..BakeScene::default()
    };
    room(&mut scene);
    for bounces in 0..=2 {
        let expected: f32 = (0..=bounces).map(|k| albedo.powi(k as i32)).sum::<f32>() * emitted;
        let grid = bake::bake(&scene, &inside_the_room(1024, bounces)).expect("bake");
        for probe in &grid.coefficients {
            assert_uniform(probe, [expected; 3]);
        }
    }
    // With many bounces Russian roulette ends paths early, unbiased: E (1 - ρ^9) / (1 - ρ).
    let grid = bake::bake(&scene, &inside_the_room(1024, 8)).expect("bake");
    let expected = emitted * (1.0 - albedo.powi(9)) / (1.0 - albedo);
    let mean =
        grid.coefficients.iter().map(|p| p[0][1]).sum::<f32>() / grid.coefficients.len() as f32;
    let exact = sh::uniform([expected; 3])[0][1];
    assert!((mean / exact - 1.0).abs() < 0.01, "{mean} vs {exact}");
}

#[test]
fn probes_inside_walls_take_their_neighbours_light() {
    let mut scene = BakeScene {
        materials: vec![BakeMaterial::diffuse([0.6; 3])],
        environment: BakeEnvironment::Sky(Sky::default()),
        ..BakeScene::default()
    };
    floor(&mut scene, 40.0);
    // A wall 1 m thick across the row: the probe at x = 0 is inside it.
    scene
        .add_mesh(
            &procedural::block(Vec3::new(1.0, 4.0, 6.0)),
            Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0)),
            0,
        )
        .expect("wall");
    let settings = BakeSettings {
        samples_per_probe: 256,
        threads: 2,
        ..BakeSettings::new([-2.0, 1.5, 0.0], [2.0, 1.5, 0.0], [5, 1, 1])
    };
    let output = bake::bake_with_progress(&scene, &settings, &|_| {}).expect("bake");
    assert_eq!(output.report.invalid_probes, [2]);
    let grid = &output.grid;
    let mean: ShCoefficients = std::array::from_fn(|k| {
        std::array::from_fn(|c| (grid.coefficients[1][k][c] + grid.coefficients[3][k][c]) * 0.5)
    });
    assert_eq!(grid.coefficients[2], mean, "the mean of its two neighbours");
    assert!(
        diffuse(&grid.coefficients[2], Vec3::Y).y > 0.05,
        "not black"
    );

    // A wall 2.4 m thick holds three probes: the middle one is filled in a second pass.
    let mut thick = scene.clone();
    thick.triangles.truncate(2);
    thick
        .add_mesh(
            &procedural::block(Vec3::new(2.4, 4.0, 6.0)),
            Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0)),
            0,
        )
        .expect("wall");
    let output = bake::bake_with_progress(&thick, &settings, &|_| {}).expect("bake");
    assert_eq!(output.report.invalid_probes, [1, 2, 3]);
    let c = &output.grid.coefficients;
    assert_eq!(c[1], c[0]);
    assert_eq!(c[3], c[4]);
    let middle: ShCoefficients =
        std::array::from_fn(|k| std::array::from_fn(|i| (c[1][k][i] + c[3][k][i]) * 0.5));
    assert_eq!(c[2], middle);

    // A probe under a single-sided floor sees its back for half of its rays.
    let under = BakeSettings {
        samples_per_probe: 256,
        threads: 1,
        ..BakeSettings::new([5.0, -0.5, 5.0], [5.0, 1.0, 5.0], [1, 2, 1])
    };
    let output = bake::bake_with_progress(&scene, &under, &|_| {}).expect("bake");
    assert_eq!(output.report.invalid_probes, [0]);
    assert_eq!(output.grid.coefficients[0], output.grid.coefficients[1]);

    // A grid entirely inside the wall cannot be filled.
    let buried = BakeSettings {
        samples_per_probe: 64,
        ..BakeSettings::new([-0.2, 1.0, -0.5], [0.2, 2.0, 0.5], [2, 2, 2])
    };
    assert_eq!(
        bake::bake(&scene, &buried),
        Err(BakeError::AllProbesInside { probes: 8 })
    );
}

/// A small scene with every kind of input but an HDR map, built without any trigonometry so
/// that it has the same bits on every platform: floor, a red wall, a white box, a glowing
/// panel, the default sky and sun, a point light and a spot.
fn pinned_scene() -> BakeScene {
    let mut scene = BakeScene {
        materials: vec![
            BakeMaterial::diffuse([0.6, 0.6, 0.55]),
            BakeMaterial::diffuse([0.75, 0.12, 0.1]),
            BakeMaterial::diffuse([0.9; 3]),
            BakeMaterial::emitter([3.0, 2.5, 1.0]),
        ],
        lights: vec![
            Light::Point(PointLight {
                position: Vec3::new(-1.5, 2.0, 1.0),
                color: [1.0, 0.8, 0.6],
                intensity: 8.0,
                range: 6.0,
            }),
            Light::Spot(SpotLight {
                position: Vec3::new(1.0, 2.8, -1.0),
                direction: Vec3::new(0.2, -1.0, 0.1),
                intensity: 20.0,
                range: 5.0,
                ..SpotLight::default()
            }),
        ],
        ..BakeScene::default()
    };
    let mut add = |mesh: MeshData, at: Vec3, material: u32| {
        scene
            .add_mesh(&mesh, Mat4::from_translation(at), material)
            .expect("mesh");
    };
    add(procedural::plane(12.0, 12.0), Vec3::ZERO, 0);
    add(
        procedural::block(Vec3::new(0.3, 3.0, 5.0)),
        Vec3::new(2.5, 1.5, 0.0),
        1,
    );
    add(procedural::cube(1.0), Vec3::new(-0.5, 0.5, -0.8), 2);
    add(
        procedural::block(Vec3::new(1.0, 0.6, 0.05)),
        Vec3::new(0.0, 1.5, -2.5),
        3,
    );
    scene
}

fn pinned_settings(threads: u32) -> BakeSettings {
    BakeSettings {
        samples_per_probe: 64,
        bounces: 3,
        seed: 7,
        threads,
        ..BakeSettings::new([-1.5, 0.5, -1.5], [1.5, 2.0, 1.5], [3, 2, 3])
    }
}

/// An HDR map 200 x 100 texels (not a power of two, so the bake reduces it with fractional
/// weights) built from texel indices alone, without trigonometry: a sky brighter towards the
/// top, a warm ground and a small bright spot, rotated by 37.5 degrees.
fn pinned_map() -> BakeEnvironment {
    let (width, height) = (200u32, 100u32);
    let texels = (0..height)
        .flat_map(|y| {
            (0..width).map(move |x| {
                let up = 1.0 - y as f32 / height as f32;
                if (60..63).contains(&x) && (20..23).contains(&y) {
                    [400.0, 380.0, 350.0]
                } else if up > 0.5 {
                    [0.3 + 0.4 * up, 0.4 + 0.5 * up, 0.6 + 0.8 * up]
                } else {
                    [0.35, 0.3, 0.2]
                }
            })
        })
        .collect();
    BakeEnvironment::Map {
        image: EquirectImage {
            width,
            height,
            texels,
        },
        intensity: 0.8,
        rotation_degrees: 37.5,
    }
}

/// The probe file of `scene` baked with [`pinned_settings`] on 1, 2 and 3 threads: the same
/// bytes every time, and with `expected` as hash on every platform.
#[track_caller]
fn assert_pinned(scene: &BakeScene, expected: Hash64) {
    let files: Vec<Vec<u8>> = [1, 2, 3]
        .into_iter()
        .map(|threads| {
            let settings = pinned_settings(threads);
            let output = bake::bake_with_progress(scene, &settings, &|_| {}).expect("bake");
            assert_eq!(output.report.threads, threads as usize);
            output
                .probe_file(scene, &settings)
                .to_bytes()
                .expect("probe file")
        })
        .collect();
    assert_eq!(files[0], files[1], "1 and 2 threads");
    assert_eq!(files[0], files[2], "1 and 3 threads");
    assert_eq!(Hash64::of(&files[0]), expected);
}

#[test]
fn bakes_are_identical_with_any_thread_count_and_on_every_platform() {
    // The same bits on Windows and Linux (checked on both): any change to the bake's math,
    // sampling or file format changes these hashes. The second scene reads an HDR map.
    let scene = pinned_scene();
    assert_pinned(&scene, Hash64(0x3e40_c2e1_5bdd_7df4));
    let mapped = BakeScene {
        environment: pinned_map(),
        ..scene
    };
    assert_pinned(&mapped, Hash64(0xe6d7_9f4f_f131_0b1c));
}

#[test]
fn progress_reaches_every_probe_once() {
    let scene = pinned_scene();
    let settings = pinned_settings(3);
    let calls = AtomicUsize::new(0);
    let highest = AtomicUsize::new(0);
    let output = bake::bake_with_progress(&scene, &settings, &|progress| {
        calls.fetch_add(1, Ordering::Relaxed);
        highest.fetch_max(progress.done, Ordering::Relaxed);
        assert_eq!(progress.total, 18);
    })
    .expect("bake");
    assert_eq!(calls.load(Ordering::Relaxed), 18);
    assert_eq!(highest.load(Ordering::Relaxed), 18);
    let report = &output.report;
    assert_eq!((report.probes, report.triangles), (18, 2 + 12 + 12 + 12));
    assert!(report.bvh_nodes >= 1 && report.rays > 18 * 64);
    assert!(report.rays_per_second() >= 0.0);
    let grid: ProbeGrid = output.grid;
    assert_eq!(grid.validate(), Ok(()));
}

#[test]
fn invalid_input_is_an_error_with_the_field() {
    let mut scene = pinned_scene();
    scene.triangles[3].material = 9;
    let err = bake::bake(&scene, &pinned_settings(1)).expect_err("unknown material");
    assert_eq!(err.field(), Some("triangles[3].material"));
    let settings = BakeSettings {
        samples_per_probe: 0,
        ..pinned_settings(1)
    };
    let err = bake::bake(&pinned_scene(), &settings).expect_err("no samples");
    assert_eq!(err.field(), Some("samples_per_probe"));
}
