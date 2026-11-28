//! Helpers shared by the GPU test binaries: adapter skips (ADR-0023), small scenes and pixel
//! checks. Each binary uses a different subset.
#![allow(dead_code)]

use std::fmt::Display;
use std::io::Write;

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use ferro_render::{
    AdapterRequest, Camera, Gpu, MaterialDesc, MaterialHandle, MaterialModel, MeshHandle,
    RenderError, RenderInstance, RenderScene, RenderSettings, Renderer, ShadowSettings,
    SsaoSettings, Tonemapper, procedural,
};

/// Size of the test frames.
pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 180;

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures (CI jobs with lavapipe); `0`,
/// `false`, empty or unset keeps them; anything else is a mistake worth failing on.
pub fn gpu_required() -> bool {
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

/// Reports what a test could not check on this machine. The line goes straight to the process
/// stderr: libtest captures `println!` of passing tests, so a skip would look like a pass.
pub fn report_skip(reason: &dyn Display) {
    let test = std::thread::current()
        .name()
        .unwrap_or("a GPU test")
        .to_owned();
    // A failed write to stderr has nowhere else to go.
    let _ = writeln!(std::io::stderr(), "skipped {test}: {reason}");
}

/// Skips a test that found no usable adapter, or fails it if `FERRO_GPU_REQUIRE` is set.
pub fn no_adapter(err: &RenderError) {
    assert!(
        !gpu_required(),
        "FERRO_GPU_REQUIRE is set, but no adapter is usable: {err}"
    );
    report_skip(err);
}

/// A renderer on the adapter chosen by the environment, or `None` (after reporting the skip)
/// if the machine has no usable adapter.
pub fn renderer() -> Option<Renderer> {
    match Gpu::new(&AdapterRequest::from_env()) {
        Ok(gpu) => Some(Renderer::new(gpu).expect("renderer on a working adapter")),
        Err(err) if err.is_no_adapter() => {
            no_adapter(&err);
            None
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    }
}

/// Settings that store linear colors as they are (no tonemapping curve, no bloom, grading,
/// vignette or sharpening) and draw no shadows and no SSAO: exact values.
pub fn linear() -> RenderSettings {
    RenderSettings {
        tonemapper: Tonemapper::None,
        shadows: ShadowSettings::disabled(),
        ssao: SsaoSettings::disabled(),
        ..RenderSettings::default().without_post()
    }
}

/// [`linear`] with sun shadows at a small resolution (fast on lavapipe).
pub fn linear_with_shadows() -> RenderSettings {
    RenderSettings {
        shadows: ShadowSettings {
            resolution: 1024,
            ..ShadowSettings::default()
        },
        ..linear()
    }
}

pub fn unlit(renderer: &mut Renderer, rgb: [f32; 3]) -> MaterialHandle {
    renderer
        .add_material(
            "test/unlit",
            &MaterialDesc::solid(MaterialModel::Unlit, rgb),
        )
        .expect("material")
}

/// An unlit material emitting `radiance` (HDR values allowed).
pub fn emitter(renderer: &mut Renderer, radiance: [f32; 3]) -> MaterialHandle {
    renderer
        .add_material(
            "test/emitter",
            &MaterialDesc {
                emissive: radiance,
                ..MaterialDesc::solid(MaterialModel::Unlit, [0.0; 3])
            },
        )
        .expect("material")
}

pub fn lit(renderer: &mut Renderer, desc: MaterialDesc) -> MaterialHandle {
    renderer.add_material("test/lit", &desc).expect("material")
}

pub fn instance(
    mesh: MeshHandle,
    material: MaterialHandle,
    transform: Transform,
) -> RenderInstance {
    RenderInstance::new(mesh, material, transform.matrix())
}

pub fn scene(eye: Vec3, target: Vec3, instances: Vec<RenderInstance>) -> RenderScene {
    RenderScene {
        camera: Camera {
            fov_y_degrees: 50.0,
            ..Camera::look_at(eye, target)
        },
        instances,
        ..RenderScene::default()
    }
}

/// Pixel (column, row) where `point` appears in a `WIDTH` x `HEIGHT` frame of `scene`.
pub fn pixel_of(scene: &RenderScene, point: Vec3) -> (u32, u32) {
    let clip = scene.camera.view_projection(WIDTH as f32 / HEIGHT as f32) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = (ndc.x * 0.5 + 0.5) * WIDTH as f32;
    let y = (0.5 - ndc.y * 0.5) * HEIGHT as f32;
    (x as u32, y as u32)
}

/// sRGB byte of a linear value, as an sRGB render target stores it.
pub fn srgb_byte(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let v = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

/// Linear value of an sRGB byte.
pub fn linear_of(byte: u8) -> f32 {
    let v = f32::from(byte) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Byte a debug view stores for a unit vector component `n`.
pub fn normal_byte(n: f32) -> u8 {
    ((n * 0.5 + 0.5) * 255.0).round() as u8
}

/// Rec. 709 luminance of a pixel's bytes (for comparisons only).
pub fn luma(pixel: [u8; 4]) -> f32 {
    0.2126 * f32::from(pixel[0]) + 0.7152 * f32::from(pixel[1]) + 0.0722 * f32::from(pixel[2])
}

#[track_caller]
pub fn assert_rgb_near(actual: [u8; 4], expected: [u8; 3], tolerance: u8) {
    let close = actual[..3]
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance);
    assert!(
        close,
        "pixel {actual:?}, expected {expected:?} ± {tolerance}"
    );
}

/// A 4x4 single-color RGBA8 texture.
pub fn solid_texture(format: TextureFormat, rgba: [u8; 4]) -> TextureData {
    TextureData {
        width: 4,
        height: 4,
        layers: 1,
        cube: false,
        format,
        mips: vec![rgba.repeat(16)],
    }
}

/// A plane facing +Z (the camera) that fills the frame, with U to the right and V down.
pub fn wall(renderer: &mut Renderer, material: MaterialHandle) -> RenderScene {
    scaled_wall(renderer, material, Vec3::ONE)
}

/// [`wall`] with `scale` applied in the plane's own space (X: along U; -1 mirrors it).
pub fn scaled_wall(renderer: &mut Renderer, material: MaterialHandle, scale: Vec3) -> RenderScene {
    let plane = renderer
        .add_mesh("test/wall", &procedural::plane(2.0, 2.0))
        .expect("mesh");
    let facing_camera =
        Transform::from_rotation(Quat::from_rotation_x(90f32.to_radians())).with_scale(scale);
    scene(
        Vec3::new(0.0, 0.0, 1.5),
        Vec3::ZERO,
        vec![instance(plane, material, facing_camera)],
    )
}

/// An equirectangular `Rgba32Float` image of `width` x `width / 2` whose texel looking along
/// `direction` (ADR-0102 mapping: the center looks along -Z, u grows towards +X, v = 0 is the
/// zenith) holds `radiance(direction)`.
pub fn equirect(width: u32, radiance: impl Fn(Vec3) -> [f32; 3]) -> TextureData {
    let height = width / 2;
    let mut bytes = Vec::with_capacity((width * height * 16) as usize);
    for y in 0..height {
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let v = (y as f32 + 0.5) / height as f32;
            let theta = v * std::f32::consts::PI;
            let phi = (u - 0.5) * 2.0 * std::f32::consts::PI;
            let direction = Vec3::new(
                theta.sin() * phi.sin(),
                theta.cos(),
                -theta.sin() * phi.cos(),
            );
            let [r, g, b] = radiance(direction);
            for value in [r, g, b, 1.0] {
                bytes.extend(value.to_le_bytes());
            }
        }
    }
    TextureData {
        width,
        height,
        layers: 1,
        cube: false,
        format: TextureFormat::Rgba32Float,
        mips: vec![bytes],
    }
}
