//! The player's settings of a session (ADR-0112, ADR-0176): what the settings menu shows and
//! changes through the `settings.*` keys, on top of the game's live settings, the player's file
//! (ADR-0177) and the command line.

use std::ops::RangeInclusive;

use ferro_core::{ContentRoot, Diagnostic};
use ferro_input::{LookSettings, Sensitivity, SensitivitySetting};
use ferro_ui::{Color, CrosshairOutline, CrosshairStyle, Value};

use crate::game::Game;
use crate::hooks::LiveSettings;

/// Key of the mouse sensitivity in Valorant units (0.07 degrees per count times the value).
pub const SENSITIVITY: &str = "settings.sensitivity";
/// Key of the mouse sensitivity in CS2 units (0.022 degrees per count times the value).
pub const SENSITIVITY_CS2: &str = "settings.sensitivity_cs2";
/// Key of the inverted vertical look, a boolean.
pub const INVERT_Y: &str = "settings.invert_y";
/// Key of the vertical field of view, in degrees.
pub const FOV: &str = "settings.fov";
/// Key of the horizontal field of view at 16:9, in degrees.
pub const FOV_HORIZONTAL: &str = "settings.fov_horizontal";
/// Key of the master volume, 0 to 100.
pub const VOLUME: &str = "settings.volume";
/// Key of the frame cap, frames per second (0: none).
pub const FRAME_CAP: &str = "settings.frame_cap";
/// Key of vertical sync, a boolean.
pub const VSYNC: &str = "settings.vsync";
/// Key of the crosshair's color, `"#RRGGBB"`.
pub const CROSSHAIR_COLOR: &str = "settings.crosshair_color";
/// Key of the thickness of the crosshair's lines, reference pixels.
pub const CROSSHAIR_THICKNESS: &str = "settings.crosshair_thickness";
/// Key of the length of the crosshair's lines, reference pixels.
pub const CROSSHAIR_LENGTH: &str = "settings.crosshair_length";
/// Key of the gap between the crosshair's center and its lines, reference pixels.
pub const CROSSHAIR_GAP: &str = "settings.crosshair_gap";
/// Key of the crosshair's center dot, a boolean.
pub const CROSSHAIR_DOT: &str = "settings.crosshair_dot";
/// Key of the crosshair's black outline, a boolean.
pub const CROSSHAIR_OUTLINE: &str = "settings.crosshair_outline";

/// Every setting key, for messages and the menus' values.
pub const KEYS: [&str; 14] = [
    SENSITIVITY,
    SENSITIVITY_CS2,
    INVERT_Y,
    FOV,
    FOV_HORIZONTAL,
    VOLUME,
    FRAME_CAP,
    VSYNC,
    CROSSHAIR_COLOR,
    CROSSHAIR_THICKNESS,
    CROSSHAIR_LENGTH,
    CROSSHAIR_GAP,
    CROSSHAIR_DOT,
    CROSSHAIR_OUTLINE,
];

/// The vertical fields of view a player may choose, in degrees: the settings menu, the player's
/// file (ADR-0177) and `--fov` accept the same range.
pub const FOV_RANGE: RangeInclusive<f32> = 1.0..=179.0;

/// The aspect ratio a horizontal field of view is given at: 16:9.
const REFERENCE_ASPECT: f64 = 16.0 / 9.0;

/// Decimals a sensitivity chosen in the menu keeps.
const SENSITIVITY_DECIMALS: f64 = 1_000.0;

