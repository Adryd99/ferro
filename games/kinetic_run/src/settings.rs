//! Player settings loaded from `content/settings.ron` for `GameHooks::live_settings`.

use std::collections::BTreeMap;

use ferro_app::LiveSettings;
use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice};
use ferro_ecs::Component;
use ferro_input::SensitivitySetting;
use ferro_ui::CrosshairStyle;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Content path of the player's settings prefab.
pub const SETTINGS_FILE: &str = "settings.ron";

const REFERENCE_ASPECT: f64 = 16.0 / 9.0;

/// Settings prefab component (`settings.ron`), never spawned in a scene.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Mouse sensitivity (Valorant, CS2, degrees/count or cm/360).
    pub sensitivity: SensitivitySetting,
    /// Invert vertical look axis.
    #[serde(default)]
    pub invert_y: bool,
    /// Horizontal FOV at 16:9 in degrees.
    #[serde(default = "default_fov")]
    pub fov_horizontal: f32,
    /// Crosshair style.
    #[serde(default)]
    pub crosshair: CrosshairStyle,
}

const fn default_fov() -> f32 {
    110.0
}

impl Settings {
    /// Vertical FOV in degrees matching `fov_horizontal` at 16:9.
    pub fn vertical_fov_deg(&self) -> f32 {
        let h_rad = f64::from(self.fov_horizontal.clamp(80.0, 120.0)).to_radians();
        let v_half = libm::tan(h_rad * 0.5) / REFERENCE_ASPECT;
        (2.0 * libm::atan(v_half)).to_degrees() as f32
    }

    /// Converts to the runner's [`LiveSettings`].
    pub fn live(&self) -> LiveSettings {
        LiveSettings {
            sensitivity: self.sensitivity,
            invert_y: self.invert_y,
            fov_y_degrees: Some(self.vertical_fov_deg()),
            crosshair: Some(self.crosshair.clone()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename = "Prefab")]
struct SettingsPrefab {
    components: BTreeMap<String, Settings>,
}

/// Hook for `GameHooks::live_settings`: loads `settings.ron` from `root`.
///
/// # Errors
///
/// If `settings.ron` cannot be read or fails to parse.
pub fn live_settings(root: &ContentRoot) -> Result<LiveSettings, Vec<Diagnostic>> {
    let path = AssetPath::parse(SETTINGS_FILE)
        .map_err(|e| vec![Diagnostic::error(e.to_string()).in_file(SETTINGS_FILE)])?;
    let text = root
        .read_to_string(&path)
        .map_err(|e| vec![e.to_diagnostic()])?;
    let parsed: SettingsPrefab = RonSlice::document(SETTINGS_FILE, &text)
        .parse()
        .map_err(|e| vec![e])?;
    let settings = parsed.components.get("Settings").ok_or_else(|| {
        vec![Diagnostic::error("missing `Settings` component").in_file(SETTINGS_FILE)]
    })?;
    Ok(settings.live())
}
