//! Mouse sensitivity in convertible units: degrees per count, cm/360 at a DPI, game presets.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Degrees of view rotation per mouse count in Valorant at in-game sensitivity 1.
pub const VALORANT_DEGREES_PER_COUNT: f64 = 0.07;

/// Degrees of view rotation per mouse count in CS2 at in-game sensitivity 1 (`m_yaw` 0.022).
pub const CS2_DEGREES_PER_COUNT: f64 = 0.022;

/// Degrees per count of [`Sensitivity::default`]: Valorant 0.4, the example of ADR-0050, until
/// the player's settings or a recording replace it (ADR-0052).
pub const DEFAULT_DEGREES_PER_COUNT: f64 = 0.028;

/// Centimeters per inch: DPI is counts per inch.
const CM_PER_INCH: f64 = 2.54;

/// Mouse sensitivity: degrees of view rotation per raw mouse count. Conversions are computed in
/// `f64`; the simulation uses [`Sensitivity::degrees_per_count`] (`f32`). Serialized as the
/// number of degrees per count (`0.028`), checked when read.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "f64", into = "f64")]
pub struct Sensitivity {
    degrees_per_count: f64,
}

impl TryFrom<f64> for Sensitivity {
    type Error = SensitivityError;

    fn try_from(degrees_per_count: f64) -> Result<Self, SensitivityError> {
        Self::from_degrees_per_count(degrees_per_count)
    }
}

impl From<Sensitivity> for f64 {
    fn from(sensitivity: Sensitivity) -> f64 {
        sensitivity.degrees_per_count
    }
}

impl Default for Sensitivity {
    /// [`DEFAULT_DEGREES_PER_COUNT`] degrees per count.
    fn default() -> Self {
        Self {
            degrees_per_count: DEFAULT_DEGREES_PER_COUNT,
        }
    }
}

/// A sensitivity or DPI that is not a finite positive number.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum SensitivityError {
    /// The sensitivity value.
    #[error("sensitivity must be a finite number greater than 0, found {0}")]
    NotPositive(f64),
    /// The mouse DPI.
    #[error("mouse DPI must be a finite number greater than 0, found {0}")]
    BadDpi(f64),
}

fn positive(value: f64) -> Result<f64, SensitivityError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(SensitivityError::NotPositive(value))
    }
}

fn dpi(value: f64) -> Result<f64, SensitivityError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(SensitivityError::BadDpi(value))
    }
}

impl Sensitivity {
    /// `degrees` of view rotation per mouse count.
    pub fn from_degrees_per_count(degrees: f64) -> Result<Self, SensitivityError> {
        let degrees = positive(degrees)?;
        // The simulation's f32 copy must be usable too (not 0, not infinite).
        positive(f64::from(degrees as f32))?;
        Ok(Self {
            degrees_per_count: degrees,
        })
    }

    /// Valorant's in-game sensitivity `sens`: 0.07° per count × `sens`.
    pub fn valorant(sens: f64) -> Result<Self, SensitivityError> {
        Self::from_degrees_per_count(VALORANT_DEGREES_PER_COUNT * positive(sens)?)
    }

    /// CS2's in-game sensitivity `sens`: 0.022° per count × `sens`.
    pub fn cs2(sens: f64) -> Result<Self, SensitivityError> {
        Self::from_degrees_per_count(CS2_DEGREES_PER_COUNT * positive(sens)?)
    }

    /// The sensitivity that turns 360° for `cm` centimeters of mouse travel at `dpi`.
    pub fn from_cm_per_360(cm: f64, dpi_value: f64) -> Result<Self, SensitivityError> {
        let dpi_value = dpi(dpi_value)?;
        let cm = positive(cm)?;
        Self::from_degrees_per_count(360.0 * CM_PER_INCH / (cm * dpi_value))
    }

    /// Degrees per count as the simulation uses it.
    pub fn degrees_per_count(self) -> f32 {
        self.degrees_per_count as f32
    }

