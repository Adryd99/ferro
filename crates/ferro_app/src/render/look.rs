//! The look of a frame (ADR-0105, ADR-0113): the scene's style file with its color grading LUT,
//! applied to the render settings of a capture or of the window.

use ferro_core::AssetPath;
use ferro_render::{LutHandle, RenderSettings, Style};

/// The look a frame is drawn with: the values of the scene's style file and its uploaded LUT.
/// Without a style file, or while it does not load, the default look (`Style::default()`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    /// The style file, if the scene names one.
    pub file: Option<AssetPath>,
    /// The style's values.
    pub style: Style,
    /// The uploaded LUT of `style.lut`, if it loaded.
    pub lut: Option<LutHandle>,
}

impl Look {
    /// `base` (quality settings and debug view, which the look leaves alone) with this look:
    /// exposure, tonemapper, indirect light, shadow style, SSAO, bloom, grading, vignette,
    /// sharpening (`Style::apply`).
    pub fn settings(&self, base: RenderSettings) -> RenderSettings {
        self.style.apply(base, self.lut)
    }
}

#[cfg(test)]
mod tests {
    use ferro_render::{DebugView, LutHandle, RenderSettings, Style, Tonemapper};

    use super::Look;

    /// The LUT handle of index 2 (handles serialize as plain integers).
    fn lut() -> LutHandle {
        serde_json::from_value(serde_json::json!(2)).expect("a handle")
    }

    #[test]
    fn the_default_look_is_the_default_settings() {
        assert_eq!(
            Look::default().settings(RenderSettings::default()),
            RenderSettings::default()
        );
    }

    #[test]
    fn the_look_replaces_the_style_fields_and_keeps_the_view() {
        let look = Look {
            file: None,
            style: Style {
                exposure_ev: -1.0,
                tonemapper: Tonemapper::AcesFitted,
                vignette: 0.0,
                ..Style::default()
            },
            lut: Some(lut()),
        };
        let settings = look.settings(RenderSettings::with_view(DebugView::Albedo));
        assert_eq!(settings.debug_view, DebugView::Albedo, "the view stays");
        assert_eq!(settings.exposure_ev, -1.0);
        assert_eq!(settings.tonemapper, Tonemapper::AcesFitted);
        assert_eq!(settings.vignette, 0.0);
        assert_eq!(settings.lut, Some(lut()));
    }
}
