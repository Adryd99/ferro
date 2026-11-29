//! GPU tests of the decals (ADR-0153): pixel probes of decals on planes (albedo, roughness and
//! normal views, fades, order, the material flag), the cluster records read back and compared
//! with the CPU reference of the culling, and the determinism of the images. Without a usable
//! adapter every test reports `skipped` and passes, unless `FERRO_GPU_REQUIRE=1` (ADR-0023).

use ferro_assets::TextureFormat;
use ferro_core::math::{Mat4, Quat, Vec3};

use super::reference::{Expected, cluster_box, cluster_record};
use super::{AtlasDecal, DecalAtlas, DecalDesc, DecalFade, DecalRing, engine_atlas};
use crate::capture::Capture;
use crate::error::RenderError;
use crate::handle::MaterialHandle;
use crate::material::{MaterialDesc, MaterialModel};
use crate::passes::light_culling::{CLUSTER_X, CLUSTER_Y, CLUSTER_Z};
use crate::renderer::Renderer;
use crate::scene::{Camera, RenderInstance, RenderScene};
use crate::settings::{DebugView, RenderSettings};
use crate::texture;
use crate::{procedural, test_support};

use super::gpu::{DECAL_CLUSTER_STRIDE, MAX_DECALS_PER_CLUSTER};

/// Size of the test frames.
const WIDTH: u32 = 160;
const HEIGHT: u32 = 90;
/// sRGB byte of the floor's linear albedo 0.5.
const GRAY: u8 = 188;

fn renderer() -> Option<Renderer> {
    test_support::gpu().map(|gpu| Renderer::new(gpu).expect("renderer on a working adapter"))
}

fn gray(renderer: &mut Renderer, receive_decals: bool) -> MaterialHandle {
    let desc = MaterialDesc {
        receive_decals,
        ..MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3])
    };
    renderer.add_material("test/gray", &desc).expect("material")
}

/// An 8 x 8 m floor of linear gray 0.5 seen from 3 m straight above (screen right is +X, screen
/// up is -Z).
fn floor_scene(renderer: &mut Renderer) -> RenderScene {
    let plane = renderer
        .add_mesh("test/floor", &procedural::plane(8.0, 8.0))
        .expect("mesh");
    let material = gray(renderer, true);
    RenderScene {
        camera: Camera {
            fov_y_degrees: 50.0,
            ..Camera::look_at(Vec3::new(0.0, 3.0, 0.0), Vec3::ZERO)
        },
        instances: vec![RenderInstance::new(plane, material, Mat4::IDENTITY)],
        ..RenderScene::default()
    }
}

/// A flat decal of linear `color` lying on the floor around `center`, `size` meters wide (X)
/// and high (Z), 40 cm deep.
fn floor_decal(center: Vec3, size: [f32; 2], color: [f32; 3]) -> DecalDesc {
    DecalDesc {
        color,
        ..DecalDesc::on_surface(center, Vec3::Y, Vec3::new(size[0], 0.4, size[1]), 0.0)
    }
}

fn capture(renderer: &mut Renderer, scene: &RenderScene, settings: &RenderSettings) -> Capture {
    renderer
        .capture(scene, settings, WIDTH, HEIGHT)
        .expect("capture")
}

/// Pixel (column, row) where `point` appears in a frame of `scene`.
fn pixel_of(scene: &RenderScene, point: Vec3) -> (u32, u32) {
    let clip = scene.camera.view_projection(WIDTH as f32 / HEIGHT as f32) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = (ndc.x * 0.5 + 0.5) * WIDTH as f32;
    let y = (0.5 - ndc.y * 0.5) * HEIGHT as f32;
    (x as u32, y as u32)
}

/// The RGB bytes where `point` appears.
fn rgb_at(capture: &Capture, scene: &RenderScene, point: Vec3) -> [u8; 3] {
    let (x, y) = pixel_of(scene, point);
    let [r, g, b, _] = capture.image.pixel(x, y);
    [r, g, b]
}

