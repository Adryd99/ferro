//! Cameras of a scene (design §6, ADR-0110): a perspective view from an entity, looking along
//! the -Z of its `Transform`.

use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::limits::{Checks, FieldIssue};

/// A perspective camera at the entity's `Transform`, looking along its -Z with +Y up (the scale
/// is ignored): `"Camera": ()` for the defaults, `"Camera": (fov_y_degrees: 90, primary: true)`.
/// The defaults are those of the renderer's camera.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    /// Vertical field of view in degrees, between 0 and 180 (exclusive).
    pub fov_y_degrees: f32,
    /// Distance of the near plane in meters (> 0).
    pub near: f32,
    /// Distance of the far plane in meters (> `near`).
    pub far: f32,
    /// The camera used when none is named (`--camera`); with several, the first marked one in
    /// entity order. Without any, the first camera in entity order is used.
    pub primary: bool,
}

impl Default for Camera {
    /// 70° vertical field of view, 5 cm to 1 km, not primary.
    fn default() -> Self {
        Self {
            fov_y_degrees: 70.0,
            near: 0.05,
            far: 1000.0,
            primary: false,
        }
    }
}

impl Camera {
    /// Every field outside its valid range, in field order: the limits of the renderer's
    /// `Camera::validate`.
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        let fov = self.fov_y_degrees;
        checks.require(
            "fov_y_degrees",
            fov.is_finite() && fov > 0.0 && fov < 180.0,
            "degrees between 0 and 180 (exclusive)",
            fov,
        );
        checks.require(
            "near",
            self.near.is_finite() && self.near > 0.0,
            "a finite distance > 0",
            self.near,
        );
        checks.require_related(
            "far",
            "near",
            self.far.is_finite() && self.far > self.near,
            "a finite distance greater than `near`",
            format_args!("{} (`near` is {})", self.far, self.near),
        );
        checks.finish()
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::Camera;

    #[test]
    fn an_empty_camera_has_the_renderer_defaults() {
        let camera: Camera = RonSlice::document("s.ron", "()").parse().expect("defaults");
        assert_eq!(camera, Camera::default());
        // Same values as `ferro_render::Camera::default()` (ADR-0110).
        assert_eq!(
            (camera.fov_y_degrees, camera.near, camera.far),
            (70.0, 0.05, 1000.0)
        );
        assert!(!camera.primary);
        assert!(camera.issues().is_empty());
        let marked: Camera = RonSlice::document("s.ron", "(fov_y_degrees: 90, primary: true)")
            .parse()
            .expect("valid");
        assert_eq!(marked.fov_y_degrees, 90.0);
        assert!(marked.primary);
    }

    #[test]
    fn out_of_range_fields_are_listed() {
        let camera = Camera {
            fov_y_degrees: 180.0,
            near: 2.0,
            far: 1.0,
            primary: false,
        };
        let issues = camera.issues();
        let fields: Vec<&str> = issues.iter().map(|issue| issue.field).collect();
        assert_eq!(fields, ["fov_y_degrees", "far"]);
        assert_eq!(issues[1].related, Some("near"), "far is compared with near");
        assert_eq!(issues[1].found, "1 (`near` is 2)");
        assert_eq!(issues[0].related, None);
        let broken = Camera {
            near: f32::NAN,
            ..Camera::default()
        };
        let issues = broken.issues();
        assert_eq!(issues[0].field, "near");
        assert_eq!(issues[0].found, "NaN");
        assert_eq!(
            issues.len(),
            2,
            "far is not greater than a NaN near: {issues:?}"
        );
    }

    #[test]
    fn typos_are_errors() {
        let err = RonSlice::document("s.ron", "(fov: 90)")
            .parse::<Camera>()
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("fov"));
    }
}
