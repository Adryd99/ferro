//! The player's settings of a session (ADR-0112): what the settings menu shows and changes
//! through the `settings.*` keys.

use ferro_input::{LookSettings, Sensitivity};
use ferro_ui::Value;

/// Key of the mouse sensitivity, in Valorant units (0.07 degrees per count times the value).
pub const SENSITIVITY: &str = "settings.sensitivity";
/// Key of the vertical field of view, in degrees.
pub const FOV: &str = "settings.fov";
/// Key of the master volume, 0 to 100.
pub const VOLUME: &str = "settings.volume";
/// Key of the frame cap, frames per second (0: none).
pub const FRAME_CAP: &str = "settings.frame_cap";
/// Key of vertical sync, a boolean.
pub const VSYNC: &str = "settings.vsync";

/// Every setting key, for messages.
pub const KEYS: [&str; 5] = [SENSITIVITY, FOV, VOLUME, FRAME_CAP, VSYNC];

/// The player's settings: initial values from the command line, changed by the settings menu,
/// not saved in v1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerSettings {
    /// Mouse sensitivity (degrees per count): the world's `LookSettings`, simulated state.
    pub sensitivity: Sensitivity,
    /// Vertical field of view of the active camera; `None` keeps the camera's own.
    pub fov: Option<f32>,
    /// Master volume, 0 to 100.
    pub volume: f32,
    /// Frame cap in frames per second, 0 for none.
    pub frame_cap: u32,
    /// Vertical sync of the window.
    pub vsync: bool,
}

impl Default for PlayerSettings {
    /// The default sensitivity (Valorant 0.4), the camera's field of view, full volume, no
    /// frame cap, vsync on.
    fn default() -> Self {
        Self {
            sensitivity: Sensitivity::default(),
            fov: None,
            volume: 100.0,
            frame_cap: 0,
            vsync: true,
        }
    }
}

/// Which setting a change touched, for its side effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingChange {
    /// The look settings of the world change.
    Sensitivity,
    /// The field of view of the next frames changes.
    Fov,
    /// The master bus volume changes.
    Volume,
    /// The frame cap changes.
    FrameCap,
    /// The window surface must be created again.
    Vsync,
}

impl PlayerSettings {
    /// The look settings of the live input: the sensitivity, no inversion, the default pitch
    /// limit.
    pub fn look(&self) -> LookSettings {
        LookSettings::new(self.sensitivity)
    }

    /// The master volume as a linear bus gain (1 at 100).
    pub fn gain(&self) -> f32 {
        self.volume / 100.0
    }

    /// The value the menu shows for `key`; the field of view of a camera without the setting
    /// is `camera_fov`. `None` for a key that is not a setting.
    pub fn value(&self, key: &str, camera_fov: f32) -> Option<Value> {
        Some(match key {
            SENSITIVITY => Value::Number(self.sensitivity.valorant_sens()),
            FOV => Value::Number(f64::from(self.fov.unwrap_or(camera_fov))),
            VOLUME => Value::Number(f64::from(self.volume)),
            FRAME_CAP => Value::Number(f64::from(self.frame_cap)),
            VSYNC => Value::Bool(self.vsync),
            _ => return None,
        })
    }

    /// Applies the change the menu proposes (`MenuEvent::Changed`): which setting changed, or
    /// why the value cannot be used.
    pub fn apply(&mut self, key: &str, value: &Value) -> Result<SettingChange, String> {
        self.apply_named(key, key, value)
    }

    /// Applies the setting `name`, the key without its `settings.` prefix (`volume`, as the
    /// live `settings.set` takes it, ADR-0210); the messages name it so.
    pub fn apply_setting(&mut self, name: &str, value: &Value) -> Result<SettingChange, String> {
        self.apply_named(&format!("settings.{name}"), name, value)
    }

