//! The style file (design §2, ADR-0105): the global look of a game in one RON document,
//! `Style(...)`, converted into [`RenderSettings`].

use ferro_core::{AssetPath, Diagnostic};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::RenderError;
use crate::handle::LutHandle;
use crate::ron_paths;
use crate::settings::{BloomSettings, RenderSettings, SsaoSettings, Tonemapper};

/// The style parameters of the sun shadows (ADR-0029); quality settings stay in
/// [`crate::ShadowSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ShadowStyle {
    /// Linear RGB tint of the sunlight left in full shadow (black is physical).
    pub color: [f32; 3],
    /// How much of the sun a full shadow removes, 0 to 1.
    pub intensity: f32,
    /// Width of the soft shadow edge: PCF radius in texels, 0 to 4.
    pub softness: f32,
}

impl Default for ShadowStyle {
    fn default() -> Self {
        let shadows = RenderSettings::default().shadows;
        Self {
            color: shadows.color,
            intensity: shadows.intensity,
            softness: shadows.softness,
        }
    }
}

/// The look of a game (design §2): exposure, tonemapper, indirect light, shadow style, ambient
/// occlusion, bloom, color grading, vignette and sharpening. Written as `Style(...)` in
/// `content/style/*.ron`; every field has the default of [`RenderSettings`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    /// Exposure correction in stops, -16 to 16.
    pub exposure_ev: f32,
    /// Curve from HDR radiance to the display (`agx`, `aces_fitted`, `none`).
    pub tonemapper: Tonemapper,
    /// Multiplier of the indirect light (environment and probes), 0 to 16.
    pub indirect_intensity: f32,
    /// Color, intensity and softness of the sun shadows.
    pub shadows: ShadowStyle,
    /// Screen-space ambient occlusion.
    pub ssao: SsaoSettings,
    /// Bloom of the bright parts of the image.
    pub bloom: BloomSettings,
    /// Color grading LUT, a `.cube` file relative to the content folder (none: identity).
    pub lut: Option<AssetPath>,
    /// How much of the LUT's change is applied, 0 to 1.
    pub lut_strength: f32,
    /// Darkening of the image corners, 0 to 1.
    pub vignette: f32,
    /// Contrast-adaptive sharpening, 0 (off) to 1.
    pub sharpening: f32,
}

impl Default for Style {
    /// The look of [`RenderSettings::default`]: `content/style/default.ron`.
    fn default() -> Self {
        let settings = RenderSettings::default();
        Self {
            exposure_ev: settings.exposure_ev,
            tonemapper: settings.tonemapper,
            indirect_intensity: settings.indirect_intensity,
            shadows: ShadowStyle::default(),
            ssao: settings.ssao,
            bloom: settings.bloom,
            lut: None,
            lut_strength: settings.lut_strength,
            vignette: settings.vignette,
            sharpening: settings.sharpening,
        }
    }
}

impl Style {
    /// Parses and validates the text of a style file; `file` (its path relative to the content
    /// folder) names it in the diagnostic. Syntax errors, unknown fields and out-of-range
    /// values all report file, line, column and field.
    pub fn parse(text: &str, file: &str) -> Result<Self, Diagnostic> {
        let style: Self = ferro_core::from_ron(text, file)?;
        match style.validate() {
            Ok(()) => Ok(style),
            Err(RenderError::InvalidSettings {
                field,
                expected,
                found,
            }) => {
                let mut diagnostic = Diagnostic::error("invalid style value")
                    .in_file(file)
                    .field(field)
                    .expected(expected)
                    .found(found);
                if let Some((line, column)) = ron_paths::locate(text, field) {
                    diagnostic = diagnostic.at(line, column);
                }
                Err(diagnostic)
            }
            Err(other) => Err(Diagnostic::error(other.to_string()).in_file(file)),
        }
    }

    /// Fails with the offending field (named as in the file, e.g. `bloom.knee`) if a value is
    /// out of range; the limits are those of [`RenderSettings::validate`].
    pub fn validate(&self) -> Result<(), RenderError> {
        self.apply(RenderSettings::default(), None).validate()
    }

