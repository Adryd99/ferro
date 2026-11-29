//! Material files, `materials/*.ron` (design §5, ADR-0096): the fields and defaults of the
//! renderer's `MaterialDesc`, with asset paths instead of texture handles.

use ferro_core::AssetPath;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Shader model of a material (design §5).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
pub enum MaterialModel {
    /// Metallic/roughness PBR with the style parameters.
    #[default]
    StandardPbr,
    /// Albedo plus emission, no lighting.
    Unlit,
    /// Alpha-tested, double-sided (leaves, grass).
    Foliage,
    /// Alpha-blended.
    Transparent,
    /// Mostly emitted light (screens, lamps).
    Emissive,
}

/// Per-material stylization (design §2, §6). The defaults leave the PBR result unchanged,
/// except that very glossy highlights are capped by `specular_clamp`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StyleParams {
    /// Strength of the rim light that outlines silhouettes (0 = none).
    pub rim: f32,
    /// Wrap lighting: how far sunlight wraps past the terminator, 0..1 (0 = plain Lambert).
    pub wrap: f32,
    /// Upper bound of the sun's specular highlight, as a multiple of the sun's irradiance.
    pub specular_clamp: f32,
    /// Albedo saturation multiplier (1 = unchanged, 0 = gray).
    pub saturation: f32,
}

impl Default for StyleParams {
    fn default() -> Self {
        Self {
            rim: 0.0,
            wrap: 0.0,
            specular_clamp: 1.0,
            saturation: 1.0,
        }
    }
}

/// A material file: `Material(model: StandardPbr, albedo: "textures/a.ktx2", ...)`. Every
/// field is optional; colors are linear RGB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Material {
    /// Shader model.
    pub model: MaterialModel,
    /// Albedo texture (sRGB); white if absent.
    pub albedo: Option<AssetPath>,
    /// Multiplies the albedo texture.
    pub albedo_tint: [f32; 3],
    /// Tangent-space normal map (linear, green up); flat if absent.
    pub normal: Option<AssetPath>,
    /// Scales the normal map's X and Y (0 = flat).
    pub normal_strength: f32,
    /// Occlusion (R), roughness (G), metallic (B) texture (linear); white if absent.
    pub orm: Option<AssetPath>,
    /// Multiplies the roughness channel.
    pub roughness_scale: f32,
    /// Multiplies the metallic channel (metal only where needed: default 0).
    pub metallic_scale: f32,
    /// Emitted radiance, added after lighting.
    pub emissive: [f32; 3],
    /// `Foliage`: fragments whose albedo alpha is below this value are discarded (0 to 1).
    pub alpha_cutoff: f32,
    /// `Transparent`: multiplies the albedo alpha (0 invisible, 1 as the texture).
    pub opacity: f32,
    /// Whether decals (bullet holes, dirt, signage) show on the surface: off for characters
    /// (ADR-0153); only opaque lit models (`StandardPbr`, `Foliage`) receive them.
    pub receive_decals: bool,
    /// Stylization parameters.
    pub style: StyleParams,
    /// Texture coordinate scale (tiling).
    pub uv_scale: [f32; 2],
}

impl Default for Material {
    fn default() -> Self {
        Self {
            model: MaterialModel::StandardPbr,
            albedo: None,
            albedo_tint: [1.0; 3],
            normal: None,
            normal_strength: 1.0,
            orm: None,
            roughness_scale: 1.0,
            metallic_scale: 0.0,
            emissive: [0.0; 3],
            alpha_cutoff: 0.5,
            opacity: 1.0,
            receive_decals: true,
            style: StyleParams::default(),
            uv_scale: [1.0; 2],
        }
    }
}

/// A material field outside its valid range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialIssue {
    /// Field path in the material file (`style.wrap`).
    pub field: &'static str,
    /// What a valid value looks like.
    pub expected: &'static str,
    /// The value found.
    pub found: String,
}