/// The player's settings: the engine's defaults, the game's live settings, the player's file
/// and the command line, in that order (ADR-0176, ADR-0177); changed by the settings menu.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSettings {
    /// Mouse sensitivity as the player wrote it (`Valorant(0.4)`): the world's `LookSettings`,
    /// simulated state, from the next world built.
    pub sensitivity: SensitivitySetting,
    /// Moving the mouse forward looks down, from the next world built.
    pub invert_y: bool,
    /// Vertical field of view of the active camera; `None` keeps the camera's own.
    pub fov: Option<f32>,
    /// The HUD's crosshair; `None` keeps the HUD's own.
    pub crosshair: Option<CrosshairStyle>,
    /// Master volume, 0 to 100.
    pub volume: f32,
    /// Frame cap in frames per second, 0 for none.
    pub frame_cap: u32,
    /// Vertical sync of the window.
    pub vsync: bool,
}

impl Default for PlayerSettings {
    /// The default sensitivity (0.028 degrees per count, Valorant 0.4), no inversion, the
    /// camera's field of view, the HUD's crosshair, full volume, no frame cap, vsync on.
    fn default() -> Self {
        Self {
            sensitivity: SensitivitySetting::DegreesPerCount(
                Sensitivity::default().degrees_per_count_f64(),
            ),
            invert_y: false,
            fov: None,
            crosshair: None,
            volume: 100.0,
            frame_cap: 0,
            vsync: true,
        }
    }
}

/// Which setting a change touched, for its side effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingChange {
    /// The look settings: they reach the world from the next world built (ADR-0176).
    Look,
    /// The field of view of the next frames changes.
    Fov,
    /// The master bus volume changes.
    Volume,
    /// The frame cap changes.
    FrameCap,
    /// The window surface must be created again.
    Vsync,
    /// The HUD's crosshair changes.
    Crosshair,
}

/// Settings given on the command line: they win over the player's file and the game's, for this
/// run only (they never reach the player's file).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SettingsOverrides {
    /// `--sensitivity`.
    pub sensitivity: Option<SensitivitySetting>,
    /// `--fov`, vertical degrees.
    pub fov: Option<f32>,
    /// `--volume`.
    pub volume: Option<f32>,
    /// `--frame-cap`.
    pub frame_cap: Option<u32>,
    /// `--no-vsync` (`Some(false)`).
    pub vsync: Option<bool>,
}

impl SettingsOverrides {
    /// Writes the overrides over `settings`.
    pub fn apply(&self, settings: &mut PlayerSettings) {
        if let Some(sensitivity) = self.sensitivity {
            settings.sensitivity = sensitivity;
        }
        if let Some(fov) = self.fov {
            settings.fov = Some(fov);
        }
        if let Some(volume) = self.volume {
            settings.volume = volume;
        }
        if let Some(cap) = self.frame_cap {
            settings.frame_cap = cap;
        }
        if let Some(vsync) = self.vsync {
            settings.vsync = vsync;
        }
    }
}

/// The vertical field of view of a horizontal one at 16:9, in degrees.
pub fn vertical_fov(horizontal_degrees: f64) -> f64 {
    (2.0 * ((horizontal_degrees / 2.0).to_radians().tan() / REFERENCE_ASPECT).atan()).to_degrees()
}

/// The horizontal field of view at 16:9 of a vertical one, in degrees.
pub fn horizontal_fov(vertical_degrees: f64) -> f64 {
    (2.0 * ((vertical_degrees / 2.0).to_radians().tan() * REFERENCE_ASPECT).atan()).to_degrees()
}

impl PlayerSettings {
    /// The engine's defaults with `live` (the game's settings) over them.
    pub fn with_live(mut self, live: &LiveSettings) -> Self {
        self.sensitivity = live.sensitivity;
        self.invert_y = live.invert_y;
        if live.fov_y_degrees.is_some() {
            self.fov = live.fov_y_degrees;
        }
        if live.crosshair.is_some() {
            self.crosshair.clone_from(&live.crosshair);
        }
        self
    }

    /// The settings a played session of `game` starts from: the engine's defaults with the
    /// game's live settings (ADR-0176), before the player's file and the command line.
    ///
    /// # Errors
    ///
    /// The problems of the game's settings.
    pub fn for_game(game: &Game, root: &ContentRoot) -> Result<Self, Vec<Diagnostic>> {
        match game.live_settings(root) {
            Some(live) => Ok(Self::default().with_live(&live?)),
            None => Ok(Self::default()),
        }
    }

