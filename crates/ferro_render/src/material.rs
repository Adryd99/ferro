//! Materials: the runtime form of the design §5 material (ADR-0020) and its GPU uniform.

use bytemuck::{Pod, Zeroable};
use ferro_assets::TextureFormat;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::handle::TextureHandle;
use crate::texture::TextureInfo;

/// Shader model of a material (design §5; ADR-0025, ADR-0101). The names are a contract: the
/// content material of `ferro_scene` uses the same ones.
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
    /// Cook-Torrance GGX metallic/roughness lit by the sun (with shadows), the local lights and
    /// the indirect light (ADR-0102), with the style parameters (ADR-0025).
    #[default]
    StandardPbr,
    /// Albedo plus emission, no lighting.
    Unlit,
    /// `StandardPbr` with an alpha test (`alpha_cutoff`) and no back-face culling: leaves,
    /// grass, fences.
    Foliage,
    /// `StandardPbr` blended over the scene with `opacity`, sorted back to front; casts no
    /// shadow.
    Transparent,
    /// A light-emitting surface: albedo times `emissive` (HDR), not lit; feeds the bloom.
    Emissive,
}

impl MaterialModel {
    /// Every model, in shader order.
    pub const ALL: [Self; 5] = [
        Self::StandardPbr,
        Self::Unlit,
        Self::Foliage,
        Self::Transparent,
        Self::Emissive,
    ];

    /// Value of the WGSL constant `MATERIAL_MODEL_*`.
    pub(crate) fn shader_value(self) -> u32 {
        match self {
            Self::StandardPbr => 0,
            Self::Unlit => 1,
            Self::Foliage => 2,
            Self::Transparent => 3,
            Self::Emissive => 4,
        }
    }

    /// Drawn in the transparent pass, blended and sorted (ADR-0101).
    pub(crate) fn is_transparent(self) -> bool {
        self == Self::Transparent
    }

    /// Discards fragments below the alpha cutoff and draws both faces (ADR-0101).
    pub(crate) fn is_alpha_tested(self) -> bool {
        self == Self::Foliage
    }
}

/// Per-material stylization (design §2, §6; formulas in ADR-0025). The defaults leave the PBR
/// result unchanged, except that very glossy highlights are capped by `specular_clamp`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StyleParams {
    /// Strength of the rim light that outlines silhouettes, lit or shadowed (0 = none).
    pub rim: f32,
    /// Wrap lighting: how far sunlight wraps past the terminator, 0..1 (0 = plain Lambert).
    pub wrap: f32,
    /// Upper bound of the sun's specular highlight, as a multiple of the sun's irradiance
    /// (1 keeps rough and medium dielectrics unchanged and tames glossy metals).
    pub specular_clamp: f32,
    /// Albedo saturation multiplier (1 = unchanged, 0 = gray, above 1 = more saturated).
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

/// A material ready for [`crate::Renderer::add_material`]: the fields of the design §5
/// material, with texture handles instead of asset paths. Colors are linear RGB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialDesc {
    /// Shader model.
    pub model: MaterialModel,
    /// Albedo texture (sRGB format); white if absent.
    pub albedo: Option<TextureHandle>,
    /// Multiplies the albedo texture.
    pub albedo_tint: [f32; 3],
    /// Tangent-space normal map (linear format, green up); flat if absent.
    pub normal: Option<TextureHandle>,
    /// Scales the normal map's X and Y (0 = flat).
    pub normal_strength: f32,
    /// Occlusion (R), roughness (G), metallic (B) texture (linear format); white if absent.
    pub orm: Option<TextureHandle>,
    /// Multiplies the roughness channel.
    pub roughness_scale: f32,
    /// Multiplies the metallic channel (metal only where needed: default 0).
    pub metallic_scale: f32,
    /// Texture coordinate scale (tiling).
    pub uv_scale: [f32; 2],
    /// Emitted radiance added after lighting; for `Emissive` the per-channel multiplier of the
    /// albedo (HDR).
    pub emissive: [f32; 3],
    /// `Foliage`: fragments whose albedo alpha is below this value are discarded (0 to 1).
    pub alpha_cutoff: f32,
    /// `Transparent`: multiplies the albedo alpha (0 invisible, 1 as the texture).
    pub opacity: f32,
    /// Stylization parameters.
    pub style: StyleParams,
    /// Whether projected decals show on the material (ADR-0153). Only the lit opaque models
    /// (`StandardPbr`, `Foliage`) receive them; characters, the highlighted enemies among them,
    /// turn it off.
    pub receive_decals: bool,
}