    /// Degrees per count at full precision, for conversions.
    pub fn degrees_per_count_f64(self) -> f64 {
        self.degrees_per_count
    }

    /// Mouse counts for a full turn.
    pub fn counts_per_360(self) -> f64 {
        360.0 / self.degrees_per_count
    }

    /// Centimeters of mouse travel for a full turn at `dpi`.
    pub fn cm_per_360(self, dpi_value: f64) -> Result<f64, SensitivityError> {
        Ok(self.counts_per_360() / dpi(dpi_value)? * CM_PER_INCH)
    }

    /// The same sensitivity as a Valorant in-game value.
    pub fn valorant_sens(self) -> f64 {
        self.degrees_per_count / VALORANT_DEGREES_PER_COUNT
    }

    /// The same sensitivity as a CS2 in-game value.
    pub fn cs2_sens(self) -> f64 {
        self.degrees_per_count / CS2_DEGREES_PER_COUNT
    }
}

/// Sensitivity as written in a settings file: imported from a game or in engine units, e.g.
/// `Valorant(0.4)`, `Cs2(1.25)`, `DegreesPerCount(0.028)`, `CmPer360(cm: 40.8, dpi: 800)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum SensitivitySetting {
    /// Valorant in-game sensitivity (0.07° per count × value).
    Valorant(f64),
    /// CS2 in-game sensitivity (0.022° per count × value).
    Cs2(f64),
    /// Degrees of view rotation per mouse count.
    DegreesPerCount(f64),
    /// Centimeters of mouse travel for a full turn, at the mouse's DPI.
    CmPer360 {
        /// Centimeters per 360°.
        cm: f64,
        /// Mouse resolution in counts per inch.
        dpi: f64,
    },
}