#[track_caller]
fn assert_rgb(found: [u8; 3], expected: [u8; 3], tolerance: u8, what: &str) {
    let close = found
        .iter()
        .zip(expected)
        .all(|(f, e)| f.abs_diff(e) <= tolerance);
    assert!(
        close,
        "{what}: {found:?}, expected {expected:?} ± {tolerance}"
    );
}

/// sRGB byte of a linear value.
fn srgb(linear: f32) -> u8 {
    let v = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

fn albedo_view() -> RenderSettings {
    RenderSettings::with_view(DebugView::Albedo)
}

#[test]
fn a_decal_colors_the_floor_inside_its_box_and_spares_other_materials() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let plane = renderer
        .add_mesh("test/half", &procedural::plane(4.0, 8.0))
        .expect("mesh");
    let receives = gray(&mut renderer, true);
    let character = gray(&mut renderer, false);
    let mut scene = floor_scene(&mut renderer);
    // Left half receives decals, right half (a character's material) does not.
    scene.instances = vec![
        RenderInstance::new(
            plane,
            receives,
            Mat4::from_translation(Vec3::new(-2.0, 0.0, 0.0)),
        ),
        RenderInstance::new(
            plane,
            character,
            Mat4::from_translation(Vec3::new(2.0, 0.0, 0.0)),
        ),
    ];
    scene.decals = vec![floor_decal(Vec3::ZERO, [2.0, 0.8], [1.0, 0.0, 0.0])];
    let shot = capture(&mut renderer, &scene, &albedo_view());
    let at = |x: f32, z: f32| rgb_at(&shot, &scene, Vec3::new(x, 0.0, z));
    assert_rgb(at(-0.5, 0.0), [255, 0, 0], 1, "inside the box");
    assert_rgb(at(-0.9, 0.3), [255, 0, 0], 1, "near its corner");
    assert_rgb(at(-0.5, 0.55), [GRAY; 3], 1, "beyond its far side");
    assert_rgb(at(-1.2, 0.0), [GRAY; 3], 1, "beyond its left side");
    assert_rgb(at(0.5, 0.0), [GRAY; 3], 1, "a material without decals");
    assert_eq!(shot.info.metrics.visible_decals, 1);
    // The final image shows it too: red where the box is.
    let lit = capture(&mut renderer, &scene, &RenderSettings::default());
    let [r, g, b] = rgb_at(&lit, &scene, Vec3::new(-0.5, 0.0, 0.0));
    assert!(
        r > g.saturating_add(60) && r > b.saturating_add(60),
        "{:?}",
        [r, g, b]
    );
}

