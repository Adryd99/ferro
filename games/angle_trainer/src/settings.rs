//! The player's settings (ADR-0174): the sensitivity imported from Valorant or CS2, the field of
//! view and the crosshair, in `settings.ron`. They are not simulated state: whoever builds the
//! app of a play session reads them ([`load`]) and applies them before tick 0 — the look settings
//! of the live input ([`live_input`]), the camera's field of view, the HUD's crosshair.

use std::collections::BTreeMap;

use ferro_app::EngineInput;
use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice, suggest};
use ferro_ecs::Component;
use ferro_input::{LookSettings, SensitivityError, SensitivitySetting};
use ferro_ui::CrosshairStyle;
use schemars::JsonSchema;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

/// The settings file in the content folder.
pub const SETTINGS_FILE: &str = "settings.ron";

/// Valorant's field of view: 103° horizontal at 16:9.
pub const VALORANT_FOV_DEG: f64 = 103.0;

/// CS2's field of view: 90° horizontal at 4:3.
pub const CS2_FOV_DEG: f64 = 90.0;

/// The smallest vertical field of view the settings accept, in degrees.
pub const MIN_VERTICAL_FOV_DEG: f32 = 30.0;

/// The largest vertical field of view the settings accept, in degrees.
pub const MAX_VERTICAL_FOV_DEG: f32 = 120.0;

/// The aspect ratio a horizontal field of view is given at: 16:9.
pub const REFERENCE_ASPECT: f64 = 16.0 / 9.0;

/// The player's settings, the component of `settings.ron`: a prefab that no scene instances, so
/// they never enter the simulated state (ADR-0174).
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Mouse sensitivity, imported from a game (`Valorant(0.4)`, `Cs2(1.25)`) or in engine
    /// units (`DegreesPerCount(0.028)`, `CmPer360(cm: 40.8, dpi: 800)`).
    pub sensitivity: SensitivitySetting,
    /// Moving the mouse forward looks down.
    #[serde(default)]
    pub invert_y: bool,
    /// The field of view.
    #[serde(default)]
    pub fov: FovSetting,
    /// The crosshair, in the HUD's format.
    #[serde(default)]
    pub crosshair: CrosshairStyle,
}

/// A field of view as written in the settings: a game's or in degrees. It resolves to a
/// vertical field of view, which stays as the aspect ratio changes (Hor+, as in Valorant and CS2).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub enum FovSetting {
    /// Valorant's: 103° horizontal at 16:9 (70.53° vertical).
    #[default]
    Valorant,
    /// CS2's: 90° horizontal at 4:3 (106.26° at 16:9, 73.74° vertical).
    Cs2,
    /// Degrees horizontal at 16:9.
    Horizontal(f32),
    /// Degrees vertical.
    Vertical(f32),
}

impl FovSetting {
    /// The tangent of half the vertical field of view, in `f64` with `libm`.
    fn vertical_half_tangent(self) -> f64 {
        let half_tangent = |degrees: f64| libm::tan((degrees / 2.0).to_radians());
        match self {
            Self::Valorant => half_tangent(VALORANT_FOV_DEG) / REFERENCE_ASPECT,
            Self::Cs2 => half_tangent(CS2_FOV_DEG) / (4.0 / 3.0),
            Self::Horizontal(degrees) => half_tangent(f64::from(degrees)) / REFERENCE_ASPECT,
            Self::Vertical(degrees) => half_tangent(f64::from(degrees)),
        }
    }

    /// The vertical field of view in degrees (the camera's `fov_y_degrees`).
    pub fn vertical_deg(self) -> f32 {
        (2.0 * libm::atan(self.vertical_half_tangent())).to_degrees() as f32
    }

    /// The horizontal field of view in degrees at `aspect` (width over height).
    pub fn horizontal_deg(self, aspect: f64) -> f32 {
        (2.0 * libm::atan(self.vertical_half_tangent() * aspect)).to_degrees() as f32
    }

    /// The tangents of half the horizontal and half the vertical field of view at `aspect`: the
    /// slopes of the sides of the view frustum.
    pub fn half_tangents(self, aspect: f64) -> (f32, f32) {
        let vertical = self.vertical_half_tangent();
        ((vertical * aspect) as f32, vertical as f32)
    }
}

impl Settings {
    /// The look settings of the live input: the sensitivity, the inversion, the default pitch
    /// limit.
    pub fn look_settings(&self) -> Result<LookSettings, SensitivityError> {
        Ok(LookSettings {
            invert_y: self.invert_y,
            ..LookSettings::new(self.sensitivity.resolve()?)
        })
    }

    /// The vertical field of view in degrees, for the camera of the player's eye.
    pub fn vertical_fov_deg(&self) -> f32 {
        self.fov.vertical_deg()
    }

