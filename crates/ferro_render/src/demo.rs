//! A small built-in scene for examples, tests and smoke checks: a textured floor and wall,
//! boxes, spheres, an emissive marker and a mirrored instance.

use ferro_core::Transform;
use ferro_core::math::{Mat4, Quat, Vec3};

use crate::error::RenderError;
use crate::material::{MaterialDesc, MaterialModel};
use crate::procedural;
use crate::renderer::Renderer;
use crate::scene::{Camera, RenderInstance, RenderScene};

/// Linear RGB of an 8-bit sRGB color.
pub fn srgb(r: u8, g: u8, b: u8) -> [f32; 3] {
    [r, g, b].map(|c| {
        let v = f32::from(c) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// Uploads the demo meshes, textures and materials to `renderer` and returns the scene.
pub fn build(renderer: &mut Renderer) -> Result<RenderScene, RenderError> {
    let cube = renderer.add_mesh("demo/cube", &procedural::cube(1.0))?;
    let sphere = renderer.add_mesh("demo/sphere", &procedural::uv_sphere(0.5, 48, 24))?;
    let floor = renderer.add_mesh("demo/floor", &procedural::plane(12.0, 12.0))?;
    let checker = renderer.add_texture(
        "demo/checker",
        &procedural::checker_texture(256, 8, [178, 176, 168], [118, 116, 110]),
    )?;
    let tiles = renderer.add_texture("demo/tiles", &procedural::tile_normal_map(256, 4, 0.06))?;

    let tiled = |uv_scale| MaterialDesc {
        albedo: Some(checker),
        normal: Some(tiles),
        uv_scale,
        roughness_scale: 0.8,
        ..MaterialDesc::default()
    };
    let floor_material = renderer.add_material("demo/floor", &tiled([6.0, 6.0]))?;
    let wall_material = renderer.add_material("demo/wall", &tiled([4.0, 1.5]))?;
    let solid = |rgb| MaterialDesc::solid(MaterialModel::StandardPbr, rgb);
    let red = renderer.add_material("demo/red", &solid(srgb(196, 64, 52)))?;
    let blue = renderer.add_material("demo/blue", &solid(srgb(64, 112, 196)))?;
    let white = renderer.add_material(
        "demo/white",
        &MaterialDesc {
            roughness_scale: 0.35,
            ..solid(srgb(228, 226, 220))
        },
    )?;
    let gold = renderer.add_material(
        "demo/gold",
        &MaterialDesc {
            metallic_scale: 1.0,
            roughness_scale: 0.3,
            ..solid(srgb(220, 176, 80))
        },
    )?;
    let glow = renderer.add_material(
        "demo/glow",
        &MaterialDesc {
            emissive: [1.0, 0.55, 0.15],
            ..MaterialDesc::solid(MaterialModel::Unlit, [0.0; 3])
        },
    )?;

    let place = |mesh, material, translation: Vec3, yaw_degrees: f32, scale: Vec3| {
        let transform = Transform {
            translation,
            rotation: Quat::from_rotation_y(yaw_degrees.to_radians()),
            scale,
        };
        RenderInstance {
            mesh,
            material,
            transform: transform.matrix(),
        }
    };
    let instances = vec![
        RenderInstance {
            mesh: floor,
            material: floor_material,
            transform: Mat4::IDENTITY,
        },
        place(
            cube,
            wall_material,
            Vec3::new(0.0, 1.5, -3.6),
            0.0,
            Vec3::new(8.0, 3.0, 0.2),
        ),
        place(cube, red, Vec3::new(-1.7, 0.5, 0.0), 25.0, Vec3::ONE),
        place(
            cube,
            blue,
            Vec3::new(1.9, 1.2, -1.4),
            -15.0,
            Vec3::new(0.8, 2.4, 0.8),
        ),
        place(
            sphere,
            white,
            Vec3::new(0.0, 0.6, 0.6),
            0.0,
            Vec3::splat(1.2),
        ),
        place(
            sphere,
            gold,
            Vec3::new(1.4, 0.35, 1.3),
            0.0,
            Vec3::splat(0.7),
        ),
        place(
            cube,
            glow,
            Vec3::new(-0.7, 0.15, 1.9),
            40.0,
            Vec3::splat(0.3),
        ),
        // Negative scale: drawn with the mirrored pipeline, must look like a normal box.
        place(
            cube,
            red,
            Vec3::new(-2.9, 0.35, -1.8),
            -30.0,
            Vec3::new(-0.7, 0.7, 0.7),
        ),
    ];
    Ok(RenderScene {
        camera: Camera {
            fov_y_degrees: 55.0,
            ..Camera::look_at(Vec3::new(0.0, 2.4, 6.5), Vec3::new(0.0, 0.8, 0.0))
        },
        instances,
        ..RenderScene::default()
    })
}

#[cfg(test)]
mod tests {
    use super::srgb;

    #[test]
    fn srgb_bytes_convert_to_linear() {
        assert_eq!(srgb(0, 255, 0), [0.0, 1.0, 0.0]);
        let [mid, _, _] = srgb(128, 0, 0);
        assert!((mid - 0.2158).abs() < 1e-3, "{mid}");
    }
}
