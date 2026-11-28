//! The transform of an entity as written in scene and prefab files (ADR-0094):
//! `transform: (pos: (8, 0, 4), yaw_deg: 180, scale: 2)`.

use std::borrow::Cow;
use std::fmt;

use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// Position, orientation and scale of an entity in a content file. Every field is optional;
/// integers are accepted where numbers are expected (`pos: (0, 0, 0)`).
///
/// The orientation is either a quaternion (`rotation`) or the angles that are written, in
/// degrees, composed as `yaw · pitch · roll`: yaw turns around +Y (0 looks along -Z, positive
/// turns from -Z towards -X, as `Transform::from_yaw_degrees`), then pitch around the entity's
/// X axis (positive looks up), then roll around its Z axis (positive tilts the top towards -X).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransformDesc {
    /// Position in meters, `(x, y, z)`; the origin when omitted.
    #[serde(default)]
    pub pos: [f32; 3],
    /// Turn around +Y in degrees: 0 looks along -Z, positive turns towards -X.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw_deg: Option<f32>,
    /// Tilt around the entity's X axis in degrees, after the yaw: positive looks up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch_deg: Option<f32>,
    /// Tilt around the entity's Z axis in degrees, after yaw and pitch: positive tilts the top
    /// towards -X.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roll_deg: Option<f32>,
    /// Orientation as a quaternion `(x, y, z, w)` instead of the angles; it is normalized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
    /// Scale: one number for all axes (`2`) or one per axis (`(20, 1, 20)`); 1 when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<Scale>,
}

/// Why a [`TransformDesc`] does not describe a transform.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransformError {
    /// `rotation` is written together with one of the angles.
    #[error(
        "the rotation is given twice: `rotation` and `{angle}`; write either the quaternion or \
         the angles"
    )]
    RotationTwice {
        /// The first angle written (`yaw_deg`, `pitch_deg` or `roll_deg`).
        angle: &'static str,
    },
    /// The quaternion has no direction (zero length).
    #[error("`rotation` must be a non-zero quaternion (x, y, z, w), found {found}")]
    ZeroRotation {
        /// The quaternion as written.
        found: String,
    },
    /// A value is infinite or NaN.
    #[error("`{field}` must be finite, found {found}")]
    NotFinite {
        /// The field (`pos`, `yaw_deg`, ...).
        field: &'static str,
        /// The value as written.
        found: String,
    },
}

impl TransformError {
    /// The field of the transform the error is about.
    pub fn field(&self) -> &'static str {
        match self {
            Self::RotationTwice { .. } | Self::ZeroRotation { .. } => "rotation",
            Self::NotFinite { field, .. } => field,
        }
    }

    /// What a valid value of [`TransformError::field`] looks like.
    pub fn expected(&self) -> &'static str {
        match self {
            Self::RotationTwice { .. } => "either `rotation` or the angles",
            Self::ZeroRotation { .. } => "a non-zero quaternion (x, y, z, w)",
            Self::NotFinite { .. } => "finite numbers",
        }
    }

    /// What was found instead.
    pub fn found(&self) -> String {
        match self {
            Self::RotationTwice { angle } => format!("`rotation` and `{angle}`"),
            Self::ZeroRotation { found } | Self::NotFinite { found, .. } => found.clone(),
        }
    }
}

impl TransformDesc {
    /// The transform this describes. Angles are composed with glam's `libm` trigonometry, so
    /// the result is the same on every platform.
    pub fn to_transform(&self) -> Result<Transform, TransformError> {
        finite("pos", &self.pos)?;
        let angles = [
            ("yaw_deg", self.yaw_deg),
            ("pitch_deg", self.pitch_deg),
            ("roll_deg", self.roll_deg),
        ];
        for (field, angle) in angles {
            if let Some(angle) = angle {
                finite(field, &[angle])?;
            }
        }
        let rotation = match self.rotation {
            Some(quaternion) => {
                if let Some((angle, _)) = angles.iter().find(|(_, angle)| angle.is_some()) {
                    return Err(TransformError::RotationTwice { angle });
                }
                finite("rotation", &quaternion)?;
                let rotation = Quat::from_array(quaternion);
                if rotation.length_squared() <= f32::MIN_POSITIVE {
                    return Err(TransformError::ZeroRotation {
                        found: format!("{quaternion:?}"),
                    });
                }
                rotation.normalize()
            }
            None => compose_angles(self.yaw_deg, self.pitch_deg, self.roll_deg),
        };
        let scale = match self.scale {
            None => Vec3::ONE,
            Some(scale) => {
                let axes = scale.axes();
                finite("scale", &axes)?;
                Vec3::from_array(axes)
            }
        };
        Ok(Transform {
            translation: Vec3::from_array(self.pos),
            rotation,
            scale,
        })
    }
}