    /// The values the settings cannot be used with, as diagnostics of `file` whose field is the
    /// path inside the component (`sensitivity`, `fov`, `crosshair.thickness`), without a
    /// position: a sensitivity that is not finite and positive, a vertical field of view outside
    /// [`MIN_VERTICAL_FOV_DEG`]..=[`MAX_VERTICAL_FOV_DEG`], a crosshair out of range.
    pub fn problems(&self, file: &str) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        if let Err(error) = self.sensitivity.resolve() {
            problems.push(
                Diagnostic::error(format!("the sensitivity cannot be used: {error}"))
                    .in_file(file)
                    .field("sensitivity")
                    .expected("a finite sensitivity (and DPI) greater than 0")
                    .found(format!("{:?}", self.sensitivity)),
            );
        }
        let vertical = self.fov.vertical_deg();
        if !(MIN_VERTICAL_FOV_DEG..=MAX_VERTICAL_FOV_DEG).contains(&vertical) {
            problems.push(
                Diagnostic::error("the field of view is out of range")
                    .in_file(file)
                    .field("fov")
                    .expected(format!(
                        "a vertical field of view from {MIN_VERTICAL_FOV_DEG}° to \
                         {MAX_VERTICAL_FOV_DEG}° (Valorant's 103° horizontal at 16:9 is 70.53°)"
                    ))
                    .found(format!("{:?}, {vertical}° vertical", self.fov)),
            );
        }
        problems.extend(self.crosshair.validate(file, "crosshair"));
        problems
    }

    /// Reads the text of a settings file named `file`: `Prefab(components: { "Settings": (...) })`
    /// and nothing else.
    ///
    /// # Errors
    ///
    /// Every problem, with the file, the line, the column and the field: of the syntax, of the
    /// prefab's shape, of the types, and of the values ([`Settings::problems`]).
    pub fn parse(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let document = RonSlice::document(file, text);
        let shape: SettingsPrefab = document.parse().map_err(|problem| vec![problem])?;
        let others: Vec<Diagnostic> = shape
            .components
            .keys()
            .filter(|name| name.as_str() != Self::NAME)
            .map(|name| {
                let hint = suggest(name, [Self::NAME])
                    .map(|close| format!("; did you mean `{close}`?"))
                    .unwrap_or_default();
                document.place(
                    Diagnostic::error(format!(
                        "a settings file holds only the `Settings` component, not `{name}`{hint}"
                    ))
                    .expected("`Settings`")
                    .found(format!("`{name}`")),
                    &format!("components.{name}"),
                )
            })
            .collect();
        if !others.is_empty() {
            return Err(others);
        }
        let Some(slice) = document.field(&format!("components.{}", Self::NAME)) else {
            return Err(vec![
                document.place(
                    Diagnostic::error("the settings file has no `Settings` component")
                        .expected("`components: { \"Settings\": (sensitivity: Valorant(0.4)) }`")
                        .found("no `Settings`"),
                    "components",
                ),
            ]);
        };
        let settings: Self = slice.parse().map_err(|problem| vec![problem])?;
        let problems: Vec<Diagnostic> = settings
            .problems(file)
            .into_iter()
            .map(|problem| {
                let field = problem.field.clone().unwrap_or_default();
                slice.place(problem, &field)
            })
            .collect();
        if problems.is_empty() {
            Ok(settings)
        } else {
            Err(problems)
        }
    }
}

/// The shape of a settings file: a prefab with components and nothing else.
#[derive(Deserialize)]
#[serde(rename = "Prefab", deny_unknown_fields)]
struct SettingsPrefab {
    components: BTreeMap<String, IgnoredAny>,
}

/// Reads and checks [`SETTINGS_FILE`] of the content folder `root`.
///
/// # Errors
///
/// Why the file cannot be read, or every problem of [`Settings::parse`].
pub fn load(root: &ContentRoot) -> Result<Settings, Vec<Diagnostic>> {
    let path = AssetPath::parse(SETTINGS_FILE).expect("SETTINGS_FILE is a valid content path");
    let text = root
        .read_to_string(&path)
        .map_err(|error| vec![error.to_diagnostic()])?;
    Settings::parse(&text, SETTINGS_FILE)
}

/// The live input of a play session with the settings of `root` applied: the player's devices
/// with the look settings of the settings file ([`Settings::look_settings`]), for
/// `Game::scene_app_with` before the recording starts (ADR-0052, ADR-0174).
///
/// # Errors
///
/// Every problem of the settings file ([`load`]).
pub fn live_input(root: &ContentRoot) -> Result<EngineInput, Vec<Diagnostic>> {
    let settings = load(root)?;
    let look = settings.look_settings().map_err(|error| {
        vec![
            Diagnostic::error(format!("the sensitivity cannot be used: {error}"))
                .in_file(SETTINGS_FILE),
        ]
    })?;
    Ok(EngineInput::Live(look))
}

#[cfg(test)]
mod tests {
    use ferro_input::SensitivitySetting;

    use super::{FovSetting, Settings};

