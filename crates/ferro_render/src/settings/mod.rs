//! Per-frame render options: debug view, tonemapper and exposure (ADR-0024), sun shadows
//! (ADR-0029), indirect light (ADR-0102), ambient occlusion (ADR-0103) and the post chain
//! (ADR-0104). The look part of them comes from the style file (ADR-0105).

mod effects;
mod shadows;

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use effects::{BloomSettings, SsaoSettings};
pub(crate) use shadows::MAX_CASCADES;
pub use shadows::ShadowSettings;

use crate::error::RenderError;
use crate::handle::LutHandle;

/// What a frame shows: the final image, the lighting alone, one surface channel or a renderer
/// diagnostic (design §6). Surface and diagnostic views store raw values in the 8-bit output
/// (ADR-0021).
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
#[serde(rename_all = "snake_case")]
pub enum DebugView {
    /// The shaded, tonemapped image.
    #[default]
    Final,
    /// Albedo (texture times tint, style saturation applied), sRGB-encoded like a color.
    Albedo,
    /// World-space shading normal `n` as `(n * 0.5 + 0.5) * 255`.
    Normals,
    /// Roughness as a linear gray value.
    Roughness,
    /// Metallic as a linear gray value.
    Metallic,
    /// Light only: the shading of a white albedo, exposed and tonemapped like the final image.
    Lighting,
    /// Shadow cascade of every surface (0 red, 1 green, 2 blue, 3 yellow, none gray), darker
    /// where the sun is shadowed (ADR-0029).
    ShadowCascades,
    /// Local lights in the cluster of every surface, as a heat ramp (ADR-0100).
    LightClusters,
    /// Fragments that passed the depth test per pixel in the opaque and transparent passes, as
    /// a heat ramp (ADR-0101).
    Overdraw,
    /// Triangle edges over gray surfaces, hidden lines removed (ADR-0101).
    Wireframe,
    /// The occlusion of the indirect light (material occlusion times SSAO) as a linear gray
    /// value (ADR-0103).
    Ao,
    /// The diffuse indirect light of a white surface, from the light probes or the environment,
    /// exposed and tonemapped like `lighting` (ADR-0102).
    Probes,
}

impl DebugView {
    /// Every view, in shader order.
    pub const ALL: [Self; 12] = [
        Self::Final,
        Self::Albedo,
        Self::Normals,
        Self::Roughness,
        Self::Metallic,
        Self::Lighting,
        Self::ShadowCascades,
        Self::LightClusters,
        Self::Overdraw,
        Self::Wireframe,
        Self::Ao,
        Self::Probes,
    ];

    /// Name used by the CLI and in JSON (`final`, `albedo`, ...).
    pub fn name(self) -> &'static str {
        match self {
            Self::Final => "final",
            Self::Albedo => "albedo",
            Self::Normals => "normals",
            Self::Roughness => "roughness",
            Self::Metallic => "metallic",
            Self::Lighting => "lighting",
            Self::ShadowCascades => "shadow_cascades",
            Self::LightClusters => "light_clusters",
            Self::Overdraw => "overdraw",
            Self::Wireframe => "wireframe",
            Self::Ao => "ao",
            Self::Probes => "probes",
        }
    }

    /// Value of the WGSL constant `DEBUG_VIEW_*`.
    pub(crate) fn shader_value(self) -> u32 {
        match self {
            Self::Final => 0,
            Self::Albedo => 1,
            Self::Normals => 2,
            Self::Roughness => 3,
            Self::Metallic => 4,
            Self::Lighting => 5,
            Self::ShadowCascades => 6,
            Self::LightClusters => 7,
            Self::Overdraw => 8,
            Self::Wireframe => 9,
            Self::Ao => 10,
            Self::Probes => 11,
        }
    }

    /// Whether the view shows the screen-space ambient occlusion (ADR-0103).
    pub(crate) fn uses_ssao(self) -> bool {
        matches!(self, Self::Final | Self::Lighting | Self::Ao)
    }
}

impl fmt::Display for DebugView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A name that is not one of the accepted values (debug view, tonemapper).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown {kind} `{found}`; expected one of: {expected}")]
pub struct UnknownName {
    /// What was being parsed (`debug view`, `tonemapper`).
    pub kind: &'static str,
    /// The name given.
    pub found: String,
    /// The valid names, comma separated.
    pub expected: String,
}

