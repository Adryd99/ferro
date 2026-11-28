//! Position, rotation and scale of an entity.

use glam::{Mat4, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Position, rotation and scale in engine conventions: meters, +Y up, right-handed, a camera
/// or character looks along -Z. Serialized as `{translation: [x,y,z], rotation: [x,y,z,w],
/// scale: [x,y,z]}`; missing fields take their identity value, unknown fields (typos) are an
/// error.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    /// Position in meters.
    #[schemars(with = "[f32; 3]")]
    pub translation: Vec3,
    /// Orientation as a unit quaternion `[x, y, z, w]`.
    #[schemars(with = "[f32; 4]")]
    pub rotation: Quat,
    /// Non-uniform scale.
    #[schemars(with = "[f32; 3]")]
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    /// No translation, no rotation, unit scale.
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// A transform that only translates.
    pub fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    /// A transform that only rotates.
    pub fn from_rotation(rotation: Quat) -> Self {
        Self {
            rotation,
            ..Self::IDENTITY
        }
    }

    /// Rotation of `degrees` around +Y (positive turns from -Z towards -X, counter-clockwise
    /// seen from above).
    pub fn from_yaw_degrees(degrees: f32) -> Self {
        Self::from_rotation(Quat::from_rotation_y(degrees.to_radians()))
    }

    /// Returns a copy with a different scale.
    pub fn with_scale(self, scale: Vec3) -> Self {
        Self { scale, ..self }
    }

    /// Local-to-world matrix (scale, then rotation, then translation).
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Direction the entity faces (-Z rotated by the orientation).
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// Right-hand direction (+X rotated).
    pub fn right(&self) -> Vec3 {
        self.rotation * Vec3::X
    }

    /// Up direction (+Y rotated).
    pub fn up(&self) -> Vec3 {
        self.rotation * Vec3::Y
    }

    /// Maps a point from local to world space.
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        self.translation + self.rotation * (self.scale * point)
    }

    /// Composes `self` (parent) with `child` expressed in the parent's space.
    pub fn mul_transform(&self, child: &Self) -> Self {
        Self {
            translation: self.transform_point(child.translation),
            rotation: (self.rotation * child.rotation).normalize(),
            scale: self.scale * child.scale,
        }
    }

    /// Interpolates between two transforms (lerp for translation and scale, slerp for
    /// rotation). Used by the renderer between two ticks; never inside the simulation.
    pub fn interpolate(&self, other: &Self, alpha: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, alpha),
            rotation: self.rotation.slerp(other.rotation, alpha),
            scale: self.scale.lerp(other.scale, alpha),
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::Transform;

    fn close(a: Vec3, b: Vec3) -> bool {
        a.abs_diff_eq(b, 1e-5)
    }

    #[test]
    fn identity_and_directions() {
        let t = Transform::default();
        assert_eq!(t, Transform::IDENTITY);
        assert!(close(t.forward(), Vec3::NEG_Z));
        let turned = Transform::from_yaw_degrees(90.0);
        assert!(close(turned.forward(), Vec3::NEG_X));
        assert!(close(turned.right(), Vec3::NEG_Z));
    }

    #[test]
    fn point_mapping_matches_the_matrix() {
        let t = Transform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_x(0.3),
            scale: Vec3::new(2.0, 1.0, 0.5),
        };
        let p = Vec3::new(0.5, -1.0, 4.0);
        assert!(close(t.transform_point(p), t.matrix().transform_point3(p)));
        let child = Transform::from_translation(p);
        assert!(close(
            t.mul_transform(&child).translation,
            t.transform_point(p)
        ));
    }

    #[test]
    fn interpolation_hits_both_ends() {
        let a = Transform::from_translation(Vec3::ZERO);
        let b = Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)).with_scale(Vec3::splat(3.0));
        assert_eq!(a.interpolate(&b, 0.0).translation, a.translation);
        assert!(close(
            a.interpolate(&b, 0.5).translation,
            Vec3::new(1.0, 0.0, 0.0)
        ));
        assert!(close(a.interpolate(&b, 1.0).scale, Vec3::splat(3.0)));
    }

    #[test]
    fn json_shape_and_partial_input() {
        let t = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0));
        let json = serde_json::to_value(t).expect("serialize");
        assert_eq!(json["translation"], serde_json::json!([1.0, 2.0, 3.0]));
        assert_eq!(json["rotation"], serde_json::json!([0.0, 0.0, 0.0, 1.0]));
        let partial: Transform =
            serde_json::from_str(r#"{"translation":[0,5,0]}"#).expect("partial transform");
        assert_eq!(
            partial,
            Transform::from_translation(Vec3::new(0.0, 5.0, 0.0))
        );
        let typo = serde_json::from_str::<Transform>(r#"{"tranlation":[0,5,0]}"#)
            .expect_err("a misspelled field is not silently dropped");
        assert!(
            typo.to_string().starts_with("unknown field `tranlation`"),
            "{typo}"
        );
    }
}