    /// The sensitivity in degrees per count (the default if the setting cannot be used, which
    /// every way in refuses).
    pub fn resolved_sensitivity(&self) -> Sensitivity {
        self.sensitivity.resolve().unwrap_or_default()
    }

    /// The look settings of the live input: the sensitivity, the inversion, the default pitch
    /// limit.
    pub fn look(&self) -> LookSettings {
        LookSettings {
            invert_y: self.invert_y,
            ..LookSettings::new(self.resolved_sensitivity())
        }
    }

    /// The master volume as a linear bus gain (1 at 100).
    pub fn gain(&self) -> f32 {
        self.volume / 100.0
    }

    /// The crosshair the HUD draws: the player's, else `hud` (the HUD file's).
    fn crosshair_or<'a>(&'a self, hud: &'a CrosshairStyle) -> &'a CrosshairStyle {
        self.crosshair.as_ref().unwrap_or(hud)
    }

    /// The value the menu shows for `key`; the field of view of a camera without the setting
    /// is `camera_fov`, the crosshair without the setting `hud_crosshair`. `None` for a key
    /// that is not a setting.
    pub fn value(
        &self,
        key: &str,
        camera_fov: f32,
        hud_crosshair: &CrosshairStyle,
    ) -> Option<Value> {
        let crosshair = self.crosshair_or(hud_crosshair);
        let fov = f64::from(self.fov.unwrap_or(camera_fov));
        Some(match key {
            SENSITIVITY => Value::Number(self.resolved_sensitivity().valorant_sens()),
            SENSITIVITY_CS2 => Value::Number(self.resolved_sensitivity().cs2_sens()),
            INVERT_Y => Value::Bool(self.invert_y),
            FOV => Value::Number(fov),
            FOV_HORIZONTAL => Value::Number(horizontal_fov(fov)),
            VOLUME => Value::Number(f64::from(self.volume)),
            FRAME_CAP => Value::Number(f64::from(self.frame_cap)),
            VSYNC => Value::Bool(self.vsync),
            CROSSHAIR_COLOR => Value::Text(crosshair.color.to_string()),
            CROSSHAIR_THICKNESS => Value::Number(f64::from(crosshair.thickness)),
            CROSSHAIR_LENGTH => Value::Number(f64::from(crosshair.length)),
            CROSSHAIR_GAP => Value::Number(f64::from(crosshair.gap)),
            CROSSHAIR_DOT => Value::Bool(crosshair.dot),
            CROSSHAIR_OUTLINE => Value::Bool(crosshair.outline.is_some()),
            _ => return None,
        })
    }

    /// Applies the change the menu proposes (`MenuEvent::Changed`): which setting changed, or
    /// why the value cannot be used (nothing changes then). A crosshair change starts from
    /// `hud_crosshair` when the player has none yet.
    pub fn apply(
        &mut self,
        key: &str,
        value: &Value,
        hud_crosshair: &CrosshairStyle,
    ) -> Result<SettingChange, String> {
        self.apply_named(key, key, value, hud_crosshair)
    }

    /// Applies the setting `name`, the key without its `settings.` prefix (`volume`, as the
    /// live `settings.set` takes it, ADR-0210); the messages name it so.
    pub fn apply_setting(
        &mut self,
        name: &str,
        value: &Value,
        hud_crosshair: &CrosshairStyle,
    ) -> Result<SettingChange, String> {
        self.apply_named(&format!("settings.{name}"), name, value, hud_crosshair)
    }

