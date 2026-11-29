//! GPU tests of the style reference scene (design §2, ADR-0106): it renders from every camera,
//! the enemy stands out from the walls, the shade is never black and the materials follow the
//! style rules. Without a usable adapter every test writes `skipped ...` on the process stderr
//! and passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

mod support;

use std::collections::BTreeSet;

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::math::Vec3;
use ferro_render::reference::{self, ENEMY, ReferenceTextures};
use ferro_render::{Image, MaterialDesc, MaterialModel, RenderScene, RenderSettings, Renderer};
use support::{linear_of, luma, renderer};

/// Size of the frames: large enough for the enemy to cover a few dozen pixels.
const WIDTH: u32 = 480;
const HEIGHT: u32 = 270;

/// Pixel (column, row) where `point` appears in a `WIDTH` x `HEIGHT` frame of `scene`.
fn pixel_of(scene: &RenderScene, point: Vec3) -> (u32, u32) {
    let clip = scene.camera.view_projection(WIDTH as f32 / HEIGHT as f32) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = (ndc.x * 0.5 + 0.5) * WIDTH as f32;
    let y = (0.5 - ndc.y * 0.5) * HEIGHT as f32;
    (x as u32, y as u32)
}

/// Mean sRGB bytes of the `(2r+1)^2` pixels around `(x, y)`.
fn mean_around(image: &Image, (x, y): (u32, u32), r: u32) -> [f32; 3] {
    let mut sum = [0.0; 3];
    let mut count = 0.0;
    for py in y - r..=y + r {
        for px in x - r..=x + r {
            let pixel = image.pixel(px, py);
            for (s, &c) in sum.iter_mut().zip(&pixel[..3]) {
                *s += f32::from(c);
            }
            count += 1.0;
        }
    }
    sum.map(|s| s / count)
}

/// HSV saturation of a color: 0 for grays, 1 for pure hues.
fn saturation([r, g, b]: [f32; 3]) -> f32 {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max <= 0.0 { 0.0 } else { (max - min) / max }
}

fn capture(renderer: &mut Renderer, scene: &RenderScene) -> ferro_render::Capture {
    renderer
        .capture(scene, &RenderSettings::default(), WIDTH, HEIGHT)
        .expect("capture")
}

#[test]
fn the_reference_scene_renders_from_every_camera() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let reference = reference::build(&mut renderer).expect("reference scene");
    let total = reference.scene.instances.len();
    assert_eq!(reference.names.len(), total, "one name per instance");
    let unique: BTreeSet<&str> = reference.names.iter().copied().collect();
    assert_eq!(unique.len(), total, "instance names are unique");
    assert!(reference.scene.validate().is_ok());
    assert!(
        reference.scene.environment.is_some(),
        "the HDR sky lights it"
    );
    assert_eq!(reference.cameras.len(), 4);
    let mut culled = Vec::new();
    for camera in &reference.cameras {
        let scene = reference.seen_from(camera.name).expect("camera");
        let capture = capture(&mut renderer, &scene);
        let metrics = &capture.info.metrics;
        culled.push((camera.name, metrics.culled_instances));
        assert_eq!(
            (metrics.instances + metrics.culled_instances) as usize,
            total,
            "{}: drawn and culled instances add up",
            camera.name
        );
        assert!(metrics.instances >= 8, "{}: {metrics:?}", camera.name);
        assert!(metrics.visible_lights >= 1, "{}: {metrics:?}", camera.name);
        assert_eq!(metrics.passes.len(), 10, "{}", camera.name);
        let lumas: Vec<f32> = (0..HEIGHT)
            .step_by(9)
            .flat_map(|y| (0..WIDTH).step_by(9).map(move |x| (x, y)))
            .map(|(x, y)| luma(capture.image.pixel(x, y)))
            .collect();
        let (low, high) = lumas
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &l| (lo.min(l), hi.max(l)));
        assert!(
            high - low > 60.0,
            "{}: a flat image ({low}..{high})",
            camera.name
        );
    }
    // The overview sees the whole courtyard; the corner camera turns its back to half of it.
    assert_eq!(culled[0], ("overview", 0));
    assert!(culled[1].0 == "corner" && culled[1].1 >= 5, "{culled:?}");
}