impl Material {
    /// Every field outside its valid range, in field order: the same limits as the renderer's
    /// `MaterialDesc::validate` (finite and non-negative values; `alpha_cutoff`, `opacity` and
    /// `style.wrap` between 0 and 1; finite non-zero `uv_scale`).
    pub fn issues(&self) -> Vec<MaterialIssue> {
        let non_negative = "finite values >= 0";
        let unit = |value: f32| (0.0..=1.0).contains(&value);
        let between = "a value between 0 and 1";
        let mut issues = Vec::new();
        let mut check = |field: &'static str, values: &[f32], valid: fn(f32) -> bool, expected| {
            if !values.iter().all(|&value| valid(value)) {
                let found = match values {
                    [single] => single.to_string(),
                    many => format!("{many:?}"),
                };
                issues.push(MaterialIssue {
                    field,
                    expected,
                    found,
                });
            }
        };
        let positive = |value: f32| value.is_finite() && value >= 0.0;
        check("albedo_tint", &self.albedo_tint, positive, non_negative);
        check(
            "normal_strength",
            &[self.normal_strength],
            positive,
            non_negative,
        );
        check(
            "roughness_scale",
            &[self.roughness_scale],
            positive,
            non_negative,
        );
        check(
            "metallic_scale",
            &[self.metallic_scale],
            positive,
            non_negative,
        );
        check("emissive", &self.emissive, positive, non_negative);
        check("alpha_cutoff", &[self.alpha_cutoff], unit, between);
        check("opacity", &[self.opacity], unit, between);
        check("style.rim", &[self.style.rim], positive, non_negative);
        check("style.wrap", &[self.style.wrap], unit, between);
        check(
            "style.specular_clamp",
            &[self.style.specular_clamp],
            positive,
            non_negative,
        );
        check(
            "style.saturation",
            &[self.style.saturation],
            positive,
            non_negative,
        );
        check(
            "uv_scale",
            &self.uv_scale,
            |value| value.is_finite() && value != 0.0,
            "finite, non-zero values",
        );
        issues
    }

    /// The textures the material uses, with their field names.
    pub fn textures(&self) -> Vec<(&'static str, &AssetPath)> {
        [
            ("albedo", &self.albedo),
            ("normal", &self.normal),
            ("orm", &self.orm),
        ]
        .into_iter()
        .filter_map(|(field, texture)| Some((field, texture.as_ref()?)))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::{Material, MaterialIssue, MaterialModel, StyleParams};

    /// The material of design §5, as written there.
    const CONCRETE: &str = r#"// materials/concrete_wall.ron
Material(
    model: StandardPbr,
    albedo: "textures/concrete_a_albedo.ktx2", albedo_tint: (0.92, 0.9, 0.86),
    normal: "textures/concrete_a_normal.ktx2", normal_strength: 0.6,
    orm: "textures/concrete_a_orm.ktx2",   // occlusion, roughness, metallic
    roughness_scale: 1.0, metallic_scale: 0.0,
    style: StyleParams(rim: 0.15, wrap: 0.2, specular_clamp: 0.6, saturation: 0.9),
    uv_scale: (2.0, 2.0),
)
"#;

    #[test]
    fn the_design_material_parses_as_written() {
        let material: Material = RonSlice::document("materials/concrete_wall.ron", CONCRETE)
            .parse()
            .expect("valid");
        assert_eq!(material.model, MaterialModel::StandardPbr);
        assert_eq!(material.albedo_tint, [0.92, 0.9, 0.86]);
        assert_eq!(material.normal_strength, 0.6);
        assert_eq!(material.emissive, [0.0; 3], "default");
        assert_eq!(
            material.style,
            StyleParams {
                rim: 0.15,
                wrap: 0.2,
                specular_clamp: 0.6,
                saturation: 0.9
            }
        );
        assert_eq!(material.uv_scale, [2.0, 2.0]);
        assert!(material.issues().is_empty());
        let textures: Vec<String> = material
            .textures()
            .iter()
            .map(|(field, path)| format!("{field}={path}"))
            .collect();
        assert_eq!(
            textures,
            [
                "albedo=textures/concrete_a_albedo.ktx2",
                "normal=textures/concrete_a_normal.ktx2",
                "orm=textures/concrete_a_orm.ktx2"
            ]
        );
    }

    #[test]
    fn defaults_mirror_the_renderer_material() {
        // Same values as `ferro_render::MaterialDesc::default()` (ADR-0096).
        let material = Material::default();
        assert_eq!(material.albedo_tint, [1.0; 3]);
        assert_eq!(material.normal_strength, 1.0);
        assert_eq!(material.roughness_scale, 1.0);
        assert_eq!(material.metallic_scale, 0.0);
        assert_eq!(material.uv_scale, [1.0; 2]);
        assert_eq!(material.alpha_cutoff, 0.5);
        assert_eq!(material.opacity, 1.0);
        assert!(material.receive_decals);
        assert_eq!(material.style.specular_clamp, 1.0);
        assert_eq!(material.style.saturation, 1.0);
        let parsed: Material = RonSlice::document("m.ron", "Material()")
            .parse()
            .expect("ok");
        assert_eq!(parsed, material);
        let unlit: Material = RonSlice::document("m.ron", "(model: Emissive)")
            .parse()
            .expect("ok");
        assert_eq!(unlit.model, MaterialModel::Emissive);
        let leaves: Material =
            RonSlice::document("m.ron", "Material(model: Foliage, alpha_cutoff: 0.3)")
                .parse()
                .expect("ok");
        assert_eq!((leaves.alpha_cutoff, leaves.opacity), (0.3, 1.0));
        let glass: Material = RonSlice::document("m.ron", "(model: Transparent, opacity: 0.25)")
            .parse()
            .expect("ok");
        assert_eq!((glass.alpha_cutoff, glass.opacity), (0.5, 0.25));
        let skin: Material = RonSlice::document("m.ron", "Material(receive_decals: false)")
            .parse()
            .expect("ok");
        assert!(!skin.receive_decals);
    }

    #[test]
    fn out_of_range_fields_are_listed() {
        let material = Material {
            metallic_scale: -0.5,
            alpha_cutoff: 1.5,
            opacity: f32::NAN,
            uv_scale: [1.0, 0.0],
            style: StyleParams {
                wrap: 1.5,
                ..StyleParams::default()
            },
            ..Material::default()
        };
        let issues = material.issues();
        let fields: Vec<&str> = issues.iter().map(|issue| issue.field).collect();
        assert_eq!(
            fields,
            [
                "metallic_scale",
                "alpha_cutoff",
                "opacity",
                "style.wrap",
                "uv_scale"
            ]
        );
        assert_eq!(
            issues[3],
            MaterialIssue {
                field: "style.wrap",
                expected: "a value between 0 and 1",
                found: "1.5".to_owned()
            }
        );
        assert_eq!(issues[1].found, "1.5");
        assert_eq!(issues[2].found, "NaN");
        let edges = Material {
            alpha_cutoff: 0.0,
            opacity: 1.0,
            ..Material::default()
        };
        assert!(edges.issues().is_empty(), "0 and 1 are valid");
    }

    #[test]
    fn typos_are_errors_with_suggestions() {
        let err = RonSlice::document("m.ron", "Material(albedo_tnt: (1, 1, 1))")
            .parse::<Material>()
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("albedo_tnt"));
        assert!(
            err.message.contains("did you mean `albedo_tint`?"),
            "{}",
            err.message
        );
    }
}