impl UnknownName {
    fn new(kind: &'static str, found: &str, names: &[&str]) -> Self {
        Self {
            kind,
            found: found.to_owned(),
            expected: names.join(", "),
        }
    }
}

impl FromStr for DebugView {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|view| view.name() == text)
            .ok_or_else(|| UnknownName::new("debug view", text, &Self::ALL.map(Self::name)))
    }
}

/// Curve that maps exposed HDR radiance to the display (design §6, ADR-0024).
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
#[serde(rename_all = "snake_case")]
pub enum Tonemapper {
    /// No curve: values are clamped to [0, 1] (exact colors, used by tests).
    None,
    /// AgX base contrast (Troy Sobotka): neutral, desaturates highlights gracefully.
    #[default]
    Agx,
    /// ACES fitted (Stephen Hill): filmic, more contrast and saturation.
    AcesFitted,
}

impl Tonemapper {
    /// Every tonemapper, in shader order.
    pub const ALL: [Self; 3] = [Self::None, Self::Agx, Self::AcesFitted];

    /// Name used by the CLI and in JSON (`none`, `agx`, `aces_fitted`).
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Agx => "agx",
            Self::AcesFitted => "aces_fitted",
        }
    }

    /// Value of the WGSL constant `TONEMAPPER_*`.
    pub(crate) fn shader_value(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Agx => 1,
            Self::AcesFitted => 2,
        }
    }
}

impl fmt::Display for Tonemapper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Tonemapper {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|tonemapper| tonemapper.name() == text)
            .ok_or_else(|| UnknownName::new("tonemapper", text, &Self::ALL.map(Self::name)))
    }
}

/// Largest exposure correction, in stops, either way.
const MAX_EXPOSURE_EV: f32 = 16.0;
/// Largest multiplier of the indirect light.
pub(crate) const MAX_INDIRECT_INTENSITY: f32 = 16.0;

/// The settings error for `field`.
pub(crate) fn invalid(field: &'static str, expected: String, found: String) -> RenderError {
    RenderError::InvalidSettings {
        field,
        expected,
        found,
    }
}

/// Fails with `field` unless `value` is between `min` and `max` (NaN fails too).
pub(crate) fn check_range(
    field: &'static str,
    value: f32,
    min: f32,
    max: f32,
) -> Result<(), RenderError> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(invalid(
            field,
            format!("a value between {min} and {max}"),
            value.to_string(),
        ))
    }
}

/// Per-frame render options: the global look of design §2 (exposure, tonemapper, indirect
/// light, shadow style, ambient occlusion, bloom, color grading, vignette, sharpening; see
/// [`crate::Style`]), the quality of the shadows and the debug views. Every field has a
/// default, so older files keep working.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RenderSettings {
    /// What the frame shows.
    pub debug_view: DebugView,
    /// Curve from HDR radiance to the display.
    pub tonemapper: Tonemapper,
    /// Exposure correction in stops (EV): radiance is multiplied by `2^exposure_ev` before the
    /// tonemapper. Between -16 and 16.
    pub exposure_ev: f32,
    /// Multiplier of the indirect light (environment and light probes), 0 to 16; 0 leaves only
    /// the sun and the local lights (ADR-0102).
    pub indirect_intensity: f32,
    /// Sun shadows.
    pub shadows: ShadowSettings,
    /// Screen-space ambient occlusion.
    pub ssao: SsaoSettings,
    /// Bloom of the bright parts of the image.
    pub bloom: BloomSettings,
    /// Color grading 3D LUT ([`crate::Renderer::add_lut`]); none applies the identity.
    pub lut: Option<LutHandle>,
    /// How much of the LUT's change is applied, 0 (none) to 1 (all).
    pub lut_strength: f32,
    /// Darkening of the image corners, 0 (none) to 1 (black corners).
    pub vignette: f32,
    /// Contrast-adaptive sharpening, 0 (off) to 1 (strongest).
    pub sharpening: f32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            debug_view: DebugView::Final,
            tonemapper: Tonemapper::default(),
            exposure_ev: 0.0,
            indirect_intensity: 1.0,
            shadows: ShadowSettings::default(),
            ssao: SsaoSettings::default(),
            bloom: BloomSettings::default(),
            lut: None,
            lut_strength: 1.0,
            vignette: 0.2,
            sharpening: 0.0,
        }
    }
}