impl Default for MaterialDesc {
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
            uv_scale: [1.0; 2],
            emissive: [0.0; 3],
            alpha_cutoff: 0.5,
            opacity: 1.0,
            style: StyleParams::default(),
            receive_decals: true,
        }
    }
}

impl MaterialDesc {
    /// An untextured material of linear color `albedo_tint`.
    pub fn solid(model: MaterialModel, albedo_tint: [f32; 3]) -> Self {
        Self {
            model,
            albedo_tint,
            ..Self::default()
        }
    }

    /// Whether the opaque pass applies decals to the material: `receive_decals` on a lit opaque
    /// model (ADR-0153).
    pub fn receives_decals(&self) -> bool {
        self.receive_decals
            && matches!(
                self.model,
                MaterialModel::StandardPbr | MaterialModel::Foliage
            )
    }

    /// Checks every numeric field (texture formats are checked when the material is created).
    pub fn validate(&self) -> Result<(), MaterialError> {
        let non_negative = "a finite value >= 0";
        for (field, values) in [
            ("albedo_tint", &self.albedo_tint[..]),
            ("emissive", &self.emissive[..]),
            ("normal_strength", &[self.normal_strength][..]),
            ("roughness_scale", &[self.roughness_scale][..]),
            ("metallic_scale", &[self.metallic_scale][..]),
            ("style.rim", &[self.style.rim][..]),
            ("style.specular_clamp", &[self.style.specular_clamp][..]),
            ("style.saturation", &[self.style.saturation][..]),
        ] {
            if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
                return Err(MaterialError::new(
                    field,
                    non_negative,
                    format!("{values:?}"),
                ));
            }
        }
        for (field, value) in [
            ("style.wrap", self.style.wrap),
            ("alpha_cutoff", self.alpha_cutoff),
            ("opacity", self.opacity),
        ] {
            if !(0.0..=1.0).contains(&value) {
                return Err(MaterialError::new(
                    field,
                    "a value between 0 and 1",
                    value.to_string(),
                ));
            }
        }
        if self.uv_scale.iter().any(|v| !v.is_finite() || *v == 0.0) {
            return Err(MaterialError::new(
                "uv_scale",
                "finite, non-zero values",
                format!("{:?}", self.uv_scale),
            ));
        }
        Ok(())
    }
}

/// A material field outside its valid range, or a texture of the wrong kind in a slot.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("field `{field}`: expected {expected}, found {found}")]
pub struct MaterialError {
    /// Field name, as in the material file.
    pub field: &'static str,
    /// What a valid value looks like.
    pub expected: String,
    /// What was found.
    pub found: String,
}

impl MaterialError {
    pub(crate) fn new(
        field: &'static str,
        expected: impl Into<String>,
        found: impl Into<String>,
    ) -> Self {
        Self {
            field,
            expected: expected.into(),
            found: found.into(),
        }
    }
}

/// A texture slot of a material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextureSlot {
    Albedo,
    Normal,
    Orm,
}

