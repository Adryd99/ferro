//! Player settings loaded from `content/settings.ron` (sensitivity, FOV, neon crosshair)
//! for `GameHooks::live_settings`.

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

/// Horizontal FOV at 16:9 reference aspect ratio for arena FPS play (106 deg horizontal).
const DEFAULT_HORIZONTAL_FOV_DEG: f64 = 106.0;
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
    /// Horizontal FOV at 16:9 in degrees (80..=120).
    #[serde(default = "default_fov_horizontal")]
    pub fov_horizontal: f32,
    /// Crosshair style in the HUD's format.
    #[serde(default)]
    pub crosshair: CrosshairStyle,
}

const fn default_fov_horizontal() -> f32 {
    DEFAULT_HORIZONTAL_FOV_DEG as f32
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

/// Minimal prefab wrapper matching `Prefab(components: { "Settings": (...) })`.
#[derive(Deserialize)]
#[serde(rename = "Prefab")]
struct SettingsPrefab {
    components: BTreeMap<String, Settings>,
}

/// Hook for `GameHooks::live_settings`: reads `settings.ron` from `root`.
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
