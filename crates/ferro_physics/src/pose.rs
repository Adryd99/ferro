//! Rigid poses (translation and rotation): physics has no scale, sizes live in the shapes.

use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use rapier3d::math::Pose as RapierPose;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::InvalidValue;

/// Position and orientation of a body, a collider offset or a hitbox, in meters. Serialized as
/// `(translation: (x, y, z), rotation: (x, y, z, w))`; missing fields take their identity value.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Pose {
    /// Position in meters.
    #[schemars(with = "[f32; 3]")]
    pub translation: Vec3,
    /// Orientation as a unit quaternion `[x, y, z, w]`.
    #[schemars(with = "[f32; 4]")]
    pub rotation: Quat,
}

impl Default for Pose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Pose {
    /// No translation, no rotation.
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };

    /// A pose from its two parts.
    pub fn new(translation: Vec3, rotation: Quat) -> Self {
        Self {
            translation,
            rotation,
        }
    }

    /// A pose that only translates.
    pub fn from_translation(translation: Vec3) -> Self {
        Self::new(translation, Quat::IDENTITY)
    }

    /// Composes `self` (parent) with `local`, a pose expressed in the parent's frame.
    pub fn mul_pose(&self, local: &Self) -> Self {
        Self {
            translation: self.transform_point(local.translation),
            rotation: self.rotation * local.rotation,
        }
    }

    /// Maps a point from the local frame to the parent frame.
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        self.translation + self.rotation * point
    }

    /// Writes translation and rotation into `transform`, keeping its scale. The ECS write-back
    /// of a body is [`crate::PhysicsWorld::write_back`], which leaves characters' facing alone.
    pub fn apply_to(&self, transform: &mut Transform) {
        transform.translation = self.translation;
        transform.rotation = self.rotation;
    }

    /// Checks that every component is finite and the rotation is a unit quaternion.
    pub fn check(&self, field: &str) -> Result<(), InvalidValue> {
        if !self.translation.is_finite() {
            return Err(InvalidValue::new(
                format!("{field}.translation"),
                "finite coordinates",
                format!("{:?}", self.translation.to_array()),
            ));
        }
        if !self.rotation.is_finite() || !self.rotation.is_normalized() {
            return Err(InvalidValue::new(
                format!("{field}.rotation"),
                "a unit quaternion [x, y, z, w]",
                format!("{:?}", self.rotation.to_array()),
            ));
        }
        Ok(())
    }

    /// The same pose in rapier's representation.
    pub(crate) fn to_rapier(self) -> RapierPose {
        RapierPose::from_parts(self.translation, self.rotation)
    }

    /// A pose read back from rapier.
    pub(crate) fn from_rapier(pose: &RapierPose) -> Self {
        Self::new(pose.translation, pose.rotation)
    }
}

impl From<Transform> for Pose {
    /// Drops the scale: physics sizes come from the shapes.
    fn from(transform: Transform) -> Self {
        Self::new(transform.translation, transform.rotation)
    }
}

impl From<&Transform> for Pose {
    /// Drops the scale: physics sizes come from the shapes.
    fn from(transform: &Transform) -> Self {
        Self::new(transform.translation, transform.rotation)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Quat, Vec3};

    use super::Pose;

    #[test]
    fn composition_matches_transform() {
        let parent = Pose::new(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(0.5));
        let local = Pose::from_translation(Vec3::new(0.0, 1.0, -2.0));
        let world = parent.mul_pose(&local);
        let transform = Transform {
            translation: parent.translation,
            rotation: parent.rotation,
            scale: Vec3::ONE,
        };
        assert!(
            world
                .translation
                .abs_diff_eq(transform.transform_point(local.translation), 1e-6)
        );
        let back = Pose::from_rapier(&world.to_rapier());
        assert_eq!(back, world);
    }

    #[test]
    fn write_back_keeps_the_scale() {
        let mut transform = Transform::default().with_scale(Vec3::splat(2.0));
        Pose::from_translation(Vec3::X).apply_to(&mut transform);
        assert_eq!(transform.translation, Vec3::X);
        assert_eq!(transform.scale, Vec3::splat(2.0));
        assert_eq!(Pose::from(transform).translation, Vec3::X);
    }

    #[test]
    fn invalid_poses_are_reported() {
        assert!(Pose::IDENTITY.check("pose").is_ok());
        let bad = Pose::new(Vec3::ZERO, Quat::from_xyzw(0.0, 0.0, 0.0, 2.0));
        let err = bad.check("pose").expect_err("not a unit quaternion");
        assert_eq!(err.field, "pose.rotation");
        let nan = Pose::from_translation(Vec3::new(f32::NAN, 0.0, 0.0));
        assert_eq!(
            nan.check("pose").expect_err("nan").field,
            "pose.translation"
        );
    }

    #[test]
    fn ron_defaults_to_identity() {
        let pose: Pose = ferro_core::from_ron("(translation: (0.0, 0.9, 0.0))", "p.ron")
            .expect("partial pose parses");
        assert_eq!(pose, Pose::from_translation(Vec3::new(0.0, 0.9, 0.0)));
        let err = ferro_core::from_ron::<Pose>("(scale: (1.0, 1.0, 1.0))", "p.ron")
            .expect_err("physics poses have no scale");
        assert_eq!(err.found.as_deref(), Some("`scale`"));
    }
}