impl TextureSlot {
    /// Name of the slot's field in [`MaterialDesc`].
    pub(crate) fn field(self) -> &'static str {
        match self {
            Self::Albedo => "albedo",
            Self::Normal => "normal",
            Self::Orm => "orm",
        }
    }

    /// Formats the slot accepts: color must be sRGB, data must be linear (ADR-0021).
    fn formats(self) -> &'static [TextureFormat] {
        match self {
            Self::Albedo => &[
                TextureFormat::Rgba8UnormSrgb,
                TextureFormat::Bc7RgbaUnormSrgb,
            ],
            Self::Normal => &[
                TextureFormat::Rgba8Unorm,
                TextureFormat::Bc5RgUnorm,
                TextureFormat::Bc7RgbaUnorm,
            ],
            Self::Orm => &[TextureFormat::Rgba8Unorm, TextureFormat::Bc7RgbaUnorm],
        }
    }

    /// Fails if `texture` cannot be used in this slot.
    pub(crate) fn check(self, texture: &TextureInfo) -> Result<(), MaterialError> {
        let formats = self.formats();
        if texture.cube || texture.layers != 1 || !formats.contains(&texture.format) {
            let names: Vec<String> = formats.iter().map(|f| format!("{f:?}")).collect();
            let shape = match (texture.cube, texture.layers) {
                (true, _) => "cube map".to_owned(),
                (false, 1) => "1 layer".to_owned(),
                (false, layers) => format!("{layers} layers"),
            };
            return Err(MaterialError::new(
                self.field(),
                format!("a 2D texture in {}", names.join(" or ")),
                format!("`{}`: {:?}, {shape}", texture.label, texture.format),
            ));
        }
        Ok(())
    }
}

/// GPU mirror of the WGSL `Material` struct (96 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct MaterialUniform {
    albedo_tint: [f32; 4],
    emissive: [f32; 4],
    uv_normal: [f32; 4],
    surface: [f32; 4],
    style: [f32; 4],
    flags: [u32; 4],
}

impl MaterialUniform {
    pub(crate) fn new(desc: &MaterialDesc) -> Self {
        let [r, g, b] = desc.albedo_tint;
        let [er, eg, eb] = desc.emissive;
        let style = desc.style;
        Self {
            albedo_tint: [r, g, b, desc.opacity],
            emissive: [er, eg, eb, 0.0],
            uv_normal: [
                desc.uv_scale[0],
                desc.uv_scale[1],
                desc.normal_strength,
                0.0,
            ],
            surface: [
                desc.roughness_scale,
                desc.metallic_scale,
                desc.alpha_cutoff,
                0.0,
            ],
            style: [
                style.rim,
                style.wrap,
                style.specular_clamp,
                style.saturation,
            ],
            flags: [
                desc.model.shader_value(),
                u32::from(desc.normal.is_some()),
                u32::from(desc.receives_decals()),
                0,
            ],
        }
    }
}

#[cfg(test)]
impl MaterialUniform {
    /// Every field with its byte offset, in declaration order: the layout test compares them
    /// with the members of the WGSL `Material` struct (ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("albedo_tint", offset_of!(Self, albedo_tint)),
            ("emissive", offset_of!(Self, emissive)),
            ("uv_normal", offset_of!(Self, uv_normal)),
            ("surface", offset_of!(Self, surface)),
            ("style", offset_of!(Self, style)),
            ("flags", offset_of!(Self, flags)),
        ]
    }
}

/// A material on the GPU (the bind group keeps its uniform buffer alive).
#[derive(Debug)]
pub(crate) struct GpuMaterial {
    pub label: String,
    pub desc: MaterialDesc,
    pub bind_group: wgpu::BindGroup,
}

