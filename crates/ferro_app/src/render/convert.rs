//! Content types to the renderer's plain data, field by field (ADR-0096, ADR-0110, ADR-0113,
//! ADR-0154): materials, the environment's sun and skies, cameras, local lights, highlights and
//! decals.

use ferro_core::Transform;
use ferro_core::math::{Mat4, Vec3};
use ferro_render::decals::AtlasDecal;
use ferro_render::{
    DecalDesc, EnvironmentHandle, MaterialDesc, MaterialModel, StyleParams, TextureHandle,
};
use ferro_scene::{
    BulletHole, Decal, DecalCell, DecalFade, DecalImage, Environment, Highlight, Material,
    PointLight, SpotLight,
};

/// The renderer's model for a content material model: the five models of design §5 have the
/// same names on both sides (ADR-0101).
pub(crate) fn material_model(model: ferro_scene::MaterialModel) -> MaterialModel {
    match model {
        ferro_scene::MaterialModel::StandardPbr => MaterialModel::StandardPbr,
        ferro_scene::MaterialModel::Unlit => MaterialModel::Unlit,
        ferro_scene::MaterialModel::Foliage => MaterialModel::Foliage,
        ferro_scene::MaterialModel::Transparent => MaterialModel::Transparent,
        ferro_scene::MaterialModel::Emissive => MaterialModel::Emissive,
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
pub(crate) fn material_desc(material: &Material, textures: MaterialTextures) -> MaterialDesc {
    MaterialDesc {
        model: material_model(material.model),
        albedo: textures.albedo,
        albedo_tint: material.albedo_tint,
        normal: textures.normal,
        normal_strength: material.normal_strength,
        orm: textures.orm,
        roughness_scale: material.roughness_scale,
        metallic_scale: material.metallic_scale,
        uv_scale: material.uv_scale,
        emissive: material.emissive,
        alpha_cutoff: material.alpha_cutoff,
        opacity: material.opacity,
        receive_decals: material.receive_decals,
        style: StyleParams {
            rim: material.style.rim,
            wrap: material.style.wrap,
            specular_clamp: material.style.specular_clamp,
            saturation: material.style.saturation,
        },
    }
}

/// The renderer's sun of an environment.
pub(crate) fn sun(environment: &Environment) -> ferro_render::Sun {
    ferro_render::Sun {
        direction: Vec3::from_array(environment.sun.direction),
        color: environment.sun.color,
        intensity: environment.sun.intensity,
    }
}

/// The renderer's procedural sky of an environment.
pub(crate) fn sky(environment: &Environment) -> ferro_render::Sky {
    let sky = &environment.sky;
    ferro_render::Sky {
        zenith: sky.zenith,
        horizon: sky.horizon,
        ground: sky.ground,
        intensity: sky.intensity,
    }
}

/// The renderer's HDR environment of an environment whose sky image is uploaded as `map`.
pub(crate) fn hdri(environment: &Environment, map: EnvironmentHandle) -> ferro_render::Environment {
    ferro_render::Environment {
        map,
        intensity: environment.hdri_intensity,
        rotation_degrees: environment.hdri_rotation_degrees,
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

/// The renderer's point light at `transform`'s position.
pub(crate) fn point_light(light: &PointLight, transform: &Transform) -> ferro_render::Light {
    ferro_render::Light::Point(ferro_render::PointLight {
        position: transform.translation,
        color: light.color,
        intensity: light.intensity,
        range: light.range,
    })
}

/// The renderer's spot light at `transform`'s position, pointing along its forward (-Z).
pub(crate) fn spot_light(light: &SpotLight, transform: &Transform) -> ferro_render::Light {
    ferro_render::Light::Spot(ferro_render::SpotLight {
        position: transform.translation,
        direction: transform.forward().normalize_or(Vec3::NEG_Z),
        color: light.color,
        intensity: light.intensity,
        range: light.range,
        inner_angle_degrees: light.inner_angle_degrees,
        outer_angle_degrees: light.outer_angle_degrees,
    })
}

/// The renderer's highlight of a `Highlight` component.
pub(crate) fn highlight(highlight: &Highlight) -> ferro_render::Highlight {
    ferro_render::Highlight {
        color: highlight.color,
        tint: highlight.tint,
        outline_px: highlight.outline_px,
    }
}

/// The renderer's cell of the engine's decal atlas for a content cell (the same cells).
pub(crate) fn atlas_cell(cell: DecalCell) -> AtlasDecal {
    match cell {
        DecalCell::BulletHole => AtlasDecal::BulletHole,
        DecalCell::Scorch => AtlasDecal::Scorch,
        DecalCell::Dirt => AtlasDecal::Dirt,
        DecalCell::Arrow => AtlasDecal::Arrow,
    }
}

/// The rectangle of the atlas a decal image shows: `[u_min, v_min, u_max, v_max]`.
pub(crate) fn decal_rect(image: &DecalImage) -> [f32; 4] {
    match *image {
        DecalImage::Cell(cell) => atlas_cell(cell).rect(),
        DecalImage::Rect {
            u_min,
            v_min,
            u_max,
            v_max,
        } => [u_min, v_min, u_max, v_max],
    }
}

/// The renderer's fade of a content decal fade (the same fields).
pub(crate) fn decal_fade(fade: &DecalFade) -> ferro_render::DecalFade {
    ferro_render::DecalFade {
        lifetime: fade.lifetime,
        fade_out: fade.fade_out,
        angle_start_degrees: fade.angle_start_degrees,
        angle_end_degrees: fade.angle_end_degrees,
    }
}

/// The renderer's decal of a static `Decal` whose entity is at `transform`: the entity's box
/// scaled by `size`, from the start of the scene (time 0, ADR-0154).
pub(crate) fn decal(decal: &Decal, transform: &Transform) -> DecalDesc {
    DecalDesc {
        transform: transform.matrix() * Mat4::from_scale(Vec3::from_array(decal.size)),
        rect: decal_rect(&decal.image),
        color: decal.color,
        opacity: decal.opacity,
        roughness: decal.roughness,
        normal_strength: decal.normal_strength,
        start_time: 0.0,
        fade: decal_fade(&decal.fade),
    }
}

/// Smallest volume (determinant) of a decal box: below it the box projects nothing and the
/// renderer refuses the whole frame (ADR-0153).
pub(crate) const MIN_DECAL_VOLUME: f32 = 1e-12;

/// Whether the renderer accepts `transform` as the box of a decal: a finite matrix with a
/// finite volume above [`MIN_DECAL_VOLUME`].
pub(crate) fn has_volume(transform: &Mat4) -> bool {
    let volume = transform.determinant();
    transform.is_finite() && volume.is_finite() && volume.abs() > MIN_DECAL_VOLUME
}

/// The renderer's decal of a bullet hole on the surface at `point` facing `normal`, made at
/// scene time `start_time` and turned by `spin_degrees` around the normal (ADR-0155); `None`
/// when the renderer would refuse it: a box without volume ([`has_volume`]: a point that is not
/// finite, a size out of its limits) or a start that is not a finite time.
pub(crate) fn bullet_hole(
    hole: &BulletHole,
    point: Vec3,
    normal: Vec3,
    start_time: f64,
    spin_degrees: f32,
) -> Option<DecalDesc> {
    let desc = DecalDesc {
        rect: decal_rect(&hole.image),
        color: hole.color,
        opacity: hole.opacity,
        roughness: hole.roughness,
        normal_strength: hole.normal_strength,
        start_time,
        fade: decal_fade(&hole.fade),
        ..DecalDesc::on_surface(point, normal, Vec3::splat(hole.size), spin_degrees)
    };
    (has_volume(&desc.transform) && start_time.is_finite()).then_some(desc)
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Quat, Vec3};
    use ferro_render::{DecalDesc, EnvironmentHandle, Light, MaterialDesc, MaterialModel};
    use ferro_scene::{
        Decal, DecalFade, DecalImage, Environment, Highlight, Material, PointLight, SpotLight,
        StyleParams,
    };

    use super::{
        MaterialTextures, camera, decal, decal_fade, hdri, highlight, material_desc, point_light,
        sky, spot_light, sun,
    };

    /// The environment handle of index `index` (handles serialize as plain integers).
    fn map(index: u32) -> EnvironmentHandle {
        serde_json::from_value(serde_json::json!(index)).expect("a handle")
    }

    #[test]
    fn default_content_maps_to_the_renderer_defaults() {
        let desc = material_desc(&Material::default(), MaterialTextures::default());
        assert_eq!(
            desc,
            MaterialDesc::default(),
            "same names and defaults (ADR-0096)"
        );
        let environment = Environment::default();
        assert_eq!(sun(&environment), ferro_render::Sun::default());
        assert_eq!(sky(&environment), ferro_render::Sky::default());
        assert_eq!(
            hdri(&environment, map(3)),
            ferro_render::Environment::new(map(3))
        );
        let camera = camera(&ferro_scene::Camera::default(), Transform::IDENTITY);
        assert_eq!(camera, ferro_render::Camera::default());
        assert_eq!(
            highlight(&Highlight::default()),
            ferro_render::Highlight::default()
        );
        assert_eq!(
            decal_fade(&DecalFade::default()),
            ferro_render::DecalFade::default()
        );
        let whole = DecalImage::Rect {
            u_min: 0.0,
            v_min: 0.0,
            u_max: 1.0,
            v_max: 1.0,
        };
        assert_eq!(
            decal(&Decal::new(whole), &Transform::IDENTITY),
            DecalDesc::default(),
            "the content decal mirrors the renderer's (ADR-0154)"
        );
        let skin = Material {
            receive_decals: false,
            ..Material::default()
        };
        assert!(!material_desc(&skin, MaterialTextures::default()).receive_decals);
        assert_eq!(
            point_light(&PointLight::default(), &Transform::IDENTITY),
            Light::Point(ferro_render::PointLight::default())
        );
        let down = Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
        let Light::Spot(spot) = spot_light(&SpotLight::default(), &down) else {
            panic!("a spot");
        };
        assert!(spot.direction.abs_diff_eq(Vec3::NEG_Y, 1e-6));
        assert_eq!(
            ferro_render::SpotLight {
                direction: Vec3::NEG_Y,
                ..spot
            },
            ferro_render::SpotLight::default(),
            "the renderer's default spot points down"
        );
    }

    #[test]
    fn every_material_field_and_model_is_copied() {
        let material = Material {
            model: ferro_scene::MaterialModel::Unlit,
            albedo_tint: [0.5, 0.25, 0.125],
            normal_strength: 0.6,
            roughness_scale: 0.7,
            metallic_scale: 0.8,
            emissive: [1.0, 2.0, 3.0],
            alpha_cutoff: 0.3,
            opacity: 0.4,
            style: StyleParams {
                rim: 0.15,
                wrap: 0.2,
                specular_clamp: 0.6,
                saturation: 0.9,
            },
            uv_scale: [2.0, 3.0],
            ..Material::default()
        };
        let desc = material_desc(&material, MaterialTextures::default());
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
        assert_eq!((desc.alpha_cutoff, desc.opacity), (0.3, 0.4));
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
        let models = [
            ferro_scene::MaterialModel::StandardPbr,
            ferro_scene::MaterialModel::Unlit,
            ferro_scene::MaterialModel::Foliage,
            ferro_scene::MaterialModel::Transparent,
            ferro_scene::MaterialModel::Emissive,
        ]
        .map(|model| {
            material_desc(
                &Material {
                    model,
                    ..Material::default()
                },
                MaterialTextures::default(),
            )
            .model
        });
        assert_eq!(models, MaterialModel::ALL, "the five models of design §5");
    }

    #[test]
    fn the_environment_skies_are_copied() {
        let environment = Environment {
            hdri_intensity: 0.5,
            hdri_rotation_degrees: 90.0,
            sky: ferro_scene::Sky {
                zenith: [0.1, 0.2, 0.3],
                horizon: [0.4, 0.5, 0.6],
                ground: [0.7, 0.8, 0.9],
                intensity: 2.0,
            },
            ..Environment::default()
        };
        let sky = sky(&environment);
        assert_eq!(
            (sky.zenith, sky.horizon, sky.ground, sky.intensity),
            ([0.1, 0.2, 0.3], [0.4, 0.5, 0.6], [0.7, 0.8, 0.9], 2.0)
        );
        let hdri = hdri(&environment, map(0));
        assert_eq!((hdri.intensity, hdri.rotation_degrees), (0.5, 90.0));
    }

    #[test]
    fn lights_take_position_and_direction_from_the_transform() {
        let transform = Transform {
            translation: Vec3::new(1.0, 3.0, -2.0),
            // Looking straight down.
            rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            scale: Vec3::splat(5.0),
        };
        let Light::Spot(spot) = spot_light(&SpotLight::default(), &transform) else {
            panic!("a spot");
        };
        assert_eq!(spot.position, Vec3::new(1.0, 3.0, -2.0));
        assert!(spot.direction.abs_diff_eq(Vec3::NEG_Y, 1e-6));
        let point = PointLight {
            range: 4.0,
            ..PointLight::default()
        };
        let Light::Point(lamp) = point_light(&point, &transform) else {
            panic!("a point light");
        };
        assert_eq!((lamp.position, lamp.range), (transform.translation, 4.0));
    }
}

#[cfg(test)]
mod decal_tests {
    use ferro_core::Transform;
    use ferro_core::math::{Mat4, Quat, Vec3};
    use ferro_render::DecalDesc;
    use ferro_render::decals::AtlasDecal;
    use ferro_scene::{BulletHole, Decal, DecalCell, DecalImage};

    use super::{atlas_cell, bullet_hole, decal, decal_rect, has_volume};

    #[test]
    fn cells_are_the_engine_atlas_cells() {
        let cells = DecalCell::ALL.map(atlas_cell);
        assert_eq!(cells, AtlasDecal::ALL, "same cells in the same order");
        assert_eq!(
            decal_rect(&DecalImage::Cell(DecalCell::Arrow)),
            AtlasDecal::Arrow.rect()
        );
        let rect = DecalImage::Rect {
            u_min: 0.1,
            v_min: 0.2,
            u_max: 0.3,
            v_max: 0.4,
        };
        assert_eq!(decal_rect(&rect), [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn a_decal_box_is_the_entity_scaled_by_its_size() {
        let on_wall = Transform {
            translation: Vec3::new(1.0, 1.5, -2.0),
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            scale: Vec3::ONE,
        };
        let sign = Decal {
            size: [0.5, 0.2, 0.8],
            roughness: Some(0.4),
            ..Decal::new(DecalImage::Cell(DecalCell::Arrow))
        };
        let desc = decal(&sign, &on_wall);
        let expected = on_wall.matrix() * Mat4::from_scale(Vec3::new(0.5, 0.2, 0.8));
        assert!(desc.transform.abs_diff_eq(expected, 1e-6));
        let facing = desc.transform.transform_vector3(Vec3::Y).normalize();
        assert!(facing.abs_diff_eq(Vec3::Z, 1e-6), "pitch 90: faces +Z");
        let down = desc.transform.transform_vector3(Vec3::Z).normalize();
        assert!(down.abs_diff_eq(Vec3::NEG_Y, 1e-6), "upright: v runs down");
        assert_eq!((desc.roughness, desc.start_time), (Some(0.4), 0.0));
        assert_eq!(desc.rect, AtlasDecal::Arrow.rect());
    }

    #[test]
    fn a_bullet_hole_sits_on_the_surface_at_its_time() {
        let hole = BulletHole {
            roughness: Some(0.95),
            ..BulletHole::default()
        };
        let point = Vec3::new(0.0, 1.0, -5.0);
        let desc = bullet_hole(&hole, point, Vec3::Z, 2.5, 30.0).expect("a hole");
        let placed = DecalDesc::on_surface(point, Vec3::Z, Vec3::splat(0.07), 30.0);
        assert_eq!(desc.transform, placed.transform);
        assert_eq!(desc.rect, AtlasDecal::BulletHole.rect());
        assert_eq!((desc.start_time, desc.roughness), (2.5, Some(0.95)));
        assert_eq!(desc.opacity_at(2.4), 0.0, "before the round arrives");
        assert_eq!(desc.opacity_at(2.5), 1.0);
    }

    #[test]
    fn a_bullet_hole_the_renderer_would_refuse_is_not_made() {
        let point = Vec3::new(0.0, 1.0, -5.0);
        let sized = |size: f32| BulletHole {
            size,
            ..BulletHole::default()
        };
        // 1 mm, the smallest size of the limits: a volume of 1e-9, drawn.
        let smallest = bullet_hole(&sized(0.001), point, Vec3::Z, 2.5, 0.0).expect("a hole");
        assert!(has_volume(&smallest.transform));
        // 0.1 mm has a volume of 1e-12 (rounded below it): the renderer would refuse it.
        assert_eq!(bullet_hole(&sized(1e-4), point, Vec3::Z, 2.5, 0.0), None);
        assert_eq!(bullet_hole(&sized(1e13), point, Vec3::Z, 2.5, 0.0), None);
        let hole = BulletHole::default();
        assert_eq!(bullet_hole(&hole, point, Vec3::Z, f64::INFINITY, 0.0), None);
        assert_eq!(bullet_hole(&hole, Vec3::NAN, Vec3::Z, 2.5, 0.0), None);
        assert!(!has_volume(&Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0))));
        assert!(has_volume(&Mat4::IDENTITY));
    }
}
