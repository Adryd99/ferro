//! Sun shadow settings: cascaded shadow maps with PCF (design §6, ADR-0029).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{check_range, invalid};
use crate::error::RenderError;

/// Most shadow cascades (ADR-0029).
pub(crate) const MAX_CASCADES: u32 = 4;
/// Smallest and largest side of a cascade's shadow map, in texels.
const SHADOW_RESOLUTION_RANGE: (u32, u32) = (256, 4096);
/// Largest PCF radius, in texels.
pub(crate) const MAX_SOFTNESS: f32 = 4.0;
/// Largest normal and depth bias, in texels.
const MAX_BIAS: f32 = 8.0;

/// Sun shadows: cascaded shadow maps with PCF (design §6, ADR-0029). `color`, `intensity` and
/// `softness` are style parameters (design §2, ADR-0105); the rest trades quality for speed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ShadowSettings {
    /// Whether the sun casts shadows at all.
    pub enabled: bool,
    /// Number of cascades, 1 to 4.
    pub cascades: u32,
    /// Side of each cascade's shadow map in texels: a power of two from 256 to 4096.
    pub resolution: u32,
    /// Distance from the camera covered by the cascades, in meters (> 0); beyond it nothing is
    /// shadowed, with a fade over the last 10%.
    pub distance: f32,
    /// Blend between uniform (0) and logarithmic (1) cascade splits.
    pub split_lambda: f32,
    /// PCF radius in texels (0 to 4): width of the soft shadow edge.
    pub softness: f32,
    /// Offset of the receiver along its normal, in texels (0 to 8): removes acne on slopes.
    pub normal_bias: f32,
    /// Offset of the receiver towards the sun, in texels (0 to 8).
    pub depth_bias: f32,
    /// Linear RGB tint of the sunlight left in full shadow (style; black is physical).
    pub color: [f32; 3],
    /// How much of the sun a full shadow removes, 0 to 1 (style; 1 is physical, lower values
    /// give lighter shadows).
    pub intensity: f32,
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            cascades: MAX_CASCADES,
            resolution: 2048,
            distance: 60.0,
            split_lambda: 0.8,
            softness: 1.0,
            normal_bias: 1.5,
            depth_bias: 1.0,
            color: [0.0; 3],
            intensity: 1.0,
        }
    }
}

impl ShadowSettings {
    /// Shadows switched off (the other fields keep their defaults).
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// Number of cascades actually rendered: 0 when shadows are off.
    pub(crate) fn active_cascades(&self) -> u32 {
        if self.enabled { self.cascades } else { 0 }
    }

    /// Fails with the offending field if a value is out of range.
    pub fn validate(&self) -> Result<(), RenderError> {
        if !(1..=MAX_CASCADES).contains(&self.cascades) {
            return Err(invalid(
                "shadows.cascades",
                format!("between 1 and {MAX_CASCADES}"),
                self.cascades.to_string(),
            ));
        }
        let (min, max) = SHADOW_RESOLUTION_RANGE;
        if !(self.resolution.is_power_of_two() && (min..=max).contains(&self.resolution)) {
            return Err(invalid(
                "shadows.resolution",
                format!("a power of two between {min} and {max}"),
                self.resolution.to_string(),
            ));
        }
        if !(self.distance.is_finite() && self.distance > 0.0) {
            return Err(invalid(
                "shadows.distance",
                "a finite distance > 0".to_owned(),
                self.distance.to_string(),
            ));
        }
        check_range("shadows.split_lambda", self.split_lambda, 0.0, 1.0)?;
        check_range("shadows.softness", self.softness, 0.0, MAX_SOFTNESS)?;
        check_range("shadows.normal_bias", self.normal_bias, 0.0, MAX_BIAS)?;
        check_range("shadows.depth_bias", self.depth_bias, 0.0, MAX_BIAS)?;
        check_range("shadows.intensity", self.intensity, 0.0, 1.0)?;
        if let Some(channel) = self
            .color
            .iter()
            .position(|c| !(c.is_finite() && *c >= 0.0))
        {
            return Err(invalid(
                "shadows.color",
                "finite values >= 0".to_owned(),
                format!("{} in channel {channel}", self.color[channel]),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::ShadowSettings;
    use crate::error::RenderError;
    use crate::settings::RenderSettings;

    fn shadow_field(shadows: ShadowSettings) -> &'static str {
        match shadows.validate() {
            Err(RenderError::InvalidSettings { field, .. }) => field,
            other => panic!("expected invalid settings, got {other:?}"),
        }
    }

    #[test]
    fn shadow_settings_are_checked() {
        let base = ShadowSettings::default();
        assert!(base.validate().is_ok());
        assert_eq!(base.active_cascades(), 4);
        assert_eq!(ShadowSettings::disabled().active_cascades(), 0);
        let cases = [
            (
                ShadowSettings {
                    cascades: 0,
                    ..base.clone()
                },
                "shadows.cascades",
            ),
            (
                ShadowSettings {
                    cascades: 5,
                    ..base.clone()
                },
                "shadows.cascades",
            ),
            (
                ShadowSettings {
                    resolution: 1000,
                    ..base.clone()
                },
                "shadows.resolution",
            ),
            (
                ShadowSettings {
                    resolution: 8192,
                    ..base.clone()
                },
                "shadows.resolution",
            ),
            (
                ShadowSettings {
                    distance: 0.0,
                    ..base.clone()
                },
                "shadows.distance",
            ),
            (
                ShadowSettings {
                    split_lambda: 1.5,
                    ..base.clone()
                },
                "shadows.split_lambda",
            ),
            (
                ShadowSettings {
                    softness: f32::NAN,
                    ..base.clone()
                },
                "shadows.softness",
            ),
            (
                ShadowSettings {
                    intensity: -0.1,
                    ..base.clone()
                },
                "shadows.intensity",
            ),
            (
                ShadowSettings {
                    color: [0.1, -1.0, 0.0],
                    ..base.clone()
                },
                "shadows.color",
            ),
        ];
        for (shadows, field) in cases {
            assert_eq!(shadow_field(shadows), field);
        }
        let settings = RenderSettings {
            shadows: ShadowSettings {
                depth_bias: 9.0,
                ..base
            },
            ..RenderSettings::default()
        };
        let err = settings.validate().expect_err("bias out of range");
        assert_eq!(
            err.to_string(),
            "render settings: field `shadows.depth_bias`: expected a value between 0 and 8, \
             found 9"
        );
    }
}