    const FILE: &str = "settings.ron";

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn fields_of_view_of_valorant_and_cs2() {
        let valorant = FovSetting::Valorant;
        assert!(
            close(valorant.vertical_deg(), 70.53),
            "{}",
            valorant.vertical_deg()
        );
        assert!(close(valorant.horizontal_deg(16.0 / 9.0), 103.0));
        // Hor+: a 4:3 screen shows less to the sides, never less above and below.
        assert!(close(valorant.horizontal_deg(4.0 / 3.0), 86.63));
        let cs2 = FovSetting::Cs2;
        assert!(close(cs2.vertical_deg(), 73.74), "{}", cs2.vertical_deg());
        assert!(close(cs2.horizontal_deg(4.0 / 3.0), 90.0));
        assert!(close(cs2.horizontal_deg(16.0 / 9.0), 106.26));
        assert!(close(FovSetting::Horizontal(103.0).vertical_deg(), 70.53));
        assert_eq!(FovSetting::Vertical(70.0).vertical_deg(), 70.0);
        let (x, y) = FovSetting::Vertical(90.0).half_tangents(2.0);
        assert!((y - 1.0).abs() < 1e-6 && (x - 2.0).abs() < 1e-6, "{x} {y}");
        // The same bits on every platform: libm in f64.
        assert_eq!(
            valorant.vertical_deg().to_bits(),
            VALORANT_VERTICAL_BITS,
            "{}",
            valorant.vertical_deg()
        );
    }

    /// The bits of Valorant's vertical field of view (70.5328°), the same on every platform.
    const VALORANT_VERTICAL_BITS: u32 = 1_116_541_131;

    #[test]
    fn a_settings_file_reads_with_defaults() {
        let settings = Settings::parse(
            "Prefab(components: { \"Settings\": (sensitivity: Cs2(1.25)) })",
            FILE,
        )
        .unwrap_or_else(|problems| panic!("{problems:?}"));
        assert_eq!(settings.sensitivity, SensitivitySetting::Cs2(1.25));
        assert_eq!(settings.fov, FovSetting::Valorant);
        assert!(!settings.invert_y);
        assert_eq!(settings.crosshair, ferro_ui::CrosshairStyle::default());
        let look = settings.look_settings().expect("a sensitivity");
        // 0.022° per count × 1.25.
        assert_eq!(look.sensitivity.degrees_per_count_f64(), 0.022 * 1.25);
        assert!(!look.invert_y);
        assert_eq!(look.max_pitch, ferro_input::DEFAULT_MAX_PITCH);
    }

    #[test]
    fn a_cs2_sensitivity_is_the_same_turn_as_its_valorant_value() {
        let settings = Settings::parse(
            "Prefab(components: { \"Settings\": (sensitivity: Cs2(1.2727272727272727), \
             invert_y: true, fov: Cs2) })",
            FILE,
        )
        .unwrap_or_else(|problems| panic!("{problems:?}"));
        let look = settings.look_settings().expect("a sensitivity");
        // CS2 1.2727 × 0.022° is Valorant 0.4 × 0.07°: the same view for the same counts.
        assert!((look.sensitivity.valorant_sens() - 0.4).abs() < 1e-12);
        assert!(look.rotates_like(&ferro_input::LookSettings {
            invert_y: true,
            ..ferro_input::LookSettings::default()
        }));
        assert!((settings.vertical_fov_deg() - 73.74).abs() < 0.01);
    }

    #[test]
    fn problems_name_their_line_and_field() {
        let text = "Prefab(\n    components: {\n        \"Settings\": (\n            \
                    sensitivity: Valorant(0.0),\n            fov: Horizontal(170.0),\n            \
                    crosshair: (thickness: 0.0),\n        ),\n    },\n)\n";
        let problems = Settings::parse(text, FILE).expect_err("three problems");
        let found: Vec<(Option<u32>, Option<String>)> =
            problems.iter().map(|p| (p.line, p.field.clone())).collect();
        assert_eq!(
            found,
            [
                (Some(4), Some("components.Settings.sensitivity".to_owned())),
                (Some(5), Some("components.Settings.fov".to_owned())),
                (
                    Some(6),
                    Some("components.Settings.crosshair.thickness".to_owned())
                ),
            ],
            "{problems:?}"
        );
        assert!(problems.iter().all(|p| p.file.as_deref() == Some(FILE)));
        let typo = Settings::parse(
            "Prefab(components: { \"Settings\": (sensitivity: Valorant(0.4), fov: Valornt) })",
            FILE,
        )
        .expect_err("a typo");
        assert!(
            typo[0].message.contains("did you mean `Valorant`?"),
            "{typo:?}"
        );
        let other = Settings::parse(
            "Prefab(components: { \"Setings\": (sensitivity: Valorant(0.4)) })",
            FILE,
        )
        .expect_err("another component");
        assert!(
            other[0].message.contains("did you mean `Settings`?"),
            "{other:?}"
        );
        let empty = Settings::parse("Prefab(components: {})", FILE).expect_err("nothing");
        assert_eq!(empty[0].field.as_deref(), Some("components"));
        let children = Settings::parse(
            "Prefab(components: { \"Settings\": (sensitivity: Valorant(0.4)) }, children: [])",
            FILE,
        )
        .expect_err("a prefab with children");
        assert_eq!(children.len(), 1);
    }
}