    /// [`PlayerSettings::apply`] of `key`, called `shown` in the messages.
    fn apply_named(
        &mut self,
        key: &str,
        shown: &str,
        value: &Value,
        hud_crosshair: &CrosshairStyle,
    ) -> Result<SettingChange, String> {
        let number = || {
            value
                .as_number()
                .filter(|number| number.is_finite())
                .ok_or_else(|| format!("setting `{shown}` expects a number, found {value}"))
        };
        let flag = || match value {
            Value::Bool(on) => Ok(*on),
            Value::Number(number) => Ok(*number != 0.0),
            Value::Text(_) => Err(format!(
                "setting `{shown}` expects a boolean, found {value}"
            )),
        };
        match key {
            SENSITIVITY | SENSITIVITY_CS2 => {
                let sens = (number()? * SENSITIVITY_DECIMALS).round() / SENSITIVITY_DECIMALS;
                let (setting, game) = if key == SENSITIVITY {
                    (SensitivitySetting::Valorant(sens), "Valorant")
                } else {
                    (SensitivitySetting::Cs2(sens), "CS2")
                };
                setting.resolve().map_err(|error| {
                    format!("setting `{shown}`: {error} ({game} sensitivity, found {sens})")
                })?;
                self.sensitivity = setting;
                Ok(SettingChange::Look)
            }
            INVERT_Y => {
                self.invert_y = flag()?;
                Ok(SettingChange::Look)
            }
            FOV | FOV_HORIZONTAL => {
                let degrees = number()?;
                // A horizontal angle converts only below a half turn; the vertical one is what
                // the player's file keeps, so it is the one checked against `FOV_RANGE`.
                let vertical = if key == FOV {
                    degrees
                } else if degrees > 0.0 && degrees < 180.0 {
                    vertical_fov(degrees)
                } else {
                    f64::NAN
                };
                let vertical = vertical as f32;
                if !FOV_RANGE.contains(&vertical) {
                    return Err(format!(
                        "setting `{shown}` expects a field of view whose vertical angle is from \
                         {} to {} degrees, found {degrees}",
                        FOV_RANGE.start(),
                        FOV_RANGE.end()
                    ));
                }
                self.fov = Some(vertical);
                Ok(SettingChange::Fov)
            }
            VOLUME => {
                let volume = number()?;
                if !(0.0..=100.0).contains(&volume) {
                    return Err(format!(
                        "setting `{shown}` expects a volume from 0 to 100, found {volume}"
                    ));
                }
                self.volume = volume as f32;
                Ok(SettingChange::Volume)
            }
            FRAME_CAP => {
                let cap = number()?;
                if !(0.0..=f64::from(u32::MAX)).contains(&cap) || cap.fract() != 0.0 {
                    return Err(format!(
                        "setting `{shown}` expects whole frames per second (0 for no cap), \
                         found {cap}"
                    ));
                }
                self.frame_cap = cap as u32;
                Ok(SettingChange::FrameCap)
            }
            VSYNC => {
                self.vsync = flag()?;
                Ok(SettingChange::Vsync)
            }
            CROSSHAIR_COLOR | CROSSHAIR_THICKNESS | CROSSHAIR_LENGTH | CROSSHAIR_GAP
            | CROSSHAIR_DOT | CROSSHAIR_OUTLINE => {
                let mut style = self.crosshair_or(hud_crosshair).clone();
                match key {
                    CROSSHAIR_COLOR => {
                        let Value::Text(text) = value else {
                            return Err(format!(
                                "setting `{shown}` expects a color \"#RRGGBB\", found {value}"
                            ));
                        };
                        style.color = Color::parse(text)
                            .map_err(|error| format!("setting `{shown}`: {error}"))?;
                    }
                    CROSSHAIR_THICKNESS => style.thickness = number()? as f32,
                    CROSSHAIR_LENGTH => style.length = number()? as f32,
                    CROSSHAIR_GAP => style.gap = number()? as f32,
                    CROSSHAIR_DOT => style.dot = flag()?,
                    _ => {
                        style.outline = if flag()? {
                            Some(
                                style
                                    .outline
                                    .or(hud_crosshair.outline)
                                    .unwrap_or(DEFAULT_OUTLINE),
                            )
                        } else {
                            None
                        };
                    }
                }
                if let Some(problem) = style.validate("settings", "crosshair").first() {
                    return Err(format!("setting `{shown}`: {}", problem.message));
                }
                self.crosshair = Some(style);
                Ok(SettingChange::Crosshair)
            }
            _ => Err(format!(
                "unknown setting `{shown}`: the runner applies {}",
                KEYS.join(", ")
            )),
        }
    }
}

