//! The player's settings file (ADR-0177): the settings chosen in the menu, kept outside the
//! content folder in the user's configuration folder, read when a session starts and written
//! again after every change.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_core::{Diagnostic, RonSlice};
use ferro_input::SensitivitySetting;
use ferro_ui::CrosshairStyle;
use serde::{Deserialize, Serialize};

use super::settings::{
    CROSSHAIR_COLOR, CROSSHAIR_DOT, CROSSHAIR_GAP, CROSSHAIR_LENGTH, CROSSHAIR_OUTLINE,
    CROSSHAIR_THICKNESS, FOV, FOV_HORIZONTAL, FOV_RANGE, FRAME_CAP, INVERT_Y, PlayerSettings,
    SENSITIVITY, SENSITIVITY_CS2, VOLUME, VSYNC,
};

/// The first line of a file the session writes.
const HEADER: &str = "// Ferro: the player's settings, written by the settings menu (ADR-0177).\n";

/// The settings a player chose, as their file holds them: every field optional, a missing one
/// leaves the game's (or the engine's) value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename = "PlayerSettings", deny_unknown_fields)]
pub struct UserSettings {
    /// Mouse sensitivity (`Valorant(0.35)`, `Cs2(1.1)`, `DegreesPerCount(..)`, `CmPer360(..)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitivity: Option<SensitivitySetting>,
    /// Moving the mouse forward looks down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invert_y: Option<bool>,
    /// Vertical field of view, in degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fov: Option<f32>,
    /// The HUD's crosshair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crosshair: Option<CrosshairStyle>,
    /// Master volume, 0 to 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f32>,
    /// Frame cap in frames per second, 0 for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_cap: Option<u32>,
    /// Vertical sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vsync: Option<bool>,
}

/// The player's settings file of the game `game` in the user's configuration folder, from the
/// environment of this process (outside the simulation): `None` without the variables it needs.
pub fn user_settings_file(game: &str) -> Option<PathBuf> {
    settings_file_in(game, std::env::consts::OS, |name| std::env::var_os(name))
}

/// [`user_settings_file`] for the operating system `os` (`std::env::consts::OS`) with the
/// variables of `env`: `%APPDATA%\Ferro\<game>` on Windows,
/// `$HOME/Library/Application Support/Ferro/<game>` on macOS,
/// `$XDG_CONFIG_HOME/ferro/<game>` or `$HOME/.config/ferro/<game>` elsewhere.
pub fn settings_file_in(
    game: &str,
    os: &str,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let set = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let folder = match os {
        "windows" => set("APPDATA")?.join("Ferro"),
        "macos" => set("HOME")?
            .join("Library")
            .join("Application Support")
            .join("Ferro"),
        _ => set("XDG_CONFIG_HOME")
            .or_else(|| set("HOME").map(|home| home.join(".config")))?
            .join("ferro"),
    };
    Some(folder.join(game).join("settings.ron"))
}

impl UserSettings {
    /// Reads the text of a settings file named `file`.
    ///
    /// # Errors
    ///
    /// Every problem with the file, the line, the column and the field: of the syntax and the
    /// types, and of the values (a sensitivity that is not positive, a field of view outside
    /// 1°–179°, a volume outside 0–100, a crosshair out of range).
    pub fn parse(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let document = RonSlice::document(file, text);
        let settings: Self = document.parse().map_err(|problem| vec![problem])?;
        let problems: Vec<Diagnostic> = settings
            .problems(file)
            .into_iter()
            .map(|problem| {
                let field = problem.field.clone().unwrap_or_default();
                document.place(problem, &field)
            })
            .collect();
        if problems.is_empty() {
            Ok(settings)
        } else {
            Err(problems)
        }
    }

