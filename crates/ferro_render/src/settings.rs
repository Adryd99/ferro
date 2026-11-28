//! Per-frame render options: debug view, tonemapper and exposure (design §6, ADR-0024).

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::RenderError;

/// What a frame shows: the final image, the lighting alone or one surface channel (design §6).
/// Surface views store raw values in the 8-bit output (ADR-0021).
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
}

impl DebugView {
    /// Every view, in shader order.
    pub const ALL: [Self; 6] = [
        Self::Final,
        Self::Albedo,
        Self::Normals,
        Self::Roughness,
        Self::Metallic,
        Self::Lighting,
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

/// Per-frame render options (the global look of design §2 grows here in M4). Every field has a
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
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            debug_view: DebugView::Final,
            tonemapper: Tonemapper::default(),
            exposure_ev: 0.0,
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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{DebugView, RenderSettings, Tonemapper};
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
             metallic, lighting"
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
            "(debug_view: lighting, tonemapper: aces_fitted, exposure_ev: -1.5)",
            "style/test.ron",
        )
        .expect("valid");
        assert_eq!(full.tonemapper, Tonemapper::AcesFitted);
        assert_eq!(full.exposure_ev, -1.5);
        assert_eq!(full.debug_view, DebugView::Lighting);
        let err = ferro_core::from_ron::<RenderSettings>("(debug_veiw: albedo)", "style/test.ron")
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("RenderSettings.debug_veiw"));
        let schema = schemars::schema_for!(RenderSettings);
        let json = serde_json::to_string(&schema).expect("schema");
        assert!(json.contains("debug_view") && json.contains("aces_fitted"));
    }
}