#[test]
fn decals_fade_with_age_and_with_the_angle_of_the_surface() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = floor_scene(&mut renderer);
    scene.decals = vec![DecalDesc {
        fade: DecalFade::lasting(2.0, 1.0),
        ..floor_decal(Vec3::ZERO, [1.0, 1.0], [1.0, 0.0, 0.0])
    }];
    let center = Vec3::ZERO;
    let at_time = |renderer: &mut Renderer, scene: &mut RenderScene, time: f64| {
        scene.time = time;
        let shot = capture(renderer, scene, &albedo_view());
        (
            rgb_at(&shot, scene, center),
            shot.info.metrics.visible_decals,
        )
    };
    let (full, shown) = at_time(&mut renderer, &mut scene, 0.5);
    assert_rgb(full, [255, 0, 0], 1, "young");
    assert_eq!(shown, 1);
    // Half way through the fade-out: half the red over the gray.
    let (half, _) = at_time(&mut renderer, &mut scene, 1.5);
    assert_rgb(half, [srgb(0.75), srgb(0.25), srgb(0.25)], 2, "fading");
    for time in [-0.5, 2.0, 3.0] {
        let (gone, shown) = at_time(&mut renderer, &mut scene, time);
        assert_rgb(gone, [GRAY; 3], 1, &format!("at {time} s"));
        assert_eq!(shown, 0, "not sent to the GPU at {time} s");
    }

    // A plane tilted by `degrees` from the floor, seen along its normal, under a decal that
    // projects straight down: full to 60°, gone from 80° (the default fade).
    let plane = renderer
        .add_mesh("test/tilted", &procedural::plane(3.0, 3.0))
        .expect("mesh");
    let material = gray(&mut renderer, true);
    let tilted = |degrees: f32| {
        let rotation = Quat::from_rotation_x(degrees.to_radians());
        let normal = rotation * Vec3::Y;
        RenderScene {
            camera: Camera {
                fov_y_degrees: 30.0,
                ..Camera::look_at(normal * 3.0, Vec3::ZERO)
            },
            instances: vec![RenderInstance::new(
                plane,
                material,
                Mat4::from_quat(rotation),
            )],
            decals: vec![floor_decal(Vec3::ZERO, [1.0, 1.0], [1.0, 0.0, 0.0])],
            ..RenderScene::default()
        }
    };
    let probe = |renderer: &mut Renderer, degrees: f32| {
        let scene = tilted(degrees);
        let shot = capture(renderer, &scene, &albedo_view());
        rgb_at(&shot, &scene, Vec3::ZERO)
    };
    assert_rgb(probe(&mut renderer, 30.0), [255, 0, 0], 1, "30°");
    let cos = |degrees: f32| degrees.to_radians().cos();
    let fade = (cos(70.0) - cos(80.0)) / (cos(60.0) - cos(80.0));
    let expected = [
        srgb(0.5 + 0.5 * fade),
        srgb(0.5 - 0.5 * fade),
        srgb(0.5 - 0.5 * fade),
    ];
    assert_rgb(probe(&mut renderer, 70.0), expected, 3, "70°");
    assert_rgb(probe(&mut renderer, 85.0), [GRAY; 3], 1, "85°");
}

#[test]
fn newer_decals_cover_older_ones_and_full_clusters_keep_the_newest() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = floor_scene(&mut renderer);
    scene.decals = vec![floor_decal(Vec3::ZERO, [1.0, 1.0], [1.0, 0.0, 0.0])];
    let mut ring = DecalRing::default();
    ring.push(floor_decal(
        Vec3::new(0.1, 0.0, 0.0),
        [0.6, 0.6],
        [0.0, 1.0, 0.0],
    ));
    ring.push(floor_decal(
        Vec3::new(-0.1, 0.0, 0.0),
        [0.6, 0.6],
        [0.0, 0.0, 1.0],
    ));
    // Seventy small decals on one spot, each its own color: more than a cluster holds. The spot
    // is in the middle of the screen tile (11, 6).
    let spot = Vec3::new(1.09, 0.0, 0.62);
    let shade = |index: u32| [index as f32 / 69.0, 1.0 - index as f32 / 69.0, 0.5];
    for index in 0..70 {
        ring.push(floor_decal(spot, [0.08, 0.08], shade(index)));
    }
    scene.bullet_holes = ring;
    let shot = capture(&mut renderer, &scene, &albedo_view());
    let at = |x: f32, z: f32| rgb_at(&shot, &scene, Vec3::new(x, 0.0, z));
    assert_rgb(at(0.0, 0.42), [255, 0, 0], 1, "the static decal alone");
    assert_rgb(at(0.32, 0.0), [0, 255, 0], 1, "the older hole");
    assert_rgb(at(-0.32, 0.0), [0, 0, 255], 1, "the newer hole");
    assert_rgb(
        at(0.0, 0.0),
        [0, 0, 255],
        1,
        "the newer hole over the older one",
    );
    assert_rgb(
        at(spot.x, spot.z),
        [255, 0, srgb(0.5)],
        1,
        "the newest of the pile",
    );
    assert_eq!(shot.info.metrics.visible_decals, 73);

    // The cluster of the spot keeps the 63 newest, from the newest: GPU indices 72 down to 10
    // (the static decal is 0, the two holes 1 and 2, the pile 3 to 72).
    let (x, y) = pixel_of(&scene, spot);
    let tile = (x * CLUSTER_X / WIDTH, y * CLUSTER_Y / HEIGHT);
    assert_eq!(tile, (11, 6));
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let slice = (0..CLUSTER_Z)
        .find(|&k| {
            let (low, high) = cluster_box(&scene.camera, aspect, [tile.0, tile.1, k]);
            (low.z..=high.z).contains(&-3.0)
        })
        .expect("the floor's slice");
    let records = renderer.read_decal_clusters();
    let cluster = (slice * CLUSTER_Y + tile.1) * CLUSTER_X + tile.0;
    let base = (cluster * DECAL_CLUSTER_STRIDE) as usize;
    assert_eq!(records[base], MAX_DECALS_PER_CLUSTER);
    let indices = &records[base + 1..base + 1 + MAX_DECALS_PER_CLUSTER as usize];
    let expected: Vec<u32> = (10..=72).rev().collect();
    assert_eq!(indices, &expected[..]);
}