    /// `base` (quality settings and debug view) with this look: every style field replaced.
    /// `lut` is the handle of the uploaded [`Style::lut`] (the caller reads and uploads the
    /// file, see [`crate::Lut3d::parse_cube`] and [`crate::Renderer::add_lut`]).
    pub fn apply(&self, base: RenderSettings, lut: Option<LutHandle>) -> RenderSettings {
        let mut settings = base;
        settings.exposure_ev = self.exposure_ev;
        settings.tonemapper = self.tonemapper;
        settings.indirect_intensity = self.indirect_intensity;
        settings.shadows.color = self.shadows.color;
        settings.shadows.intensity = self.shadows.intensity;
        settings.shadows.softness = self.shadows.softness;
        settings.ssao = self.ssao;
        settings.bloom = self.bloom;
        settings.lut = lut;
        settings.lut_strength = self.lut_strength;
        settings.vignette = self.vignette;
        settings.sharpening = self.sharpening;
        settings
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{ShadowStyle, Style};
    use crate::handle::LutHandle;
    use crate::settings::{DebugView, RenderSettings, ShadowSettings, Tonemapper};

    const DEFAULT_STYLE: &str = include_str!("../content/style/default.ron");

    #[test]
    fn the_shipped_default_style_is_the_default_look() {
        let style = Style::parse(DEFAULT_STYLE, "style/default.ron").expect("valid");
        assert_eq!(style, Style::default());
        assert_eq!(
            style.apply(RenderSettings::default(), None),
            RenderSettings::default()
        );
    }

    #[test]
    fn a_style_replaces_the_look_and_keeps_quality_and_view() {
        let text = r#"Style(
            exposure_ev: -0.5,
            tonemapper: aces_fitted,
            indirect_intensity: 0.25,
            shadows: (color: (0.05, 0.07, 0.12), intensity: 0.8, softness: 2.5),
            bloom: (intensity: 0.3),
            lut: "luts/warm.cube",
            lut_strength: 0.5,
            vignette: 0.1,
            sharpening: 0.25,
        )"#;
        let style = Style::parse(text, "style/test.ron").expect("valid");
        assert_eq!(
            style.lut,
            Some(AssetPath::parse("luts/warm.cube").expect("path"))
        );
        assert_ne!(style.shadows.softness, ShadowStyle::default().softness);
        let base = RenderSettings {
            debug_view: DebugView::Normals,
            shadows: ShadowSettings {
                cascades: 2,
                resolution: 1024,
                ..ShadowSettings::default()
            },
            ..RenderSettings::default()
        };
        let settings = style.apply(base, Some(LutHandle::new(1)));
        assert_eq!(settings.debug_view, DebugView::Normals, "kept");
        assert_eq!(
            (settings.shadows.cascades, settings.shadows.resolution),
            (2, 1024)
        );
        assert_eq!(settings.shadows.color, [0.05, 0.07, 0.12]);
        assert_eq!(settings.shadows.intensity, 0.8);
        assert_eq!(settings.shadows.softness, 2.5);
        assert_eq!(settings.indirect_intensity, 0.25);
        assert_eq!(settings.tonemapper, Tonemapper::AcesFitted);
        assert_eq!(settings.exposure_ev, -0.5);
        assert_eq!(settings.bloom.intensity, 0.3);
        assert_eq!(settings.bloom.knee, 0.5, "default");
        assert_eq!(settings.lut, Some(LutHandle::new(1)));
        assert_eq!((settings.lut_strength, settings.vignette), (0.5, 0.1));
        assert_eq!(settings.sharpening, 0.25);
    }

    #[test]
    fn syntax_and_unknown_fields_report_the_line() {
        let err = Style::parse(
            "Style(\n    exposure_ev: 0.0,\n    blooom: (),\n)",
            "style/a.ron",
        )
        .expect_err("typo");
        assert_eq!(err.file.as_deref(), Some("style/a.ron"));
        assert_eq!(err.line, Some(3));
        assert_eq!(err.field.as_deref(), Some("Style.blooom"));
        let err = Style::parse("Style(\n    tonemapper: aces,\n)", "style/a.ron")
            .expect_err("bad variant");
        assert_eq!(err.line, Some(2));
        assert!(
            err.expected
                .as_deref()
                .is_some_and(|e| e.contains("aces_fitted"))
        );
        let err = Style::parse("Style(lut: \"../outside.cube\")", "style/a.ron")
            .expect_err("path escapes the content folder");
        assert_eq!(err.line, Some(1));
    }

    #[test]
    fn out_of_range_values_report_line_column_and_field() {
        let text = "Style(\n    exposure_ev: 0.0,\n    bloom: (\n        intensity: 0.1,\n        \
                    knee: 1.5,\n    ),\n)\n";
        let err = Style::parse(text, "style/a.ron").expect_err("knee above 1");
        assert_eq!((err.line, err.column), (Some(5), Some(9)));
        assert_eq!(err.field.as_deref(), Some("bloom.knee"));
        assert_eq!(err.expected.as_deref(), Some("a value between 0 and 1"));
        assert_eq!(err.found.as_deref(), Some("1.5"));
        assert_eq!(
            err.to_string(),
            "style/a.ron:5:9: error: invalid style value (field `bloom.knee`, expected a value \
             between 0 and 1, found 1.5)"
        );
        let err = Style::parse("(vignette: 2.0)", "style/a.ron").expect_err("vignette");
        assert_eq!((err.line, err.column), (Some(1), Some(2)));
        let err = Style::parse("(shadows: (softness: 9.0))", "style/a.ron").expect_err("pcf");
        assert_eq!(err.field.as_deref(), Some("shadows.softness"));
        assert_eq!(err.column, Some(12));
    }

    #[test]
    fn the_schema_lists_the_style_fields() {
        let schema = serde_json::to_string(&schemars::schema_for!(Style)).expect("schema");
        for field in [
            "exposure_ev",
            "indirect_intensity",
            "lut_strength",
            "sharpening",
            "knee",
        ] {
            assert!(schema.contains(field), "{field}");
        }
        // The style round-trips through RON with struct names, like the shipped file.
        let text = ferro_core::to_ron(&Style::default()).expect("ron");
        assert!(text.starts_with("Style("), "{text}");
        assert_eq!(
            Style::parse(&text, "a.ron").expect("parse"),
            Style::default()
        );
    }
}