impl GpuMaterial {
    /// Creates the uniform buffer and the group-1 bind group of `desc`; `textures` are the
    /// albedo, normal and ORM views, already checked against their slots.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        label: &str,
        desc: &MaterialDesc,
        textures: [&wgpu::TextureView; 3],
    ) -> Self {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size_of::<MaterialUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&MaterialUniform::new(desc)));
        let [albedo, normal, orm] = textures;
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(albedo),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normal),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(orm),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Self {
            label: label.to_owned(),
            desc: desc.clone(),
            bind_group,
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::TextureFormat;

    use super::{
        MaterialDesc, MaterialError, MaterialModel, MaterialUniform, StyleParams, TextureSlot,
    };
    use crate::handle::TextureHandle;
    use crate::texture::TextureInfo;

    #[test]
    fn defaults_are_neutral_and_valid() {
        let desc = MaterialDesc::default();
        assert_eq!(desc.validate(), Ok(()));
        assert_eq!(desc.model, MaterialModel::StandardPbr);
        assert_eq!(desc.metallic_scale, 0.0);
        assert_eq!(StyleParams::default().saturation, 1.0);
    }

    #[test]
    fn invalid_fields_are_named() {
        let mut desc = MaterialDesc::solid(MaterialModel::Unlit, [1.0, f32::NAN, 0.0]);
        assert_eq!(
            desc.validate().map_err(|e| e.field),
            Err("albedo_tint"),
            "NaN tint"
        );
        desc.albedo_tint = [1.0; 3];
        desc.style.wrap = 1.5;
        let err = desc.validate().expect_err("wrap out of range");
        assert_eq!(
            err,
            MaterialError {
                field: "style.wrap",
                expected: "a value between 0 and 1".to_owned(),
                found: "1.5".to_owned(),
            }
        );
        desc.style.wrap = 0.2;
        desc.uv_scale = [2.0, 0.0];
        assert_eq!(desc.validate().map_err(|e| e.field), Err("uv_scale"));
        desc.uv_scale = [-1.0, 1.0];
        desc.metallic_scale = -0.1;
        assert_eq!(desc.validate().map_err(|e| e.field), Err("metallic_scale"));
    }

    fn texture(format: TextureFormat, layers: u32, cube: bool) -> TextureInfo {
        TextureInfo {
            label: "textures/a.ktx2".to_owned(),
            format,
            layers,
            cube,
        }
    }

    #[test]
    fn slots_accept_only_matching_formats() {
        let albedo = texture(TextureFormat::Bc7RgbaUnormSrgb, 1, false);
        assert_eq!(TextureSlot::Albedo.check(&albedo), Ok(()));
        assert_eq!(
            TextureSlot::Orm.check(&albedo).map_err(|e| e.field),
            Err("orm")
        );
        let normal = texture(TextureFormat::Bc5RgUnorm, 1, false);
        assert_eq!(TextureSlot::Normal.check(&normal), Ok(()));
        let err = TextureSlot::Albedo
            .check(&normal)
            .expect_err("linear albedo");
        assert_eq!(
            err.to_string(),
            "field `albedo`: expected a 2D texture in Rgba8UnormSrgb or Bc7RgbaUnormSrgb, \
             found `textures/a.ktx2`: Bc5RgUnorm, 1 layer"
        );
        let cube = texture(TextureFormat::Rgba8UnormSrgb, 6, true);
        assert!(TextureSlot::Albedo.check(&cube).is_err());
        let hdr = texture(TextureFormat::Rgba16Float, 1, false);
        assert!(TextureSlot::Normal.check(&hdr).is_err());
    }

    #[test]
    fn uniform_packs_every_field() {
        let desc = MaterialDesc {
            model: MaterialModel::Unlit,
            albedo_tint: [0.1, 0.2, 0.3],
            normal: Some(TextureHandle::new(0)),
            normal_strength: 0.6,
            roughness_scale: 0.8,
            metallic_scale: 0.4,
            uv_scale: [2.0, 3.0],
            emissive: [4.0, 5.0, 6.0],
            style: StyleParams {
                rim: 0.15,
                wrap: 0.2,
                specular_clamp: 0.6,
                saturation: 0.9,
            },
            ..MaterialDesc::default()
        };
        let uniform = MaterialUniform::new(&desc);
        assert_eq!(size_of::<MaterialUniform>(), 96);
        assert_eq!(uniform.albedo_tint, [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(uniform.emissive, [4.0, 5.0, 6.0, 0.0]);
        assert_eq!(uniform.uv_normal, [2.0, 3.0, 0.6, 0.0]);
        assert_eq!(uniform.surface, [0.8, 0.4, 0.5, 0.0]);
        assert_eq!(uniform.style, [0.15, 0.2, 0.6, 0.9]);
        assert_eq!(uniform.flags, [1, 1, 0, 0]);
        let glass = MaterialUniform::new(&MaterialDesc {
            model: MaterialModel::Transparent,
            opacity: 0.25,
            alpha_cutoff: 0.1,
            ..MaterialDesc::default()
        });
        assert_eq!(glass.albedo_tint[3], 0.25, "opacity");
        assert_eq!(glass.surface[2], 0.1, "alpha cutoff");
        assert_eq!(glass.flags[0], 3);
    }

    #[test]
    fn only_lit_opaque_materials_receive_decals() {
        let receives = |model, receive_decals| {
            let desc = MaterialDesc {
                receive_decals,
                ..MaterialDesc::solid(model, [0.5; 3])
            };
            (desc.receives_decals(), MaterialUniform::new(&desc).flags[2])
        };
        assert_eq!(receives(MaterialModel::StandardPbr, true), (true, 1));
        assert_eq!(receives(MaterialModel::Foliage, true), (true, 1));
        assert_eq!(
            receives(MaterialModel::StandardPbr, false),
            (false, 0),
            "a character"
        );
        for model in [
            MaterialModel::Unlit,
            MaterialModel::Transparent,
            MaterialModel::Emissive,
        ] {
            assert_eq!(receives(model, true), (false, 0), "{model:?}");
        }
        assert!(MaterialDesc::default().receive_decals, "on by default");
        let parsed: MaterialDesc =
            serde_json::from_str(r#"{"receive_decals":false}"#).expect("parse");
        assert!(!parsed.receive_decals);
    }

    #[test]
    fn models_have_distinct_shader_values_and_passes() {
        for (index, model) in MaterialModel::ALL.into_iter().enumerate() {
            assert_eq!(model.shader_value() as usize, index, "{model:?}");
        }
        let transparent: Vec<_> = MaterialModel::ALL
            .into_iter()
            .filter(|m| m.is_transparent())
            .collect();
        assert_eq!(transparent, [MaterialModel::Transparent]);
        assert!(MaterialModel::Foliage.is_alpha_tested());
        assert!(!MaterialModel::StandardPbr.is_alpha_tested());
    }

    #[test]
    fn alpha_fields_are_checked() {
        let mut desc = MaterialDesc::solid(MaterialModel::Foliage, [0.3, 0.6, 0.2]);
        assert_eq!(desc.validate(), Ok(()));
        desc.alpha_cutoff = 1.5;
        assert_eq!(desc.validate().map_err(|e| e.field), Err("alpha_cutoff"));
        desc.alpha_cutoff = 0.4;
        desc.opacity = -0.2;
        let err = desc.validate().expect_err("negative opacity");
        assert_eq!(
            err.to_string(),
            "field `opacity`: expected a value between 0 and 1, found -0.2"
        );
        let parsed: MaterialDesc =
            serde_json::from_str(r#"{"model":"Transparent","opacity":0.3}"#).expect("parse");
        assert_eq!(parsed.model, MaterialModel::Transparent);
        assert_eq!((parsed.opacity, parsed.alpha_cutoff), (0.3, 0.5));
    }

    #[test]
    fn material_round_trips_through_json() {
        let desc = MaterialDesc {
            albedo: Some(TextureHandle::new(3)),
            ..MaterialDesc::solid(MaterialModel::Unlit, [0.5, 0.5, 0.5])
        };
        let json = serde_json::to_string(&desc).expect("json");
        assert!(json.contains("\"albedo\":3"), "{json}");
        let back: MaterialDesc = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, desc);
        let partial: MaterialDesc =
            serde_json::from_str(r#"{"model":"Unlit","albedo_tint":[1,0,0]}"#).expect("partial");
        assert_eq!(partial.roughness_scale, 1.0);
        assert!(serde_json::from_str::<MaterialDesc>(r#"{"albdo":1}"#).is_err());
    }
}
