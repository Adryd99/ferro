//! Local lights of a scene (ADR-0100, ADR-0110): point and spot lights placed by the entity's
//! `Transform`, in the units of the sun (`color × intensity` is the irradiance at 1 m).

use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::limits::{Checks, FieldIssue};

/// Largest spot cone half-angle, in degrees (exclusive), as in the renderer (ADR-0100).
pub const MAX_SPOT_ANGLE_DEGREES: f32 = 90.0;

/// A light radiating equally in every direction from the entity's position up to `range`:
/// `"PointLight": (color: (1, 0.8, 0.6), intensity: 20, range: 8)`. The defaults are those of
/// the renderer.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PointLight {
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`: the irradiance at 1 m, in the units of the sun.
    pub intensity: f32,
    /// Distance in meters where the light fades to zero (> 0).
    pub range: f32,
}

impl Default for PointLight {
    /// A white light of intensity 10 reaching 10 m.
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 10.0,
            range: 10.0,
        }
    }
}

impl PointLight {
    /// Every field outside its valid range, in field order (the limits of ADR-0100).
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        common(&mut checks, self.color, self.intensity, self.range);
        checks.finish()
    }
}

/// A point light restricted to a cone along the entity's -Z (its forward, like a camera; a
/// ceiling spot has `pitch_deg: -90`): full light up to `inner_angle_degrees` from the axis,
/// fading to zero at `outer_angle_degrees` (half-angles of the cone).
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SpotLight {
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`: the irradiance at 1 m on the axis, in the units of the sun.
    pub intensity: f32,
    /// Distance in meters where the light fades to zero (> 0).
    pub range: f32,
    /// Half-angle of the fully lit cone, in degrees (0 to `outer_angle_degrees`).
    pub inner_angle_degrees: f32,
    /// Half-angle where the light reaches zero, in degrees (above 0, below 90).
    pub outer_angle_degrees: f32,
}

impl Default for SpotLight {
    /// A white spot of intensity 10 reaching 10 m, with a cone of 25° to 35°.
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 10.0,
            range: 10.0,
            inner_angle_degrees: 25.0,
            outer_angle_degrees: 35.0,
        }
    }
}

impl SpotLight {
    /// Every field outside its valid range, in field order (the limits of ADR-0100).
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        common(&mut checks, self.color, self.intensity, self.range);
        let (inner, outer) = (self.inner_angle_degrees, self.outer_angle_degrees);
        checks.require_related(
            "inner_angle_degrees",
            "outer_angle_degrees",
            inner >= 0.0 && inner <= outer,
            "degrees between 0 and `outer_angle_degrees`",
            format_args!("{inner} (`outer_angle_degrees` is {outer})"),
        );
        checks.require(
            "outer_angle_degrees",
            outer > 0.0 && outer < MAX_SPOT_ANGLE_DEGREES,
            "degrees above 0 and below 90",
            outer,
        );
        checks.finish()
    }
}

/// The checks every light has: color, intensity and range.
fn common(checks: &mut Checks, color: [f32; 3], intensity: f32, range: f32) {
    checks.color("color", color);
    checks.non_negative("intensity", intensity);
    checks.require(
        "range",
        range.is_finite() && range > 0.0,
        "a finite distance > 0",
        range,
    );
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::{PointLight, SpotLight};

    #[test]
    fn defaults_mirror_the_renderer_lights() {
        // Same values as `ferro_render::{PointLight, SpotLight}::default()` (ADR-0100).
        let point: PointLight = RonSlice::document("s.ron", "()").parse().expect("defaults");
        assert_eq!(point, PointLight::default());
        assert_eq!(
            (point.color, point.intensity, point.range),
            ([1.0; 3], 10.0, 10.0)
        );
        let spot = SpotLight::default();
        assert_eq!(
            (spot.inner_angle_degrees, spot.outer_angle_degrees),
            (25.0, 35.0)
        );
        assert!(point.issues().is_empty() && spot.issues().is_empty());
    }

    #[test]
    fn out_of_range_fields_are_listed() {
        let point = PointLight {
            color: [1.0, -0.1, 0.0],
            intensity: f32::INFINITY,
            range: 0.0,
        };
        let fields: Vec<&str> = point.issues().iter().map(|issue| issue.field).collect();
        assert_eq!(fields, ["color", "intensity", "range"]);
        let spot = SpotLight {
            inner_angle_degrees: 40.0,
            outer_angle_degrees: 90.0,
            ..SpotLight::default()
        };
        let issues = spot.issues();
        let fields: Vec<&str> = issues.iter().map(|issue| issue.field).collect();
        assert_eq!(
            fields,
            ["outer_angle_degrees"],
            "40 <= 90, but 90 is too wide"
        );
        let narrow = SpotLight {
            inner_angle_degrees: 30.0,
            outer_angle_degrees: 20.0,
            ..SpotLight::default()
        };
        assert_eq!(narrow.issues()[0].field, "inner_angle_degrees");
        assert_eq!(narrow.issues()[0].related, Some("outer_angle_degrees"));
        assert_eq!(narrow.issues()[0].found, "30 (`outer_angle_degrees` is 20)");
        let nan = SpotLight {
            inner_angle_degrees: f32::NAN,
            ..SpotLight::default()
        };
        assert_eq!(nan.issues()[0].field, "inner_angle_degrees");
    }

    #[test]
    fn a_partial_light_takes_the_other_defaults() {
        let spot: SpotLight =
            RonSlice::document("s.ron", "(intensity: 40, outer_angle_degrees: 50)")
                .parse()
                .expect("valid");
        assert_eq!(spot.intensity, 40.0);
        assert_eq!(spot.outer_angle_degrees, 50.0);
        assert_eq!(spot.inner_angle_degrees, 25.0);
        assert_eq!(spot.range, 10.0);
    }
}