impl SensitivitySetting {
    /// The sensitivity this setting describes.
    pub fn resolve(self) -> Result<Sensitivity, SensitivityError> {
        match self {
            Self::Valorant(sens) => Sensitivity::valorant(sens),
            Self::Cs2(sens) => Sensitivity::cs2(sens),
            Self::DegreesPerCount(degrees) => Sensitivity::from_degrees_per_count(degrees),
            Self::CmPer360 { cm, dpi } => Sensitivity::from_cm_per_360(cm, dpi),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Sensitivity, SensitivityError, SensitivitySetting};

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn valorant_04_at_800_dpi() {
        // 0.07 × 0.4 = 0.028°/count; 360 / 0.028 = 12857.142857 counts; / 800 DPI =
        // 16.0714286 in; × 2.54 = 40.8214286 cm (= 914.4 / 22.4).
        let sens = Sensitivity::valorant(0.4).expect("valid");
        assert!(close(sens.degrees_per_count_f64(), 0.028, 1e-15));
        assert!((sens.degrees_per_count() - 0.028).abs() < 1e-9);
        assert!(close(sens.counts_per_360(), 12_857.142_857_142_857, 1e-8));
        let cm = sens.cm_per_360(800.0).expect("valid dpi");
        assert!(close(cm, 914.4 / 22.4, 1e-10), "{cm}");
        assert!(close(cm, 40.821_428_571_428_57, 1e-10), "{cm}");
    }

    #[test]
    fn cs2_presets_and_cross_game_conversion() {
        // 0.022 × 1 = 0.022°/count; 360 / 0.022 = 16363.636 counts; / 800 × 2.54 = 51.9545 cm.
        let cs2 = Sensitivity::cs2(1.0).expect("valid");
        assert!(close(
            cs2.cm_per_360(800.0).expect("dpi"),
            51.954_545_454_545_45,
            1e-9
        ));
        // Same turn speed: CS2 = Valorant × 0.07 / 0.022 = Valorant × 3.1818...
        let valorant = Sensitivity::valorant(0.4).expect("valid");
        assert!(close(valorant.cs2_sens(), 1.272_727_272_727_272_8, 1e-12));
        assert!(close(cs2.valorant_sens(), 0.314_285_714_285_714_3, 1e-12));
        let same = Sensitivity::cs2(valorant.cs2_sens()).expect("valid");
        assert!(close(same.degrees_per_count_f64(), 0.028, 1e-15));
        // 1600 DPI halves the distance.
        assert!(close(
            valorant.cm_per_360(1600.0).expect("dpi"),
            914.4 / 44.8,
            1e-10
        ));
    }

    #[test]
    fn from_cm_per_360_inverts_cm_per_360() {
        let sens = Sensitivity::from_cm_per_360(40.821_428_571_428_57, 800.0).expect("valid");
        assert!(close(sens.valorant_sens(), 0.4, 1e-12));
        let sens = Sensitivity::from_cm_per_360(30.0, 400.0).expect("valid");
        assert!(close(sens.cm_per_360(400.0).expect("dpi"), 30.0, 1e-12));
        assert!(
            close(sens.degrees_per_count_f64(), 0.0762, 1e-15),
            "360 × 2.54 / 12000"
        );
    }

    #[test]
    fn rejects_nonsense() {
        assert_eq!(
            Sensitivity::valorant(0.0),
            Err(SensitivityError::NotPositive(0.0))
        );
        assert!(Sensitivity::cs2(-1.0).is_err());
        assert!(Sensitivity::from_degrees_per_count(f64::NAN).is_err());
        assert!(
            Sensitivity::from_degrees_per_count(1e-60).is_err(),
            "0 as f32"
        );
        assert_eq!(
            Sensitivity::from_cm_per_360(40.0, 0.0),
            Err(SensitivityError::BadDpi(0.0))
        );
        let sens = Sensitivity::valorant(1.0).expect("valid");
        assert!(sens.cm_per_360(f64::INFINITY).is_err());
        assert_eq!(
            SensitivityError::BadDpi(-5.0).to_string(),
            "mouse DPI must be a finite number greater than 0, found -5"
        );
    }

    #[test]
    fn settings_parse_from_ron() {
        let err = ferro_core::from_ron::<SensitivitySetting>(
            "CmPer360(cm: 40.8, dpi: 800, dpl: 400)",
            "settings.ron",
        )
        .expect_err("unknown field");
        assert_eq!(err.found.as_deref(), Some("`dpl`"));
        let setting: SensitivitySetting =
            ferro_core::from_ron("CmPer360(cm: 40.8, dpi: 800)", "settings.ron").expect("valid");
        assert_eq!(
            setting,
            SensitivitySetting::CmPer360 {
                cm: 40.8,
                dpi: 800.0
            }
        );
        let sens = ferro_core::from_ron::<SensitivitySetting>("Valorant(0.4)", "settings.ron")
            .expect("valid")
            .resolve()
            .expect("positive");
        assert_eq!(sens, Sensitivity::valorant(0.4).expect("valid"));
        assert!(SensitivitySetting::DegreesPerCount(-1.0).resolve().is_err());
        let err = ferro_core::from_ron::<SensitivitySetting>("Quake(3.0)", "settings.ron")
            .expect_err("unknown game");
        assert_eq!(
            err.expected.as_deref(),
            Some("one of `Valorant`, `Cs2`, `DegreesPerCount`, `CmPer360`")
        );
    }

    #[test]
    fn serializes_as_degrees_per_count_and_checks_on_read() {
        let sens = Sensitivity::valorant(0.4).expect("valid");
        let text = ron::to_string(&sens).expect("ron");
        assert_eq!(text, format!("{:?}", 0.07_f64 * 0.4), "the exact f64");
        let back: Sensitivity = ferro_core::from_ron(&text, "a.ron").expect("valid");
        assert_eq!(back, sens, "bit for bit");
        assert_eq!(serde_json::to_string(&sens).expect("json"), text);
        let err = ferro_core::from_ron::<Sensitivity>("-0.5", "a.ron").expect_err("negative");
        assert!(
            err.message.contains("greater than 0, found -0.5"),
            "{}",
            err.message
        );
        let schema = serde_json::to_value(schemars::schema_for!(Sensitivity)).expect("json");
        assert_eq!(schema["type"], "number");
    }
}