    /// The values the session cannot use, as diagnostics of `file` with their field.
    fn problems(&self, file: &str) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        let mut problem = |field: &str, message: String, expected: &str, found: String| {
            problems.push(
                Diagnostic::error(message)
                    .in_file(file)
                    .field(field)
                    .expected(expected)
                    .found(found),
            );
        };
        if let Some(sensitivity) = self.sensitivity
            && let Err(error) = sensitivity.resolve()
        {
            problem(
                "sensitivity",
                format!("the sensitivity cannot be used: {error}"),
                "a finite sensitivity (and DPI) greater than 0",
                format!("{sensitivity:?}"),
            );
        }
        if let Some(fov) = self.fov
            && !FOV_RANGE.contains(&fov)
        {
            problem(
                "fov",
                "the field of view is out of range".to_owned(),
                &format!(
                    "a vertical field of view from {} to {} degrees",
                    FOV_RANGE.start(),
                    FOV_RANGE.end()
                ),
                fov.to_string(),
            );
        }
        if let Some(volume) = self.volume
            && !(0.0..=100.0).contains(&volume)
        {
            problem(
                "volume",
                "the volume is out of range".to_owned(),
                "a volume from 0 to 100",
                volume.to_string(),
            );
        }
        if let Some(crosshair) = &self.crosshair {
            problems.extend(crosshair.validate(file, "crosshair"));
        }
        problems
    }

    /// Reads the file `path`: `Ok(None)` if it does not exist.
    ///
    /// # Errors
    ///
    /// Why it cannot be read, or every problem of [`UserSettings::parse`].
    pub fn load(path: &Path) -> Result<Option<Self>, Vec<Diagnostic>> {
        let file = path.display().to_string();
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, &file).map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(vec![
                Diagnostic::error(format!("cannot read the settings file: {error}")).in_file(file),
            ]),
        }
    }

    /// Writes the settings over `settings`.
    pub fn apply(&self, settings: &mut PlayerSettings) {
        if let Some(sensitivity) = self.sensitivity {
            settings.sensitivity = sensitivity;
        }
        if let Some(invert) = self.invert_y {
            settings.invert_y = invert;
        }
        if self.fov.is_some() {
            settings.fov = self.fov;
        }
        if self.crosshair.is_some() {
            settings.crosshair.clone_from(&self.crosshair);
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

    /// Takes from `settings` the field the menu key `key` changed; false for a key that is not
    /// a setting.
    pub fn record(&mut self, key: &str, settings: &PlayerSettings) -> bool {
        match key {
            SENSITIVITY | SENSITIVITY_CS2 => self.sensitivity = Some(settings.sensitivity),
            INVERT_Y => self.invert_y = Some(settings.invert_y),
            FOV | FOV_HORIZONTAL => self.fov = settings.fov,
            VOLUME => self.volume = Some(settings.volume),
            FRAME_CAP => self.frame_cap = Some(settings.frame_cap),
            VSYNC => self.vsync = Some(settings.vsync),
            CROSSHAIR_COLOR | CROSSHAIR_THICKNESS | CROSSHAIR_LENGTH | CROSSHAIR_GAP
            | CROSSHAIR_DOT | CROSSHAIR_OUTLINE => self.crosshair.clone_from(&settings.crosshair),
            _ => return false,
        }
        true
    }

    /// The file's text: a comment line and `PlayerSettings(...)` with the fields set.
    ///
    /// # Errors
    ///
    /// If the settings cannot be written as RON (a value that is not finite).
    pub fn to_text(&self) -> Result<String, String> {
        let body = ferro_core::to_ron(self).map_err(|problem| problem.message)?;
        Ok(format!("{HEADER}{body}\n"))
    }

    /// Writes the file `path`, its folder created if needed: first next to it as
    /// `<name>.tmp`, then renamed, so the file is never left half written.
    ///
    /// # Errors
    ///
    /// Why the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = self.to_text()?;
        let context = |error: std::io::Error| format!("cannot write `{}`: {error}", path.display());
        if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(folder).map_err(context)?;
        }
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        fs::write(&temporary, text).map_err(context)?;
        fs::rename(&temporary, path).map_err(context)
    }

    /// Whether `key` is a setting the file keeps.
    pub fn keeps(key: &str) -> bool {
        Self::default().record(key, &PlayerSettings::default())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use ferro_input::SensitivitySetting;
    use ferro_ui::{Color, CrosshairStyle, Value};

    use super::{UserSettings, settings_file_in};
    use crate::session::settings::{CROSSHAIR_GAP, PlayerSettings, SENSITIVITY_CS2, VOLUME};

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn the_file_lives_in_the_users_configuration_folder() {
        let windows = settings_file_in(
            "angle_trainer",
            "windows",
            env(&[("APPDATA", r"C:\Users\p\AppData\Roaming")]),
        );
        assert_eq!(
            windows,
            Some(
                PathBuf::from(r"C:\Users\p\AppData\Roaming")
                    .join("Ferro")
                    .join("angle_trainer")
                    .join("settings.ron")
            )
        );
        let xdg = settings_file_in(
            "g",
            "linux",
            env(&[("XDG_CONFIG_HOME", "/cfg"), ("HOME", "/home/p")]),
        );
        assert_eq!(xdg, Some(PathBuf::from("/cfg/ferro/g/settings.ron")));
        let home = settings_file_in(
            "g",
            "linux",
            env(&[("HOME", "/home/p"), ("XDG_CONFIG_HOME", "")]),
        );
        assert_eq!(
            home,
            Some(PathBuf::from("/home/p/.config/ferro/g/settings.ron"))
        );
        let mac = settings_file_in("g", "macos", env(&[("HOME", "/Users/p")]));
        assert_eq!(
            mac,
            Some(PathBuf::from(
                "/Users/p/Library/Application Support/Ferro/g/settings.ron"
            ))
        );
        assert_eq!(settings_file_in("g", "windows", env(&[])), None);
        assert_eq!(settings_file_in("g", "linux", env(&[])), None);
    }

    #[test]
    fn files_are_read_with_positions_and_checked() {
        let settings = UserSettings::parse(
            "PlayerSettings(sensitivity: Cs2(1.27), volume: 40, crosshair: (gap: 3))",
            "settings.ron",
        )
        .expect("valid");
        assert_eq!(settings.sensitivity, Some(SensitivitySetting::Cs2(1.27)));
        assert_eq!(settings.volume, Some(40.0));
        assert_eq!(settings.crosshair.as_ref().map(|c| c.gap), Some(3.0));
        assert_eq!(settings.fov, None);

        let typo = UserSettings::parse("PlayerSettings(\n    volme: 40,\n)", "settings.ron")
            .expect_err("unknown field");
        assert_eq!(typo[0].line, Some(2));
        assert!(typo[0].message.contains("volme"), "{:?}", typo[0]);

        let values = UserSettings::parse(
            "PlayerSettings(\n    sensitivity: Valorant(0),\n    fov: 200,\n    volume: 150,\n)",
            "settings.ron",
        )
        .expect_err("out of range");
        let fields: Vec<_> = values
            .iter()
            .map(|d| d.field.clone().unwrap_or_default())
            .collect();
        assert_eq!(fields, ["sensitivity", "fov", "volume"]);
        assert_eq!(values[1].line, Some(3), "{:?}", values[1]);
    }

    #[test]
    fn the_file_keeps_only_what_the_player_changed_and_round_trips() {
        let mut settings = PlayerSettings::default();
        let mut file = UserSettings::default();
        let hud = CrosshairStyle::default();
        settings
            .apply(SENSITIVITY_CS2, &Value::Number(1.1), &hud)
            .expect("valid");
        assert!(file.record(SENSITIVITY_CS2, &settings));
        settings
            .apply(CROSSHAIR_GAP, &Value::Number(-1.0), &hud)
            .expect("valid");
        assert!(file.record(CROSSHAIR_GAP, &settings));
        settings.volume = 10.0; // from the command line: never recorded
        assert!(!file.record("settings.resolution", &settings));
        let text = file.to_text().expect("text");
        assert!(text.starts_with("// Ferro"), "{text}");
        assert!(text.contains("sensitivity: Cs2(1.1)"), "{text}");
        assert!(!text.contains("volume"), "{text}");
        let read = UserSettings::parse(&text, "settings.ron").expect("reads back");
        assert_eq!(read, file);

        let dir = tempfile::tempdir().expect("folder");
        let path = dir.path().join("deep/folder/settings.ron");
        assert_eq!(UserSettings::load(&path), Ok(None), "no file yet");
        file.save(&path).expect("saved");
        assert_eq!(UserSettings::load(&path), Ok(Some(file.clone())));
        assert!(!path.with_extension("ron.tmp").exists(), "renamed");

        let mut base = PlayerSettings {
            volume: 70.0,
            ..PlayerSettings::default()
        };
        read.apply(&mut base);
        assert_eq!(base.sensitivity, SensitivitySetting::Cs2(1.1));
        assert_eq!(base.volume, 70.0, "the file has no volume");
        assert_eq!(
            base.crosshair.map(|c| (c.gap, c.color)),
            Some((-1.0, Color::rgb(0, 255, 0)))
        );
        assert!(UserSettings::keeps(VOLUME));
        assert!(!UserSettings::keeps("settings.gamma"));
    }
}
