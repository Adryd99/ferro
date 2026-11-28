//! Content types to the renderer's plain data, field by field (ADR-0096, ADR-0110): materials,
//! the environment's lights, cameras and local lights.

use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_render::{MaterialDesc, MaterialModel, StyleParams, TextureHandle};
use ferro_scene::{Environment, Material, PointLight, SpotLight};
use serde::Serialize;

/// The renderer's model for a content material model, or why it has none yet.
pub(crate) fn material_model(model: ferro_scene::MaterialModel) -> Result<MaterialModel, String> {
    match model {
        ferro_scene::MaterialModel::StandardPbr => Ok(MaterialModel::StandardPbr),
        ferro_scene::MaterialModel::Unlit => Ok(MaterialModel::Unlit),
        other => Err(format!(
            "material model `{other:?}` is not supported by this renderer yet (M4); use \
             `StandardPbr` or `Unlit`"
        )),
    }
}

/// The uploaded textures of a material's slots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MaterialTextures {
    /// The `albedo` texture (sRGB).
    pub(crate) albedo: Option<TextureHandle>,
    /// The `normal` map (linear).
    pub(crate) normal: Option<TextureHandle>,
    /// The `orm` texture (linear).
    pub(crate) orm: Option<TextureHandle>,
}

/// The renderer's material for a content material file with its textures uploaded: every field
/// copied as it is (the two types share names and defaults, ADR-0096).
pub(crate) fn material_desc(
    material: &Material,
    textures: MaterialTextures,
) -> Result<MaterialDesc, String> {
    Ok(MaterialDesc {
        model: material_model(material.model)?,
        albedo: textures.albedo,
        albedo_tint: material.albedo_tint,
        normal: textures.normal,
        normal_strength: material.normal_strength,
        orm: textures.orm,
        roughness_scale: material.roughness_scale,
        metallic_scale: material.metallic_scale,
        uv_scale: material.uv_scale,
        emissive: material.emissive,
        style: StyleParams {
            rim: material.style.rim,
            wrap: material.style.wrap,
            specular_clamp: material.style.specular_clamp,
            saturation: material.style.saturation,
        },
    })
}

/// The renderer's sun of an environment.
pub(crate) fn sun(environment: &Environment) -> ferro_render::Sun {
    ferro_render::Sun {
        direction: Vec3::from_array(environment.sun.direction),
        color: environment.sun.color,
        intensity: environment.sun.intensity,
    }
}

/// The renderer's ambient light of an environment (until image-based lighting, M4).
pub(crate) fn ambient(environment: &Environment) -> ferro_render::Ambient {
    ferro_render::Ambient {
        color: environment.ambient.color,
        intensity: environment.ambient.intensity,
    }
}

/// The renderer's camera for a `Camera` component at `transform`.
pub(crate) fn camera(camera: &ferro_scene::Camera, transform: Transform) -> ferro_render::Camera {
    ferro_render::Camera {
        transform,
        fov_y_degrees: camera.fov_y_degrees,
        near: camera.near,
        far: camera.far,
    }
}

/// A local light of a frame, in the form of the renderer's lights of ADR-0100 (M4 draws them;
/// until then the extract only reports them).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum LightDesc {
    /// An omnidirectional light.
    Point {
        /// Position in world space, in meters.
        position: [f32; 3],
        /// Linear RGB color.
        color: [f32; 3],
        /// Irradiance at 1 m, in the units of the sun.
        intensity: f32,
        /// Distance where the light fades to zero, in meters.
        range: f32,
    },
    /// A cone light.
    Spot {
        /// Position of the apex in world space, in meters.
        position: [f32; 3],
        /// Unit direction of the cone's axis.
        direction: [f32; 3],
        /// Linear RGB color.
        color: [f32; 3],
        /// Irradiance at 1 m on the axis, in the units of the sun.
        intensity: f32,
        /// Distance where the light fades to zero, in meters.
        range: f32,
        /// Half-angle of the fully lit cone, in degrees.
        inner_angle_degrees: f32,
        /// Half-angle where the light reaches zero, in degrees.
        outer_angle_degrees: f32,
    },
}