/// The outline a crosshair gets when the player turns it on and neither the player's nor the
/// HUD's crosshair had one: one pixel at half opacity.
const DEFAULT_OUTLINE: CrosshairOutline = CrosshairOutline {
    thickness: 1.0,
    opacity: 0.5,
};

#[cfg(test)]
mod tests {
    use ferro_input::{Sensitivity, SensitivitySetting};
    use ferro_ui::{Color, CrosshairStyle, Value};

    use super::{
        CROSSHAIR_COLOR, CROSSHAIR_DOT, CROSSHAIR_GAP, CROSSHAIR_OUTLINE, CROSSHAIR_THICKNESS, FOV,
        FOV_HORIZONTAL, FRAME_CAP, INVERT_Y, PlayerSettings, SENSITIVITY, SENSITIVITY_CS2,
        SettingChange, SettingsOverrides, VOLUME, VSYNC, horizontal_fov, vertical_fov,
    };
    use crate::hooks::LiveSettings;

    fn hud() -> CrosshairStyle {
        CrosshairStyle {
            color: Color::rgb(0, 255, 255),
            dot: true,
            ..CrosshairStyle::default()
        }
    }

    fn number(settings: &PlayerSettings, key: &str) -> f64 {
        match settings.value(key, 70.0, &hud()) {
            Some(Value::Number(number)) => number,
            other => panic!("{key}: {other:?}"),
        }
    }

    #[test]
    fn the_menu_reads_every_setting() {
        let settings = PlayerSettings::default();
        assert!((number(&settings, SENSITIVITY) - 0.4).abs() < 1e-9);
        assert!((number(&settings, SENSITIVITY_CS2) - 0.028 / 0.022).abs() < 1e-9);
        assert_eq!(
            settings.value(INVERT_Y, 70.0, &hud()),
            Some(Value::Bool(false))
        );
        assert_eq!(number(&settings, FOV), 70.0);
        assert!((number(&settings, FOV_HORIZONTAL) - horizontal_fov(70.0)).abs() < 1e-9);
        assert_eq!(number(&settings, VOLUME), 100.0);
        assert_eq!(number(&settings, FRAME_CAP), 0.0);
        assert_eq!(settings.value(VSYNC, 70.0, &hud()), Some(Value::Bool(true)));
        assert_eq!(
            settings.value(CROSSHAIR_COLOR, 70.0, &hud()),
            Some(Value::Text("#00FFFF".into())),
            "the HUD's crosshair without the player's"
        );
        assert_eq!(
            settings.value(CROSSHAIR_DOT, 70.0, &hud()),
            Some(Value::Bool(true))
        );
        assert_eq!(settings.value("settings.resolution", 70.0, &hud()), None);
        assert_eq!(
            settings.look().sensitivity,
            Sensitivity::default(),
            "bit for bit the engine's default"
        );
    }

    #[test]
    fn fields_of_view_convert_at_16_9() {
        // Valorant's 103 degrees horizontal are 70.5328 vertical (ADR-0174).
        assert!((vertical_fov(103.0) - 70.532_8).abs() < 1e-4);
        assert!((horizontal_fov(vertical_fov(90.0)) - 90.0).abs() < 1e-9);
        let mut settings = PlayerSettings::default();
        assert_eq!(
            settings.apply(FOV_HORIZONTAL, &Value::Number(103.0), &hud()),
            Ok(SettingChange::Fov)
        );
        assert!((f64::from(settings.fov.expect("set")) - 70.532_8).abs() < 1e-4);
        assert!((number(&settings, FOV_HORIZONTAL) - 103.0).abs() < 1e-3);
    }