#[test]
fn the_enemy_stands_out_from_the_calm_walls() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let reference = reference::build(&mut renderer).expect("reference scene");
    let enemy = reference.instance(ENEMY).expect("the enemy");
    let center = reference.scene.instances[enemy]
        .transform
        .transform_point3(Vec3::new(0.0, 0.3, 0.0));
    for name in ["enemy", "overview"] {
        let scene = reference.seen_from(name).expect("camera");
        let image = capture(&mut renderer, &scene).image;
        let on_enemy = mean_around(&image, pixel_of(&scene, center), 1);
        // What is behind the capsule a little to its left and right on screen: walls and props.
        let right = scene.camera.transform.right();
        let beside: Vec<[f32; 3]> = [-1.0, 1.0]
            .into_iter()
            .map(|side| {
                let point = center + right * side;
                mean_around(&image, pixel_of(&scene, point), 1)
            })
            .collect();
        let enemy_saturation = saturation(on_enemy);
        assert!(
            enemy_saturation > 0.55 && on_enemy[0] > 2.0 * on_enemy[1],
            "{name}: the enemy is a saturated red: {on_enemy:?}"
        );
        for background in beside {
            assert!(
                saturation(background) + 0.2 < enemy_saturation,
                "{name}: the background {background:?} is calmer than the enemy {on_enemy:?}"
            );
        }
    }
}

#[test]
fn the_shade_is_never_black() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let reference = reference::build(&mut renderer).expect("reference scene");
    for camera in &reference.cameras {
        let scene = reference.seen_from(camera.name).expect("camera");
        let image = capture(&mut renderer, &scene).image;
        let pixels = (WIDTH * HEIGHT) as usize;
        let dark = image
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| luma(**pixel) < 40.0)
            .count();
        // Design §2: a bright ambient, no black zones (only thin seams and creases are dark).
        assert!(
            dark * 200 < pixels,
            "{}: {dark} of {pixels} pixels are nearly black",
            camera.name
        );
    }
}

/// The generated albedo texture of the textured instance called `name`.
fn albedo_texture<'a>(textures: &'a ReferenceTextures, name: &str) -> Option<&'a TextureData> {
    match name {
        "floor" => Some(&textures.floor),
        "letter_a" => Some(&textures.letter),
        "sign" => Some(&textures.sign),
        name if name.starts_with("wall_") => Some(&textures.wall),
        name if name.starts_with("crate_") => Some(&textures.crate_planks),
        _ => None,
    }
}

/// The most saturated color a surface of `material` shows (linear RGB, style saturation
/// applied as the shader does): its tint, times every painted texel (alpha at least one half)
/// of its albedo `texture`.
fn most_saturated_color(material: &MaterialDesc, texture: Option<&TextureData>) -> f32 {
    let styled = |rgb: [f32; 3]| {
        let color = [0, 1, 2].map(|c| rgb[c] * material.albedo_tint[c]);
        let gray = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
        let s = material.style.saturation;
        saturation(color.map(|c| (gray + (c - gray) * s).max(0.0)))
    };
    match texture {
        None => styled([1.0; 3]),
        Some(texture) => {
            assert_eq!(texture.format, TextureFormat::Rgba8UnormSrgb);
            texture.mips[0]
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|texel| texel[3] >= 128)
                .map(|texel| styled([0, 1, 2].map(|c| linear_of(texel[c]))))
                .fold(0.0, f32::max)
        }
    }
}

#[test]
fn materials_follow_the_style_rules() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let reference = reference::build(&mut renderer).expect("reference scene");
    let textures = reference::textures();
    let mut metallic = Vec::new();
    let mut surfaces = Vec::new();
    for (instance, &name) in reference.scene.instances.iter().zip(&reference.names) {
        let material = renderer.material(instance.material).expect("material");
        if material.metallic_scale > 0.0 {
            metallic.push(name);
        }
        if material.model == MaterialModel::StandardPbr && material.metallic_scale == 0.0 {
            // Design §2: medium-high roughness on dielectrics.
            assert!(material.roughness_scale >= 0.5, "{name}: {material:?}");
        }
        let texture = albedo_texture(&textures, name);
        assert_eq!(
            texture.is_some(),
            material.albedo.is_some(),
            "{name}: list the albedo texture of every textured instance"
        );
        // Painted surfaces: everything the light shades. Emitters (the sign, the lamps) show
        // the color of their light instead.
        if matches!(
            material.model,
            MaterialModel::StandardPbr | MaterialModel::Foliage | MaterialModel::Transparent
        ) {
            surfaces.push((most_saturated_color(material, texture), name));
        }
    }
    // Design §2: metal only where needed.
    assert_eq!(metallic, ["pipe_run", "pipe_drop", "sign_frame"]);
    // Figure/ground: the enemy is the most saturated surface of the scene, ahead of every
    // texel of the textured ones (crates, wall band, floor, the painted letter).
    surfaces.sort_by(|a, b| b.0.total_cmp(&a.0));
    assert_eq!(surfaces[0].1, ENEMY, "{surfaces:?}");
    assert!(
        surfaces[0].0 > surfaces[1].0 + 0.1,
        "the enemy stands clearly apart: {surfaces:?}"
    );
    assert!(
        surfaces.iter().any(|(_, name)| name.starts_with("crate_")),
        "{surfaces:?}"
    );
}