/// `yaw · pitch · roll`, multiplying only the angles that are written (a lone yaw gives exactly
/// `Transform::from_yaw_degrees`).
fn compose_angles(yaw: Option<f32>, pitch: Option<f32>, roll: Option<f32>) -> Quat {
    let turns = [
        yaw.map(|deg| Quat::from_rotation_y(deg.to_radians())),
        pitch.map(|deg| Quat::from_rotation_x(deg.to_radians())),
        roll.map(|deg| Quat::from_rotation_z(deg.to_radians())),
    ];
    turns
        .into_iter()
        .flatten()
        .reduce(|total, turn| total * turn)
        .unwrap_or(Quat::IDENTITY)
}

fn finite(field: &'static str, values: &[f32]) -> Result<(), TransformError> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        let found = match values {
            [single] => single.to_string(),
            many => format!("{many:?}"),
        };
        Err(TransformError::NotFinite { field, found })
    }
}

/// The scale of a [`TransformDesc`]: written as one number for all axes or as `(x, y, z)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    /// The same factor on every axis.
    Uniform(f32),
    /// One factor per axis.
    Axes([f32; 3]),
}

impl Scale {
    /// The factor of each axis.
    pub fn axes(self) -> [f32; 3] {
        match self {
            Self::Uniform(factor) => [factor; 3],
            Self::Axes(axes) => axes,
        }
    }
}

impl Serialize for Scale {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Uniform(factor) => serializer.serialize_f32(*factor),
            Self::Axes(axes) => axes.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Scale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ScaleVisitor)
    }
}

/// Reads a number (uniform) or three numbers. A number reaches the visitor as written by the
/// format (`f64` for RON decimals that are not exact `f32`s) and is rounded to `f32`.
struct ScaleVisitor;

