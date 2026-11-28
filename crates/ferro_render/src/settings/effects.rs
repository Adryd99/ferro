//! Settings of the screen-space effects: ambient occlusion (ADR-0103) and bloom (ADR-0104).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::check_range;
use crate::error::RenderError;

/// Smallest and largest SSAO radius, in meters.
const SSAO_RADIUS_RANGE: (f32, f32) = (0.05, 5.0);
/// Largest SSAO exponent.
const MAX_SSAO_INTENSITY: f32 = 4.0;
/// Largest bloom intensity.
const MAX_BLOOM_INTENSITY: f32 = 4.0;
/// Largest bloom threshold, in exposed radiance.
const MAX_BLOOM_THRESHOLD: f32 = 64.0;

/// Screen-space ambient occlusion: simplified GTAO at half resolution with a bilateral blur,
/// darkening the indirect light only (design §6, ADR-0103).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SsaoSettings {
    /// Reach of the occlusion in meters, 0.05 to 5.
    pub radius: f32,
    /// Exponent of the occlusion, 0 to 4: 0 switches it off, 1 is the plain GTAO term, higher
    /// values darken creases more.
    pub intensity: f32,
}

impl Default for SsaoSettings {
    fn default() -> Self {
        Self {
            radius: 0.5,
            intensity: 1.0,
        }
    }
}

impl SsaoSettings {
    /// No ambient occlusion from the screen.
    pub fn disabled() -> Self {
        Self {
            intensity: 0.0,
            ..Self::default()
        }
    }

    /// Whether the occlusion is computed at all.
    pub(crate) fn is_enabled(&self) -> bool {
        self.intensity > 0.0
    }

    /// Fails with the offending field if a value is out of range.
    pub fn validate(&self) -> Result<(), RenderError> {
        let (min, max) = SSAO_RADIUS_RANGE;
        check_range("ssao.radius", self.radius, min, max)?;
        check_range("ssao.intensity", self.intensity, 0.0, MAX_SSAO_INTENSITY)
    }
}

/// Bloom: a dual-filter blur of the bright parts of the image, added before the tonemapper
/// (design §6, ADR-0104). Light by default: only radiance above `threshold` spreads.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BloomSettings {
    /// How much of the blurred bright light is added, 0 to 4 (0 switches bloom off).
    pub intensity: f32,
    /// Exposed radiance where bloom starts, 0 to 64 (1 is the display white before the curve).
    pub threshold: f32,
    /// Softness of the threshold as a fraction of it, 0 to 1: bloom fades in between
    /// `threshold * (1 - knee)` and `threshold * (1 + knee)`.
    pub knee: f32,
}

impl Default for BloomSettings {
    fn default() -> Self {
        Self {
            intensity: 0.1,
            threshold: 1.0,
            knee: 0.5,
        }
    }
}

impl BloomSettings {
    /// No bloom.
    pub fn disabled() -> Self {
        Self {
            intensity: 0.0,
            ..Self::default()
        }
    }

    /// Whether the bloom chain runs at all.
    pub(crate) fn is_enabled(&self) -> bool {
        self.intensity > 0.0
    }

    /// Fails with the offending field if a value is out of range.
    pub fn validate(&self) -> Result<(), RenderError> {
        check_range("bloom.intensity", self.intensity, 0.0, MAX_BLOOM_INTENSITY)?;
        check_range("bloom.threshold", self.threshold, 0.0, MAX_BLOOM_THRESHOLD)?;
        check_range("bloom.knee", self.knee, 0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{BloomSettings, SsaoSettings};
    use crate::error::RenderError;

    fn field(result: Result<(), RenderError>) -> &'static str {
        match result {
            Err(RenderError::InvalidSettings { field, .. }) => field,
            other => panic!("expected invalid settings, got {other:?}"),
        }
    }

    #[test]
    fn effect_settings_are_checked() {
        assert!(SsaoSettings::default().validate().is_ok());
        assert!(SsaoSettings::default().is_enabled());
        assert!(!SsaoSettings::disabled().is_enabled());
        let ssao = SsaoSettings {
            radius: 0.0,
            ..SsaoSettings::default()
        };
        assert_eq!(field(ssao.validate()), "ssao.radius");
        let ssao = SsaoSettings {
            intensity: f32::NAN,
            ..SsaoSettings::default()
        };
        assert_eq!(field(ssao.validate()), "ssao.intensity");

        assert!(BloomSettings::default().validate().is_ok());
        assert!(!BloomSettings::disabled().is_enabled());
        let bloom = BloomSettings {
            knee: 1.5,
            ..BloomSettings::default()
        };
        assert_eq!(field(bloom.validate()), "bloom.knee");
        let bloom = BloomSettings {
            threshold: -1.0,
            ..BloomSettings::default()
        };
        let err = bloom.validate().expect_err("negative threshold");
        assert_eq!(
            err.to_string(),
            "render settings: field `bloom.threshold`: expected a value between 0 and 64, \
             found -1"
        );
    }
}
