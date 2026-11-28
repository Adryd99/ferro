//! Per-frame render options: debug view, tonemapper, exposure and sun shadows (design §6,
//! ADR-0024, ADR-0029).

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::RenderError;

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
}

impl DebugView {
    /// Every view, in shader order.
    pub const ALL: [Self; 10] = [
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
        }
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
/// Most shadow cascades (ADR-0029).
pub(crate) const MAX_CASCADES: u32 = 4;
/// Smallest and largest side of a cascade's shadow map, in texels.
const SHADOW_RESOLUTION_RANGE: (u32, u32) = (256, 4096);
/// Largest PCF radius, in texels.
const MAX_SOFTNESS: f32 = 4.0;
/// Largest normal and depth bias, in texels.
const MAX_BIAS: f32 = 8.0;

/// Sun shadows: cascaded shadow maps with PCF (design §6, ADR-0029). `color` and `intensity`
/// are style parameters (design §2); the rest trades quality for speed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ShadowSettings {
    /// Whether the sun casts shadows at all.
    pub enabled: bool,
    /// Number of cascades, 1 to 4.
    pub cascades: u32,
    /// Side of each cascade's shadow map in texels: a power of two from 256 to 4096.
    pub resolution: u32,
    /// Distance from the camera covered by the cascades, in meters (> 0); beyond it nothing is
    /// shadowed, with a fade over the last 10%.
    pub distance: f32,
    /// Blend between uniform (0) and logarithmic (1) cascade splits.
    pub split_lambda: f32,
    /// PCF radius in texels (0 to 4): width of the soft shadow edge.
    pub softness: f32,
    /// Offset of the receiver along its normal, in texels (0 to 8): removes acne on slopes.
    pub normal_bias: f32,
    /// Offset of the receiver towards the sun, in texels (0 to 8).
    pub depth_bias: f32,
    /// Linear RGB tint of the sunlight left in full shadow (style; black is physical).
    pub color: [f32; 3],
    /// How much of the sun a full shadow removes, 0 to 1 (style; 1 is physical, lower values
    /// give lighter shadows).
    pub intensity: f32,
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            cascades: MAX_CASCADES,
            resolution: 2048,
            distance: 60.0,
            split_lambda: 0.8,
            softness: 1.0,
            normal_bias: 1.5,
            depth_bias: 1.0,
            color: [0.0; 3],
            intensity: 1.0,
        }
    }
}

impl ShadowSettings {
    /// Shadows switched off (the other fields keep their defaults).
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// Number of cascades actually rendered: 0 when shadows are off.
    pub(crate) fn active_cascades(&self) -> u32 {
        if self.enabled { self.cascades } else { 0 }
    }

    /// Fails with the offending field if a value is out of range.
    pub fn validate(&self) -> Result<(), RenderError> {
        let invalid = |field: &'static str, expected: String, found: String| {
            Err(RenderError::InvalidSettings {
                field,
                expected,
                found,
            })
        };
        if !(1..=MAX_CASCADES).contains(&self.cascades) {
            return invalid(
                "shadows.cascades",
                format!("between 1 and {MAX_CASCADES}"),
                self.cascades.to_string(),
            );
        }
        let (min, max) = SHADOW_RESOLUTION_RANGE;
        if !(self.resolution.is_power_of_two() && (min..=max).contains(&self.resolution)) {
            return invalid(
                "shadows.resolution",
                format!("a power of two between {min} and {max}"),
                self.resolution.to_string(),
            );
        }
        if !(self.distance.is_finite() && self.distance > 0.0) {
            return invalid(
                "shadows.distance",
                "a finite distance > 0".to_owned(),
                self.distance.to_string(),
            );
        }
        let ranges: [(&'static str, f32, f32); 5] = [
            ("shadows.split_lambda", self.split_lambda, 1.0),
            ("shadows.softness", self.softness, MAX_SOFTNESS),
            ("shadows.normal_bias", self.normal_bias, MAX_BIAS),
            ("shadows.depth_bias", self.depth_bias, MAX_BIAS),
            ("shadows.intensity", self.intensity, 1.0),
        ];
        for (field, value, max) in ranges {
            if !(0.0..=max).contains(&value) {
                return invalid(
                    field,
                    format!("a value between 0 and {max}"),
                    value.to_string(),
                );
            }
        }
        if let Some(channel) = self
            .color
            .iter()
            .position(|c| !(c.is_finite() && *c >= 0.0))
        {
            return invalid(
                "shadows.color",
                "finite values >= 0".to_owned(),
                format!("{} in channel {channel}", self.color[channel]),
            );
        }
        Ok(())
    }
}