#[test]
fn decal_clusters_match_the_cpu_reference() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let floor = renderer
        .add_mesh("test/floor", &procedural::plane(20.0, 20.0))
        .expect("mesh");
    let material = gray(&mut renderer, true);
    let camera = Camera {
        fov_y_degrees: 60.0,
        near: 0.1,
        far: 100.0,
        ..Camera::look_at(Vec3::new(1.0, 1.7, 4.0), Vec3::new(-0.5, 0.6, -2.0))
    };
    let wall = |x: f32, y: f32, size: f32, spin: f32| {
        DecalDesc::on_surface(Vec3::new(x, y, -3.0), Vec3::Z, Vec3::splat(size), spin)
    };
    let decals = vec![
        // A painted line on the floor, 9 m long and 8 cm wide: few clusters despite its length.
        DecalDesc::on_surface(
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::Y,
            Vec3::new(0.08, 0.2, 9.0),
            35.0,
        ),
        DecalDesc::on_surface(
            Vec3::new(-2.0, 0.0, 0.5),
            Vec3::Y,
            Vec3::new(1.5, 0.5, 1.5),
            10.0,
        ),
        wall(-1.0, 1.2, 0.07, 0.0),
        wall(-0.9, 1.25, 0.07, 45.0),
        wall(0.8, 0.4, 0.6, 20.0),
        wall(2.5, 2.0, 0.3, 0.0),
        // Behind the camera: dropped before the culling.
        DecalDesc::on_surface(Vec3::new(1.0, 1.0, 8.0), Vec3::Z, Vec3::splat(0.5), 0.0),
    ];
    let mut bullet_holes = DecalRing::default();
    for step in 0..12 {
        let t = step as f32 / 11.0;
        bullet_holes.push(wall(
            -1.5 + 3.0 * t,
            0.6 + 0.8 * t,
            0.07,
            30.0 * step as f32,
        ));
    }
    let scene = RenderScene {
        camera,
        instances: vec![RenderInstance::new(floor, material, Mat4::IDENTITY)],
        decals,
        bullet_holes,
        ..RenderScene::default()
    };
    let shot = capture(&mut renderer, &scene, &RenderSettings::default());
    assert_eq!(
        shot.info.metrics.visible_decals, 18,
        "all but the one behind the camera"
    );
    let records = renderer.read_decal_clusters();
    let bounds = renderer.frame_decal_bounds().to_vec();
    assert_eq!(bounds.len(), 18);
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let (mut compared, mut occupied, mut line_clusters) = (0, 0, 0);
    for z in 0..CLUSTER_Z {
        for y in 0..CLUSTER_Y {
            for x in 0..CLUSTER_X {
                let cluster = (z * CLUSTER_Y + y) * CLUSTER_X + x;
                let base = (cluster * DECAL_CLUSTER_STRIDE) as usize;
                let count = records[base] as usize;
                let found = &records[base + 1..base + 1 + count];
                line_clusters += usize::from(found.contains(&0));
                match cluster_record(&bounds, &camera, aspect, [x, y, z]) {
                    Expected::Ambiguous => continue,
                    Expected::Record(expected) => {
                        assert_eq!(found, &expected[..], "cluster ({x}, {y}, {z})");
                        compared += 1;
                        occupied += usize::from(!expected.is_empty());
                    }
                }
            }
        }
    }
    assert!(compared > 3300, "{compared} of 3456 clusters compared");
    assert!(occupied > 40, "{occupied} clusters hold decals");
    // The line's bounding sphere (4.5 m) would put it in far more clusters than its box does.
    let sphere_clusters = (0..CLUSTER_Z * CLUSTER_Y * CLUSTER_X)
        .filter(|&cluster| {
            let (x, y, z) = (
                cluster % CLUSTER_X,
                cluster / CLUSTER_X % CLUSTER_Y,
                cluster / (CLUSTER_X * CLUSTER_Y),
            );
            let (low, high) = cluster_box(&camera, aspect, [x, y, z]);
            let [center, half_x, half_y, half_z] = bounds[0].parts();
            let radius = (half_x + half_y + half_z).length();
            center.clamp(low, high).distance(center) <= radius
        })
        .count();
    assert!(
        line_clusters * 10 < sphere_clusters,
        "the line is in {line_clusters} clusters, its sphere would be in {sphere_clusters}"
    );
}