    /// [`PlayerSettings::apply`] of `key`, called `shown` in the messages.
    fn apply_named(
        &mut self,
        key: &str,
        shown: &str,
        value: &Value,
    ) -> Result<SettingChange, String> {
        let number = || {
            value
                .as_number()
                .filter(|number| number.is_finite())
                .ok_or_else(|| format!("setting `{shown}` expects a number, found {value}"))
        };
        match key {
            SENSITIVITY => {
                let sens = number()?;
                self.sensitivity = Sensitivity::valorant(sens).map_err(|error| {
                    format!("setting `{shown}`: {error} (Valorant sensitivity, found {sens})")
                })?;
                Ok(SettingChange::Sensitivity)
            }
            FOV => {
                let fov = number()?;
                if !(fov > 0.0 && fov < 180.0) {
                    return Err(format!(
                        "setting `{shown}` expects degrees between 0 and 180 (exclusive), found \
                         {fov}"
                    ));
                }
                self.fov = Some(fov as f32);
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
                self.vsync = match value {
                    Value::Bool(on) => *on,
                    Value::Number(number) => *number != 0.0,
                    Value::Text(_) => {
                        return Err(format!(
                            "setting `{shown}` expects a boolean, found {value}"
                        ));
                    }
                };
                Ok(SettingChange::Vsync)
            }
            _ => Err(format!(
                "unknown setting `{shown}`: the runner applies {}",
                KEYS.join(", ")
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_input::Sensitivity;
    use ferro_ui::Value;

    use super::{FOV, FRAME_CAP, PlayerSettings, SENSITIVITY, SettingChange, VOLUME, VSYNC};

    #[test]
    fn the_menu_reads_every_setting() {
        let settings = PlayerSettings::default();
        let Some(Value::Number(sens)) = settings.value(SENSITIVITY, 70.0) else {
            panic!("a number");
        };
        assert!(
            (sens - 0.4).abs() < 1e-9,
            "the default is Valorant 0.4: {sens}"
        );
        assert_eq!(settings.value(FOV, 70.0), Some(Value::Number(70.0)));
        assert_eq!(settings.value(VOLUME, 70.0), Some(Value::Number(100.0)));
        assert_eq!(settings.value(FRAME_CAP, 70.0), Some(Value::Number(0.0)));
        assert_eq!(settings.value(VSYNC, 70.0), Some(Value::Bool(true)));
        assert_eq!(settings.value("settings.resolution", 70.0), None);
        assert_eq!(settings.look().sensitivity, Sensitivity::default());
    }

    #[test]
    fn changes_are_applied_or_explained() {
        let mut settings = PlayerSettings::default();
        assert_eq!(
            settings.apply(SENSITIVITY, &Value::Number(0.5)),
            Ok(SettingChange::Sensitivity)
        );
        assert!((settings.sensitivity.degrees_per_count_f64() - 0.035).abs() < 1e-12);
        assert_eq!(
            settings.apply(FOV, &Value::Number(103.0)),
            Ok(SettingChange::Fov)
        );
        assert_eq!(settings.fov, Some(103.0));
        assert_eq!(settings.value(FOV, 70.0), Some(Value::Number(103.0)));
        assert_eq!(
            settings.apply(VOLUME, &Value::Number(35.0)),
            Ok(SettingChange::Volume)
        );
        assert!((settings.gain() - 0.35).abs() < 1e-6);
        assert_eq!(
            settings.apply(FRAME_CAP, &Value::Number(240.0)),
            Ok(SettingChange::FrameCap)
        );
        assert_eq!(settings.frame_cap, 240);
        assert_eq!(
            settings.apply(VSYNC, &Value::Bool(false)),
            Ok(SettingChange::Vsync)
        );
        assert!(!settings.vsync);

        let before = settings;
        for (key, value) in [
            (SENSITIVITY, Value::Number(0.0)),
            (FOV, Value::Number(180.0)),
            (VOLUME, Value::Number(120.0)),
            (FRAME_CAP, Value::Number(14.5)),
            (VSYNC, Value::Text("yes".into())),
            (FOV, Value::Text("wide".into())),
        ] {
            let error = settings.apply(key, &value).expect_err("refused");
            assert!(error.contains(key), "{error}");
        }
        assert_eq!(settings, before, "a refused value changes nothing");
        let unknown = settings
            .apply("settings.gamma", &Value::Number(1.0))
            .expect_err("unknown");
        assert!(unknown.contains("settings.sensitivity"), "{unknown}");
    }

    #[test]
    fn a_setting_by_name_is_the_same_change_named_as_written() {
        let mut settings = PlayerSettings::default();
        assert_eq!(
            settings.apply_setting("volume", &Value::Number(40.0)),
            Ok(SettingChange::Volume)
        );
        assert_eq!(settings.volume, 40.0);
        assert_eq!(
            settings.apply_setting("volume", &Value::Number(120.0)),
            Err("setting `volume` expects a volume from 0 to 100, found 120".to_owned())
        );
        assert_eq!(settings.volume, 40.0);
    }
}
