//! Range checks of the engine's content components (cameras, lights and highlights, ADR-0110,
//! ADR-0113; particle emitters, decals and shot effects, ADR-0154, ADR-0155): every value
//! outside its limits is reported with the field, what a valid value looks like and what was
//! found, so the loader can point at it in the file.

use std::fmt;

use ferro_ecs::Component;
use serde_json::Value;

use crate::camera::Camera;
use crate::decal::Decal;
use crate::highlight::Highlight;
use crate::light::{PointLight, SpotLight};
use crate::particle::ParticleEmitter;
use crate::shot::ShotEffects;

/// A field of a content value outside its valid range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldIssue {
    /// Field path inside the value (`fov_y_degrees`, `color`).
    pub field: &'static str,
    /// The other field the limit compares `field` with (`near` for `far > near`), if any:
    /// writing either one can break it.
    pub related: Option<&'static str>,
    /// What a valid value looks like.
    pub expected: &'static str,
    /// The value found (with the related field's value, if any).
    pub found: String,
}

/// Collects the issues of one value, in field order.
#[derive(Debug, Default)]
pub(crate) struct Checks {
    issues: Vec<FieldIssue>,
}

impl Checks {
    /// Records an issue for `field` unless `valid`.
    pub(crate) fn require(
        &mut self,
        field: &'static str,
        valid: bool,
        expected: &'static str,
        found: impl fmt::Display,
    ) {
        self.push(field, None, valid, expected, found);
    }

    /// Records an issue for `field` unless `valid`, for a limit that compares it with the
    /// field `related` (`far > near`); `found` should show both values.
    pub(crate) fn require_related(
        &mut self,
        field: &'static str,
        related: &'static str,
        valid: bool,
        expected: &'static str,
        found: impl fmt::Display,
    ) {
        self.push(field, Some(related), valid, expected, found);
    }

    /// Records the issue unless `valid`.
    fn push(
        &mut self,
        field: &'static str,
        related: Option<&'static str>,
        valid: bool,
        expected: &'static str,
        found: impl fmt::Display,
    ) {
        if !valid {
            self.issues.push(FieldIssue {
                field,
                related,
                expected,
                found: found.to_string(),
            });
        }
    }

    /// Records an issue for the color `field` unless every channel is finite and not negative.
    pub(crate) fn color(&mut self, field: &'static str, color: [f32; 3]) {
        let valid = color.iter().all(|c| is_non_negative(*c));
        self.require(field, valid, "finite values >= 0", format!("{color:?}"));
    }

    /// Records an issue for `field` unless `value` is finite and not negative.
    pub(crate) fn non_negative(&mut self, field: &'static str, value: f32) {
        self.require(field, is_non_negative(value), "a finite value >= 0", value);
    }

    /// The issues found.
    pub(crate) fn finish(self) -> Vec<FieldIssue> {
        self.issues
    }
}

fn is_non_negative(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}

/// The range issues of `value`, the registry's JSON form of the component `component`, for the
/// components that have limits (`Camera`, `PointLight`, `SpotLight`, `Highlight`,
/// `ParticleEmitter`, `Decal`, `ShotEffects`); `None` for the others or a value that is not of
/// the component's type (the registry reports that).
pub fn component_issues(component: &str, value: &Value) -> Option<Vec<FieldIssue>> {
    fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> Option<T> {
        serde_json::from_value(value.clone()).ok()
    }
    match component {
        Camera::NAME => parse::<Camera>(value).map(|camera| camera.issues()),
        PointLight::NAME => parse::<PointLight>(value).map(|light| light.issues()),
        SpotLight::NAME => parse::<SpotLight>(value).map(|light| light.issues()),
        Highlight::NAME => parse::<Highlight>(value).map(|highlight| highlight.issues()),
        ParticleEmitter::NAME => parse::<ParticleEmitter>(value).map(|emitter| emitter.issues()),
        Decal::NAME => parse::<Decal>(value).map(|decal| decal.issues()),
        ShotEffects::NAME => parse::<ShotEffects>(value).map(|effects| effects.issues()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Checks, FieldIssue, component_issues};

    #[test]
    fn checks_name_the_field_and_the_value() {
        let mut checks = Checks::default();
        checks.non_negative("intensity", -1.0);
        checks.color("color", [0.5, f32::NAN, 1.0]);
        checks.require("range", true, "a distance > 0", 3.0);
        checks.require_related(
            "far",
            "near",
            false,
            "greater than `near`",
            "1 (`near` is 2)",
        );
        checks.require_related("inner", "outer", true, "at most `outer`", 3.0);
        assert_eq!(
            checks.finish(),
            [
                FieldIssue {
                    field: "intensity",
                    related: None,
                    expected: "a finite value >= 0",
                    found: "-1".to_owned()
                },
                FieldIssue {
                    field: "color",
                    related: None,
                    expected: "finite values >= 0",
                    found: "[0.5, NaN, 1.0]".to_owned()
                },
                FieldIssue {
                    field: "far",
                    related: Some("near"),
                    expected: "greater than `near`",
                    found: "1 (`near` is 2)".to_owned()
                }
            ]
        );
    }

    #[test]
    fn only_components_with_limits_are_checked() {
        let camera = component_issues("Camera", &json!({"fov_y_degrees": 200.0}));
        assert_eq!(
            camera.map(|issues| issues.iter().map(|i| i.field).collect::<Vec<_>>()),
            Some(vec!["fov_y_degrees"])
        );
        assert_eq!(component_issues("Camera", &json!({})), Some(Vec::new()));
        assert_eq!(component_issues("MeshRenderer", &json!({})), None);
        let decal = component_issues("Decal", &json!({"image": {"Cell": "Dirt"}, "opacity": 3}));
        assert_eq!(
            decal.map(|issues| issues.iter().map(|i| i.field).collect::<Vec<_>>()),
            Some(vec!["opacity"])
        );
        let shot = component_issues("ShotEffects", &json!({"hole": {"size": 0}}));
        assert_eq!(
            shot.map(|issues| issues.iter().map(|i| i.field).collect::<Vec<_>>()),
            Some(vec!["hole.size"])
        );
        let emitter = component_issues(
            "ParticleEmitter",
            &json!({"effect": "particles/a.ron", "start_delay": 1.0}),
        );
        assert_eq!(emitter, Some(Vec::new()));
        assert_eq!(
            component_issues("PointLight", &json!({"range": "far"})),
            None,
            "a value of the wrong type is the registry's to report"
        );
    }
}