#[test]
fn the_engine_atlas_draws_a_bullet_hole_with_its_crater() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let images = engine_atlas(64);
    let albedo = renderer
        .add_texture("textures/decal_atlas.png", &images.albedo)
        .expect("albedo");
    let normal = renderer
        .add_texture("textures/decal_atlas_normal.png", &images.normal)
        .expect("normals");
    let plane = renderer
        .add_mesh("test/wall", &procedural::plane(3.0, 3.0))
        .expect("mesh");
    let material = gray(&mut renderer, true);
    // A wall facing +Z with a 20 cm hole in its middle, seen from 60 cm.
    let facing_camera = Mat4::from_quat(Quat::from_rotation_x(90f32.to_radians()));
    let hole = DecalDesc {
        rect: AtlasDecal::BulletHole.rect(),
        ..DecalDesc::on_surface(Vec3::ZERO, Vec3::Z, Vec3::splat(0.2), 0.0)
    };
    let scene = RenderScene {
        camera: Camera {
            fov_y_degrees: 30.0,
            ..Camera::look_at(Vec3::new(0.0, 0.0, 0.6), Vec3::ZERO)
        },
        instances: vec![RenderInstance::new(plane, material, facing_camera)],
        decal_atlas: Some(DecalAtlas {
            albedo,
            normal: Some(normal),
        }),
        bullet_holes: {
            let mut ring = DecalRing::default();
            ring.push(hole);
            ring
        },
        ..RenderScene::default()
    };
    let shot = capture(&mut renderer, &scene, &albedo_view());
    let at = |shot: &Capture, x: f32, y: f32| rgb_at(shot, &scene, Vec3::new(x, y, 0.0));
    assert!(
        at(&shot, 0.0, 0.0)[0] < 40,
        "a dark core: {:?}",
        at(&shot, 0.0, 0.0)
    );
    assert_rgb(
        at(&shot, 0.09, 0.09),
        [GRAY; 3],
        2,
        "the cell's empty corner",
    );
    // The crater walls lean towards the hole: left of it the normal turns right (+X), right of
    // it left; elsewhere the wall's +Z (the normals view stores n * 0.5 + 0.5).
    let normals = capture(
        &mut renderer,
        &scene,
        &RenderSettings::with_view(DebugView::Normals),
    );
    let left = at(&normals, -0.02, 0.0);
    let right = at(&normals, 0.02, 0.0);
    assert!(
        left[0] > 150 && right[0] < 105,
        "left {left:?}, right {right:?}"
    );
    assert_rgb(at(&normals, 0.2, 0.12), [128, 128, 255], 1, "flat outside");
    // Without the normal map in the atlas the surface keeps its normal.
    let mut flat = scene.clone();
    flat.decal_atlas = Some(DecalAtlas::new(albedo));
    let plain = capture(
        &mut renderer,
        &flat,
        &RenderSettings::with_view(DebugView::Normals),
    );
    assert_rgb(
        at(&plain, -0.02, 0.0),
        [128, 128, 255],
        1,
        "no relief without normals",
    );
}

