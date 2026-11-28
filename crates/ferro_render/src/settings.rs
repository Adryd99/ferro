//! Per-frame render options: debug view and background (design §6).

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::RenderError;

/// What a frame shows: the final image or one surface channel (design §6). Debug views store
/// raw values in the 8-bit output (ADR-0021).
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
    /// The shaded image.
    #[default]
    Final,
    /// Albedo (texture times tint), sRGB-encoded like a color.
    Albedo,
    /// World-space shading normal `n` as `(n * 0.5 + 0.5) * 255`.
    Normals,
    /// Roughness as a linear gray value.
    Roughness,
    /// Metallic as a linear gray value.
    Metallic,
}

impl DebugView {
    /// Every view, in shader order.
    pub const ALL: [Self; 5] = [
        Self::Final,
        Self::Albedo,
        Self::Normals,
        Self::Roughness,
        Self::Metallic,
    ];

    /// Name used by the CLI and in JSON (`final`, `albedo`, ...).
    pub fn name(self) -> &'static str {
        match self {
            Self::Final => "final",
            Self::Albedo => "albedo",
            Self::Normals => "normals",
            Self::Roughness => "roughness",
            Self::Metallic => "metallic",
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
        }
    }
}

impl fmt::Display for DebugView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A debug view name that does not exist.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown debug view `{found}`; expected one of: {expected}")]
pub struct UnknownDebugView {
    /// The name given.
    pub found: String,
    /// The valid names, comma separated.
    pub expected: String,
}

impl FromStr for DebugView {
    type Err = UnknownDebugView;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|view| view.name() == text)
            .ok_or_else(|| UnknownDebugView {
                found: text.to_owned(),
                expected: Self::ALL.map(Self::name).join(", "),
            })
    }
}

/// Per-frame render options. M4 adds tonemapper, exposure, MSAA and sky settings; every field
/// has a default, so older files keep working.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RenderSettings {
    /// What the frame shows.
    pub debug_view: DebugView,
    /// Linear RGB background of the final view; debug views use black.
    pub clear_color: [f32; 3],
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            debug_view: DebugView::Final,
            clear_color: [0.30, 0.45, 0.70],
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

    /// Background color of the current view.
    pub(crate) fn background(&self) -> [f32; 3] {
        if self.debug_view == DebugView::Final {
            self.clear_color
        } else {
            [0.0; 3]
        }
    }

    /// Fails with the offending field if a setting is out of range.
    pub fn validate(&self) -> Result<(), RenderError> {
        if self.clear_color.iter().any(|c| !c.is_finite() || *c < 0.0) {
            return Err(RenderError::InvalidSettings {
                field: "clear_color",
                expected: "finite linear values >= 0".to_owned(),
                found: format!("{:?}", self.clear_color),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{DebugView, RenderSettings};
    use crate::error::RenderError;

    #[test]
    fn invalid_clear_colors_are_rejected() {
        assert!(RenderSettings::default().validate().is_ok());
        let settings = RenderSettings {
            clear_color: [0.1, f32::NAN, 0.2],
            ..RenderSettings::default()
        };
        assert!(matches!(
            settings.validate(),
            Err(RenderError::InvalidSettings {
                field: "clear_color",
                ..
            })
        ));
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
             metallic"
        );
    }

    #[test]
    fn shader_values_follow_the_declaration_order() {
        for (index, view) in DebugView::ALL.into_iter().enumerate() {
            assert_eq!(view.shader_value() as usize, index);
        }
    }

    #[test]
    fn settings_parse_from_ron_with_defaults() {
        let settings: RenderSettings =
            ferro_core::from_ron("RenderSettings(debug_view: normals)", "style/test.ron")
                .expect("valid");
        assert_eq!(settings, RenderSettings::with_view(DebugView::Normals));
        assert_eq!(settings.background(), [0.0; 3]);
        assert_eq!(
            RenderSettings::default().background(),
            RenderSettings::default().clear_color
        );
        let err = ferro_core::from_ron::<RenderSettings>("(debug_veiw: albedo)", "style/test.ron")
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("RenderSettings.debug_veiw"));
        let schema = schemars::schema_for!(RenderSettings);
        let json = serde_json::to_string(&schema).expect("schema");
        assert!(json.contains("debug_view"));
    }
}