    #[test]
    fn sensitivities_keep_the_unit_of_their_slider() {
        let mut settings = PlayerSettings::default();
        assert_eq!(
            settings.apply(SENSITIVITY, &Value::Number(0.350_000_000_4), &hud()),
            Ok(SettingChange::Look)
        );
        assert_eq!(settings.sensitivity, SensitivitySetting::Valorant(0.35));
        assert_eq!(
            settings.apply(SENSITIVITY_CS2, &Value::Number(1.1), &hud()),
            Ok(SettingChange::Look)
        );
        assert_eq!(settings.sensitivity, SensitivitySetting::Cs2(1.1));
        assert!((number(&settings, SENSITIVITY) - 1.1 * 0.022 / 0.07).abs() < 1e-12);
        assert_eq!(
            settings.apply(INVERT_Y, &Value::Bool(true), &hud()),
            Ok(SettingChange::Look)
        );
        assert!(settings.look().invert_y);
    }

    #[test]
    fn crosshair_changes_start_from_the_huds() {
        let mut settings = PlayerSettings::default();
        assert_eq!(
            settings.apply(CROSSHAIR_GAP, &Value::Number(5.0), &hud()),
            Ok(SettingChange::Crosshair)
        );
        let style = settings.crosshair.clone().expect("the player's now");
        assert_eq!((style.gap, style.dot), (5.0, true), "the HUD's dot is kept");
        assert_eq!(style.color, Color::rgb(0, 255, 255));
        settings
            .apply(CROSSHAIR_COLOR, &Value::Text("#FF00FF".into()), &hud())
            .expect("a color");
        settings
            .apply(CROSSHAIR_OUTLINE, &Value::Bool(true), &hud())
            .expect("outline on");
        assert!(
            settings
                .crosshair
                .as_ref()
                .is_some_and(|s| s.outline.is_some())
        );
        settings
            .apply(CROSSHAIR_OUTLINE, &Value::Bool(false), &hud())
            .expect("outline off");
        let style = settings.crosshair.clone().expect("set");
        assert_eq!(
            (style.color, style.outline),
            (Color::rgb(255, 0, 255), None)
        );
        let before = settings.clone();
        for (key, value) in [
            (CROSSHAIR_COLOR, Value::Text("magenta".into())),
            (CROSSHAIR_COLOR, Value::Number(3.0)),
            (CROSSHAIR_THICKNESS, Value::Number(-4.0)),
            (CROSSHAIR_DOT, Value::Text("yes".into())),
        ] {
            let error = settings.apply(key, &value, &hud()).expect_err("refused");
            assert!(error.contains(key), "{error}");
        }
        assert_eq!(settings, before, "a refused value changes nothing");
    }