#[test]
fn decal_relief_adds_to_the_normal_map_of_the_surface() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // Tiles of 2 m on the 8 m floor, their edges bevelled over 40 cm: right of x = 0 the floor
    // leans to -X.
    let bevels = renderer
        .add_texture("test/tiles", &procedural::tile_normal_map(128, 4, 0.2))
        .expect("normal map");
    let tiled = renderer
        .add_material(
            "test/tiled",
            &MaterialDesc {
                normal: Some(bevels),
                ..MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3])
            },
        )
        .expect("material");
    let mut scene = floor_scene(&mut renderer);
    for instance in &mut scene.instances {
        instance.material = tiled;
    }
    let white = renderer
        .add_texture(
            "test/white",
            &texture::solid(TextureFormat::Rgba8UnormSrgb, [255; 4]),
        )
        .expect("albedo");
    let relief = |renderer: &mut Renderer, encoded: [u8; 2]| {
        renderer
            .add_texture(
                "test/relief",
                &texture::solid(
                    TextureFormat::Rgba8Unorm,
                    [encoded[0], encoded[1], 255, 255],
                ),
            )
            .expect("normals")
    };
    let flat = relief(&mut renderer, [128, 128]);
    // About 35° towards the decal's +X (the world's +X on this floor).
    let tilted = relief(&mut renderer, [200, 128]);
    let bevel = Vec3::new(0.2, 0.0, 1.0);
    let middle = Vec3::new(1.0, 0.0, 1.0);
    let normals = RenderSettings::with_view(DebugView::Normals);
    let normals_at = |renderer: &mut Renderer, scene: &RenderScene| {
        let shot = capture(renderer, scene, &normals);
        [rgb_at(&shot, scene, bevel), rgb_at(&shot, scene, middle)]
    };
    let [plain_bevel, plain_middle] = normals_at(&mut renderer, &scene);
    assert!(
        plain_bevel[0] < 90,
        "the bevel leans to -X: {plain_bevel:?}"
    );
    assert_rgb(plain_middle, [128, 255, 128], 1, "the middle of a tile");
    // One decal covering both points fully, in front of an atlas with normals.
    scene.decals = vec![floor_decal(Vec3::new(0.6, 0.0, 1.0), [2.0, 0.6], [1.0; 3])];
    scene.decal_atlas = Some(DecalAtlas {
        albedo: white,
        normal: Some(flat),
    });
    let [flat_bevel, flat_middle] = normals_at(&mut renderer, &scene);
    assert_rgb(flat_bevel, plain_bevel, 2, "a flat texel keeps the bevel");
    assert_rgb(flat_middle, plain_middle, 2, "and the flat middle");
    scene.decal_atlas = Some(DecalAtlas {
        albedo: white,
        normal: Some(tilted),
    });
    let [tilted_bevel, tilted_middle] = normals_at(&mut renderer, &scene);
    assert!(
        tilted_middle[0] > 185,
        "the decal's tilt: {tilted_middle:?}"
    );
    // On the bevel the two tilts add up, nearly cancelling: neither the bevel's nor the decal's.
    assert!(
        tilted_bevel[0] > plain_bevel[0] + 40 && tilted_bevel[0] + 40 < tilted_middle[0],
        "bevel {plain_bevel:?} plus decal {tilted_middle:?}: {tilted_bevel:?}"
    );
}