impl<'de> Visitor<'de> for ScaleVisitor {
    type Value = Scale;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a number (uniform scale) or three numbers (x, y, z)")
    }

    #[allow(clippy::cast_possible_truncation)]
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Scale, E> {
        Ok(Scale::Uniform(value as f32))
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Scale, E> {
        Ok(Scale::Uniform(value as f32))
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Scale, E> {
        Ok(Scale::Uniform(value as f32))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Scale, A::Error> {
        let mut axes = [0.0; 3];
        for (index, axis) in axes.iter_mut().enumerate() {
            *axis = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(de::Error::invalid_length(4, &self));
        }
        Ok(Scale::Axes(axes))
    }
}

impl JsonSchema for Scale {
    fn schema_name() -> Cow<'static, str> {
        "Scale".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "One number for all axes, or one per axis (x, y, z).",
            "anyOf": [
                {"type": "number"},
                {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Quat, Vec3};
    use ferro_core::{RonSlice, Transform};

    use super::{Scale, TransformDesc, TransformError};

    fn parse(text: &str) -> TransformDesc {
        RonSlice::document("t.ron", text)
            .parse()
            .unwrap_or_else(|err| panic!("{text}: {err}"))
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        a.abs_diff_eq(b, 1e-5)
    }

    #[test]
    fn integers_positions_and_uniform_or_axis_scales() {
        let desc = parse("(pos: (0, 0, 0), scale: (20, 1, 20))");
        assert_eq!(desc.scale, Some(Scale::Axes([20.0, 1.0, 20.0])));
        let t = desc.to_transform().expect("valid");
        assert_eq!(t.scale, Vec3::new(20.0, 1.0, 20.0));
        assert_eq!(t.rotation, Quat::IDENTITY);
        let uniform = parse("(scale: 0.5)").to_transform().expect("valid");
        assert_eq!(uniform.scale, Vec3::splat(0.5));
        assert_eq!(parse("(scale: 2)").scale, Some(Scale::Uniform(2.0)));
        assert_eq!(parse("()").to_transform(), Ok(Transform::IDENTITY));
        let err = RonSlice::document("t.ron", "(scale: (1, 2))")
            .parse::<TransformDesc>()
            .expect_err("two axes");
        assert!(err.message.contains("three numbers"), "{}", err.message);
    }

    #[test]
    fn a_lone_yaw_is_exactly_from_yaw_degrees() {
        let t = parse("(pos: (8, 0, 4), yaw_deg: 180)")
            .to_transform()
            .expect("valid");
        assert_eq!(t.rotation, Transform::from_yaw_degrees(180.0).rotation);
        assert_eq!(t.translation, Vec3::new(8.0, 0.0, 4.0));
        assert!(close(t.forward(), Vec3::Z), "yaw 180 looks along +Z");
        let left = parse("(yaw_deg: 90)").to_transform().expect("valid");
        assert!(
            close(left.forward(), Vec3::NEG_X),
            "positive yaw turns left"
        );
    }

    #[test]
    fn angles_compose_as_yaw_then_pitch_then_roll() {
        let up = parse("(pitch_deg: 90)").to_transform().expect("valid");
        assert!(close(up.forward(), Vec3::Y), "positive pitch looks up");
        let rolled = parse("(roll_deg: 90)").to_transform().expect("valid");
        assert!(
            close(rolled.up(), Vec3::NEG_X),
            "positive roll tilts the top to -X"
        );
        let both = parse("(yaw_deg: 90, pitch_deg: 45)")
            .to_transform()
            .expect("valid");
        let expected =
            Quat::from_rotation_y(90_f32.to_radians()) * Quat::from_rotation_x(45_f32.to_radians());
        assert_eq!(both.rotation, expected);
        assert!(both.forward().y > 0.7 && both.forward().x < -0.7);
    }

    #[test]
    fn quaternions_are_normalized_and_exclusive_with_angles() {
        let t = parse("(rotation: (0, 2, 0, 0))")
            .to_transform()
            .expect("valid");
        assert_eq!(t.rotation, Quat::from_xyzw(0.0, 1.0, 0.0, 0.0));
        assert_eq!(
            parse("(rotation: (0, 0, 0, 1), roll_deg: 5)").to_transform(),
            Err(TransformError::RotationTwice { angle: "roll_deg" })
        );
        let zero = parse("(rotation: (0, 0, 0, 0))")
            .to_transform()
            .expect_err("no direction");
        assert_eq!(zero.field(), "rotation");
        let nan = parse("(pos: (0, NaN, 0))").to_transform().expect_err("NaN");
        assert_eq!(nan.field(), "pos");
        assert_eq!(
            parse("(yaw_deg: inf)")
                .to_transform()
                .map_err(|e| e.field()),
            Err("yaw_deg")
        );
    }

    #[test]
    fn unknown_fields_are_errors_with_a_suggestion() {
        let err = RonSlice::document("t.ron", "(pos: (0, 0, 0), yaw_dg: 90)")
            .parse::<TransformDesc>()
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("yaw_dg"));
        assert_eq!((err.line, err.column), (Some(1), Some(18)));
        assert!(
            err.message.contains("did you mean `yaw_deg`?"),
            "{}",
            err.message
        );
    }

    #[test]
    fn json_input_and_schema() {
        let desc: TransformDesc =
            serde_json::from_str(r#"{"pos":[1,2,3],"scale":[1,2,3]}"#).expect("json");
        assert_eq!(desc.scale, Some(Scale::Axes([1.0, 2.0, 3.0])));
        let uniform: TransformDesc = serde_json::from_str(r#"{"scale":3}"#).expect("json");
        assert_eq!(uniform.scale, Some(Scale::Uniform(3.0)));
        let schema = schemars::schema_for!(TransformDesc);
        let properties = &schema.as_value()["properties"];
        assert!(properties["yaw_deg"].is_object());
        assert!(properties["scale"].is_object());
        assert_eq!(
            serde_json::to_value(Scale::Uniform(2.0)).expect("json"),
            serde_json::json!(2.0)
        );
    }
}