impl RenderSettings {
    /// The default settings showing `view`.
    pub fn with_view(view: DebugView) -> Self {
        Self {
            debug_view: view,
            ..Self::default()
        }
    }

    /// The same settings without bloom, color grading, vignette and sharpening: exposure and
    /// tonemapper only, as before the post chain (useful for exact checks).
    pub fn without_post(self) -> Self {
        Self {
            bloom: BloomSettings::disabled(),
            lut: None,
            lut_strength: 1.0,
            vignette: 0.0,
            sharpening: 0.0,
            ..self
        }
    }

    /// The exposure as a linear multiplier.
    pub(crate) fn exposure_scale(&self) -> f32 {
        self.exposure_ev.exp2()
    }

    /// Fails with the offending field if a setting is out of range (the LUT handle is checked
    /// by the renderer).
    pub fn validate(&self) -> Result<(), RenderError> {
        if !(self.exposure_ev.is_finite() && self.exposure_ev.abs() <= MAX_EXPOSURE_EV) {
            return Err(invalid(
                "exposure_ev",
                format!("stops between -{MAX_EXPOSURE_EV} and {MAX_EXPOSURE_EV}"),
                self.exposure_ev.to_string(),
            ));
        }
        check_range(
            "indirect_intensity",
            self.indirect_intensity,
            0.0,
            MAX_INDIRECT_INTENSITY,
        )?;
        self.shadows.validate()?;
        self.ssao.validate()?;
        self.bloom.validate()?;
        check_range("lut_strength", self.lut_strength, 0.0, 1.0)?;
        check_range("vignette", self.vignette, 0.0, 1.0)?;
        check_range("sharpening", self.sharpening, 0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{BloomSettings, DebugView, RenderSettings, SsaoSettings, Tonemapper};
    use crate::error::RenderError;
    use crate::handle::LutHandle;

    #[test]
    fn exposure_out_of_range_is_rejected() {
        assert!(RenderSettings::default().validate().is_ok());
        for exposure_ev in [f32::NAN, 16.5, -17.0] {
            let settings = RenderSettings {
                exposure_ev,
                ..RenderSettings::default()
            };
            assert!(matches!(
                settings.validate(),
                Err(RenderError::InvalidSettings {
                    field: "exposure_ev",
                    ..
                })
            ));
        }
        let bright = RenderSettings {
            exposure_ev: 2.0,
            ..RenderSettings::default()
        };
        assert_eq!(bright.exposure_scale(), 4.0);
        assert_eq!(RenderSettings::default().exposure_scale(), 1.0);
    }

    #[test]
    fn post_and_indirect_fields_are_checked() {
        let field = |settings: RenderSettings| match settings.validate() {
            Err(RenderError::InvalidSettings { field, .. }) => field,
            other => panic!("expected invalid settings, got {other:?}"),
        };
        let base = RenderSettings::default();
        let cases = [
            (
                RenderSettings {
                    indirect_intensity: -1.0,
                    ..base.clone()
                },
                "indirect_intensity",
            ),
            (
                RenderSettings {
                    lut_strength: 2.0,
                    ..base.clone()
                },
                "lut_strength",
            ),
            (
                RenderSettings {
                    vignette: f32::INFINITY,
                    ..base.clone()
                },
                "vignette",
            ),
            (
                RenderSettings {
                    sharpening: -0.5,
                    ..base.clone()
                },
                "sharpening",
            ),
            (
                RenderSettings {
                    ssao: SsaoSettings {
                        radius: 9.0,
                        ..SsaoSettings::default()
                    },
                    ..base.clone()
                },
                "ssao.radius",
            ),
            (
                RenderSettings {
                    bloom: BloomSettings {
                        intensity: 5.0,
                        ..BloomSettings::default()
                    },
                    ..base.clone()
                },
                "bloom.intensity",
            ),
        ];
        for (settings, expected) in cases {
            assert_eq!(field(settings), expected);
        }
        let plain = base.without_post();
        assert_eq!((plain.vignette, plain.sharpening), (0.0, 0.0));
        assert!(!plain.bloom.is_enabled());
        assert!(plain.ssao.is_enabled(), "SSAO is lighting, not post");
    }

    #[test]
    fn views_parse_from_their_names() {
        for view in DebugView::ALL {
            assert_eq!(view.name().parse::<DebugView>(), Ok(view));
            assert_eq!(view.to_string(), view.name());
            let json = serde_json::to_string(&view).expect("json");
            assert_eq!(json, format!("\"{}\"", view.name()));
        }
        let err = "normal".parse::<DebugView>().expect_err("typo");
        assert_eq!(
            err.to_string(),
            "unknown debug view `normal`; expected one of: final, albedo, normals, roughness, \
             metallic, lighting, shadow_cascades, light_clusters, overdraw, wireframe, ao, probes"
        );
        assert!(DebugView::Ao.uses_ssao() && !DebugView::Probes.uses_ssao());
    }

    #[test]
    fn tonemappers_parse_from_their_names() {
        for tonemapper in Tonemapper::ALL {
            assert_eq!(tonemapper.name().parse::<Tonemapper>(), Ok(tonemapper));
            assert_eq!(tonemapper.to_string(), tonemapper.name());
            let json = serde_json::to_string(&tonemapper).expect("json");
            assert_eq!(json, format!("\"{}\"", tonemapper.name()));
        }
        let err = "aces".parse::<Tonemapper>().expect_err("short name");
        assert_eq!(
            err.to_string(),
            "unknown tonemapper `aces`; expected one of: none, agx, aces_fitted"
        );
        assert_eq!(Tonemapper::default(), Tonemapper::Agx, "ADR-0024");
    }

    #[test]
    fn shader_values_follow_the_declaration_order() {
        for (index, view) in DebugView::ALL.into_iter().enumerate() {
            assert_eq!(view.shader_value() as usize, index);
        }
        for (index, tonemapper) in Tonemapper::ALL.into_iter().enumerate() {
            assert_eq!(tonemapper.shader_value() as usize, index);
        }
    }

    #[test]
    fn settings_parse_from_ron_with_defaults() {
        let settings: RenderSettings =
            ferro_core::from_ron("RenderSettings(debug_view: normals)", "style/test.ron")
                .expect("valid");
        assert_eq!(settings, RenderSettings::with_view(DebugView::Normals));
        let full: RenderSettings = ferro_core::from_ron(
            "(debug_view: lighting, tonemapper: aces_fitted, exposure_ev: -1.5, \
             shadows: (cascades: 3, color: (0.1, 0.12, 0.2), intensity: 0.8), \
             bloom: (intensity: 0.2), lut: 3, vignette: 0.1)",
            "style/test.ron",
        )
        .expect("valid");
        assert_eq!(full.tonemapper, Tonemapper::AcesFitted);
        assert_eq!(full.exposure_ev, -1.5);
        assert_eq!(full.debug_view, DebugView::Lighting);
        assert_eq!(full.shadows.cascades, 3);
        assert_eq!(full.shadows.intensity, 0.8);
        assert_eq!(full.shadows.resolution, 2048, "default");
        assert_eq!(full.bloom.intensity, 0.2);
        assert_eq!(full.bloom.threshold, 1.0, "default");
        assert_eq!(full.lut, Some(LutHandle::new(3)));
        assert_eq!(full.vignette, 0.1);
        let err = ferro_core::from_ron::<RenderSettings>("(debug_veiw: albedo)", "style/test.ron")
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("RenderSettings.debug_veiw"));
        let err =
            ferro_core::from_ron::<RenderSettings>("(shadows: (cascade: 2))", "style/test.ron")
                .expect_err("typo in a nested struct");
        assert_eq!(err.field.as_deref(), Some("ShadowSettings.cascade"));
        let schema = schemars::schema_for!(RenderSettings);
        let json = serde_json::to_string(&schema).expect("schema");
        assert!(json.contains("debug_view") && json.contains("aces_fitted"));
        assert!(json.contains("split_lambda") && json.contains("shadow_cascades"));
        assert!(json.contains("lut_strength") && json.contains("knee"));
    }
}