#[test]
fn decals_set_the_roughness_they_ask_for() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = floor_scene(&mut renderer);
    scene.decals = vec![
        DecalDesc {
            roughness: Some(0.2),
            ..floor_decal(Vec3::new(-0.6, 0.0, 0.0), [0.8, 0.8], [1.0; 3])
        },
        floor_decal(Vec3::new(0.6, 0.0, 0.0), [0.8, 0.8], [1.0; 3]),
    ];
    let shot = capture(
        &mut renderer,
        &scene,
        &RenderSettings::with_view(DebugView::Roughness),
    );
    let at = |x: f32| rgb_at(&shot, &scene, Vec3::new(x, 0.0, 0.0))[0];
    assert!(at(-0.6).abs_diff(51) <= 1, "the decal's 0.2: {}", at(-0.6));
    assert_eq!(at(0.6), 255, "a decal without roughness keeps the floor's");
    assert_eq!(at(1.5), 255, "the floor");
}

#[test]
fn decal_atlases_are_checked() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = floor_scene(&mut renderer);
    let linear = renderer
        .add_texture(
            "textures/linear.png",
            &texture::solid(TextureFormat::Rgba8Unorm, [255; 4]),
        )
        .expect("texture");
    let field = |renderer: &mut Renderer, scene: &RenderScene| match renderer.capture(
        scene,
        &RenderSettings::default(),
        WIDTH,
        HEIGHT,
    ) {
        Err(RenderError::InvalidScene { field, .. }) => field,
        other => panic!("expected an invalid scene, got {:?}", other.map(|_| ())),
    };
    scene.decal_atlas = Some(DecalAtlas::new(linear));
    assert_eq!(field(&mut renderer, &scene), "decal_atlas.albedo");
    let srgb = renderer
        .add_texture(
            "textures/srgb.png",
            &texture::solid(TextureFormat::Rgba8UnormSrgb, [255; 4]),
        )
        .expect("texture");
    scene.decal_atlas = Some(DecalAtlas {
        albedo: srgb,
        normal: Some(crate::handle::TextureHandle::new(99)),
    });
    assert_eq!(field(&mut renderer, &scene), "decal_atlas.normal");
    scene.decal_atlas = Some(DecalAtlas {
        albedo: srgb,
        normal: Some(linear),
    });
    scene.decals = vec![DecalDesc::new(Mat4::ZERO)];
    assert_eq!(field(&mut renderer, &scene), "decals[0].transform");
    scene.decals.clear();
    assert!(
        renderer
            .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
            .is_ok()
    );
}

#[test]
fn decal_images_do_not_depend_on_the_renderer_or_the_frames_before() {
    let (Some(mut first), Some(mut second)) = (renderer(), renderer()) else {
        return;
    };
    let build = |renderer: &mut Renderer| {
        let images = engine_atlas(32);
        let albedo = renderer
            .add_texture("atlas", &images.albedo)
            .expect("albedo");
        let normal = renderer
            .add_texture("normals", &images.normal)
            .expect("normals");
        let mut scene = floor_scene(renderer);
        scene.camera = Camera::look_at(Vec3::new(0.5, 1.5, 2.0), Vec3::ZERO);
        scene.decal_atlas = Some(DecalAtlas {
            albedo,
            normal: Some(normal),
        });
        scene.decals = AtlasDecal::ALL
            .iter()
            .enumerate()
            .map(|(index, cell)| DecalDesc {
                rect: cell.rect(),
                ..floor_decal(
                    Vec3::new(index as f32 * 0.6 - 0.9, 0.0, 0.0),
                    [0.5, 0.5],
                    [1.0; 3],
                )
            })
            .collect();
        scene
    };
    let scene = build(&mut first);
    let other = build(&mut second);
    assert_eq!(scene, other, "the same handles on both renderers");
    let settings = RenderSettings::default();
    let reference = capture(&mut first, &scene, &settings);
    // The second renderer draws something else first: no decals, then another view of them.
    let mut empty = other.clone();
    empty.decals.clear();
    empty.decal_atlas = None;
    capture(&mut second, &empty, &settings);
    let mut moved = other.clone();
    moved.camera = Camera::look_at(Vec3::new(-1.0, 2.0, 1.0), Vec3::ZERO);
    capture(&mut second, &moved, &settings);
    let again = capture(&mut second, &other, &settings);
    assert_eq!(reference.image, again.image, "identical bytes");
    assert_eq!(reference.info.metrics.visible_decals, 4);
}