/// Per-frame render options: the global look of design §2 (exposure, tonemapper, shadow
/// style) and the debug views. Every field has a default, so older files keep working.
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
    /// Sun shadows.
    pub shadows: ShadowSettings,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            debug_view: DebugView::Final,
            tonemapper: Tonemapper::default(),
            exposure_ev: 0.0,
            shadows: ShadowSettings::default(),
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

    /// The exposure as a linear multiplier.
    pub(crate) fn exposure_scale(&self) -> f32 {
        self.exposure_ev.exp2()
    }

    /// Fails with the offending field if a setting is out of range.
    pub fn validate(&self) -> Result<(), RenderError> {
        if !(self.exposure_ev.is_finite() && self.exposure_ev.abs() <= MAX_EXPOSURE_EV) {
            return Err(RenderError::InvalidSettings {
                field: "exposure_ev",
                expected: format!("stops between -{MAX_EXPOSURE_EV} and {MAX_EXPOSURE_EV}"),
                found: self.exposure_ev.to_string(),
            });
        }
        self.shadows.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::{DebugView, RenderSettings, ShadowSettings, Tonemapper};
    use crate::error::RenderError;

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
             metallic, lighting, shadow_cascades, light_clusters, overdraw, wireframe"
        );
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
             shadows: (cascades: 3, color: (0.1, 0.12, 0.2), intensity: 0.8))",
            "style/test.ron",
        )
        .expect("valid");
        assert_eq!(full.tonemapper, Tonemapper::AcesFitted);
        assert_eq!(full.exposure_ev, -1.5);
        assert_eq!(full.debug_view, DebugView::Lighting);
        assert_eq!(full.shadows.cascades, 3);
        assert_eq!(full.shadows.intensity, 0.8);
        assert_eq!(full.shadows.resolution, 2048, "default");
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
    }

    fn shadow_field(shadows: ShadowSettings) -> &'static str {
        match shadows.validate() {
            Err(RenderError::InvalidSettings { field, .. }) => field,
            other => panic!("expected invalid settings, got {other:?}"),
        }
    }

    #[test]
    fn shadow_settings_are_checked() {
        let base = ShadowSettings::default();
        assert!(base.validate().is_ok());
        assert_eq!(base.active_cascades(), 4);
        assert_eq!(ShadowSettings::disabled().active_cascades(), 0);
        let cases = [
            (
                ShadowSettings {
                    cascades: 0,
                    ..base.clone()
                },
                "shadows.cascades",
            ),
            (
                ShadowSettings {
                    cascades: 5,
                    ..base.clone()
                },
                "shadows.cascades",
            ),
            (
                ShadowSettings {
                    resolution: 1000,
                    ..base.clone()
                },
                "shadows.resolution",
            ),
            (
                ShadowSettings {
                    resolution: 8192,
                    ..base.clone()
                },
                "shadows.resolution",
            ),
            (
                ShadowSettings {
                    distance: 0.0,
                    ..base.clone()
                },
                "shadows.distance",
            ),
            (
                ShadowSettings {
                    split_lambda: 1.5,
                    ..base.clone()
                },
                "shadows.split_lambda",
            ),
            (
                ShadowSettings {
                    softness: f32::NAN,
                    ..base.clone()
                },
                "shadows.softness",
            ),
            (
                ShadowSettings {
                    intensity: -0.1,
                    ..base.clone()
                },
                "shadows.intensity",
            ),
            (
                ShadowSettings {
                    color: [0.1, -1.0, 0.0],
                    ..base.clone()
                },
                "shadows.color",
            ),
        ];
        for (shadows, field) in cases {
            assert_eq!(shadow_field(shadows), field);
        }
        let settings = RenderSettings {
            shadows: ShadowSettings {
                depth_bias: 9.0,
                ..base
            },
            ..RenderSettings::default()
        };
        let err = settings.validate().expect_err("bias out of range");
        assert_eq!(
            err.to_string(),
            "render settings: field `shadows.depth_bias`: expected a value between 0 and 8, \
             found 9"
        );
    }
}