    #[test]
    fn changes_are_applied_or_explained() {
        let mut settings = PlayerSettings::default();
        assert_eq!(
            settings.apply(FOV, &Value::Number(103.0), &hud()),
            Ok(SettingChange::Fov)
        );
        assert_eq!(settings.fov, Some(103.0));
        assert_eq!(
            settings.apply(VOLUME, &Value::Number(35.0), &hud()),
            Ok(SettingChange::Volume)
        );
        assert!((settings.gain() - 0.35).abs() < 1e-6);
        assert_eq!(
            settings.apply(FRAME_CAP, &Value::Number(240.0), &hud()),
            Ok(SettingChange::FrameCap)
        );
        assert_eq!(settings.frame_cap, 240);
        assert_eq!(
            settings.apply(VSYNC, &Value::Bool(false), &hud()),
            Ok(SettingChange::Vsync)
        );
        assert!(!settings.vsync);

        let before = settings.clone();
        for (key, value) in [
            (SENSITIVITY, Value::Number(0.0)),
            (SENSITIVITY_CS2, Value::Number(-1.0)),
            (FOV, Value::Number(180.0)),
            (FOV, Value::Number(0.5)),
            (FOV_HORIZONTAL, Value::Number(0.0)),
            // 0.56 degrees vertical: the player's file would refuse it (ADR-0177).
            (FOV_HORIZONTAL, Value::Number(1.0)),
            (VOLUME, Value::Number(120.0)),
            (FRAME_CAP, Value::Number(14.5)),
            (VSYNC, Value::Text("yes".into())),
            (INVERT_Y, Value::Text("no".into())),
            (FOV, Value::Text("wide".into())),
        ] {
            let error = settings.apply(key, &value, &hud()).expect_err("refused");
            assert!(error.contains(key), "{error}");
        }
        assert_eq!(settings, before, "a refused value changes nothing");
        let unknown = settings
            .apply("settings.gamma", &Value::Number(1.0), &hud())
            .expect_err("unknown");
        assert!(unknown.contains("settings.sensitivity"), "{unknown}");
        // The ends of the range are the player's file's: what the menu saves, the file reads.
        for (key, degrees) in [(FOV, 1.0), (FOV, 179.0), (FOV_HORIZONTAL, 179.0)] {
            settings
                .apply(key, &Value::Number(degrees), &hud())
                .expect("in range");
            let vertical = settings.fov.expect("set");
            assert!(super::FOV_RANGE.contains(&vertical), "{key} {degrees}");
        }
    }

    #[test]
    fn the_game_and_the_command_line_set_the_start() {
        let live = LiveSettings {
            sensitivity: SensitivitySetting::Cs2(1.27),
            invert_y: true,
            fov_y_degrees: Some(73.74),
            crosshair: Some(hud()),
        };
        let mut settings = PlayerSettings::default().with_live(&live);
        assert_eq!(settings.sensitivity, SensitivitySetting::Cs2(1.27));
        assert!(settings.invert_y);
        assert_eq!(settings.fov, Some(73.74));
        assert_eq!(settings.crosshair, Some(hud()));
        SettingsOverrides {
            sensitivity: Some(SensitivitySetting::Valorant(0.5)),
            volume: Some(20.0),
            vsync: Some(false),
            ..SettingsOverrides::default()
        }
        .apply(&mut settings);
        assert_eq!(settings.sensitivity, SensitivitySetting::Valorant(0.5));
        assert_eq!((settings.volume, settings.vsync), (20.0, false));
        assert_eq!(settings.fov, Some(73.74), "not overridden");
        let without = PlayerSettings::default().with_live(&LiveSettings {
            fov_y_degrees: None,
            crosshair: None,
            ..live
        });
        assert_eq!((without.fov, without.crosshair), (None, None));
    }

    #[test]
    fn a_setting_by_name_is_the_same_change_named_as_written() {
        let mut settings = PlayerSettings::default();
        assert_eq!(
            settings.apply_setting("volume", &Value::Number(40.0), &hud()),
            Ok(SettingChange::Volume)
        );
        assert_eq!(settings.volume, 40.0);
        assert_eq!(
            settings.apply_setting("volume", &Value::Number(120.0), &hud()),
            Err("setting `volume` expects a volume from 0 to 100, found 120".to_owned())
        );
        assert_eq!(settings.volume, 40.0);
        // Every setting of the menu, the crosshair's too.
        assert_eq!(
            settings.apply_setting("crosshair_gap", &Value::Number(4.0), &hud()),
            Ok(SettingChange::Crosshair)
        );
        assert_eq!(
            settings.crosshair.as_ref().map(|style| style.gap),
            Some(4.0)
        );
        let error = settings
            .apply_setting("invert_y", &Value::Text("no".into()), &hud())
            .expect_err("refused");
        assert_eq!(error, "setting `invert_y` expects a boolean, found no");
    }
}