impl LightDesc {
    /// The point light at `transform`'s position.
    pub(crate) fn point(light: &PointLight, transform: &Transform) -> Self {
        Self::Point {
            position: transform.translation.to_array(),
            color: light.color,
            intensity: light.intensity,
            range: light.range,
        }
    }

    /// The spot light at `transform`'s position, pointing along its forward (-Z).
    pub(crate) fn spot(light: &SpotLight, transform: &Transform) -> Self {
        Self::Spot {
            position: transform.translation.to_array(),
            direction: transform.forward().normalize_or(Vec3::NEG_Z).to_array(),
            color: light.color,
            intensity: light.intensity,
            range: light.range,
            inner_angle_degrees: light.inner_angle_degrees,
            outer_angle_degrees: light.outer_angle_degrees,
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Quat, Vec3};
    use ferro_render::{MaterialDesc, MaterialModel};
    use ferro_scene::{Environment, Material, PointLight, SpotLight, StyleParams};

    use super::{LightDesc, MaterialTextures, ambient, camera, material_desc, sun};

    #[test]
    fn default_content_maps_to_the_renderer_defaults() {
        let desc =
            material_desc(&Material::default(), MaterialTextures::default()).expect("supported");
        assert_eq!(
            desc,
            MaterialDesc::default(),
            "same names and defaults (ADR-0096)"
        );
        let environment = Environment::default();
        assert_eq!(sun(&environment), ferro_render::Sun::default());
        assert_eq!(ambient(&environment), ferro_render::Ambient::default());
        let camera = camera(&ferro_scene::Camera::default(), Transform::IDENTITY);
        assert_eq!(camera, ferro_render::Camera::default());
    }

    #[test]
    fn every_material_field_is_copied() {
        let material = Material {
            model: ferro_scene::MaterialModel::Unlit,
            albedo_tint: [0.5, 0.25, 0.125],
            normal_strength: 0.6,
            roughness_scale: 0.7,
            metallic_scale: 0.8,
            emissive: [1.0, 2.0, 3.0],
            style: StyleParams {
                rim: 0.15,
                wrap: 0.2,
                specular_clamp: 0.6,
                saturation: 0.9,
            },
            uv_scale: [2.0, 3.0],
            ..Material::default()
        };
        let desc = material_desc(&material, MaterialTextures::default()).expect("supported");
        assert_eq!(desc.model, MaterialModel::Unlit);
        assert_eq!(desc.albedo_tint, [0.5, 0.25, 0.125]);
        assert_eq!(
            (
                desc.normal_strength,
                desc.roughness_scale,
                desc.metallic_scale
            ),
            (0.6, 0.7, 0.8)
        );
        assert_eq!(desc.emissive, [1.0, 2.0, 3.0]);
        assert_eq!(desc.uv_scale, [2.0, 3.0]);
        assert_eq!(
            (
                desc.style.rim,
                desc.style.wrap,
                desc.style.specular_clamp,
                desc.style.saturation
            ),
            (0.15, 0.2, 0.6, 0.9)
        );
        let foliage = Material {
            model: ferro_scene::MaterialModel::Foliage,
            ..Material::default()
        };
        let err = material_desc(&foliage, MaterialTextures::default()).expect_err("M4");
        assert!(err.contains("`Foliage`") && err.contains("M4"), "{err}");
    }

    #[test]
    fn lights_take_position_and_direction_from_the_transform() {
        let transform = Transform {
            translation: Vec3::new(1.0, 3.0, -2.0),
            // Looking straight down.
            rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            scale: Vec3::splat(5.0),
        };
        let LightDesc::Spot {
            position,
            direction,
            ..
        } = LightDesc::spot(&SpotLight::default(), &transform)
        else {
            panic!("a spot");
        };
        assert_eq!(position, [1.0, 3.0, -2.0]);
        assert!(Vec3::from_array(direction).abs_diff_eq(Vec3::NEG_Y, 1e-6));
        let point = LightDesc::point(&PointLight::default(), &transform);
        let json = serde_json::to_value(point).expect("json");
        assert_eq!(json["Point"]["range"], 10.0);
    }
}
