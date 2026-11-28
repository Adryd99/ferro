//! The components and resources added by the ECS integration: the movement intent of a
//! character, the velocity of a dynamic body and the debug view switches.

use ferro_core::math::Vec3;
use ferro_ecs::{Component, Resource};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::movement::MoveInput;

/// What a character wants to do this tick, in engine-neutral terms. Whoever drives the
/// character writes it every tick: the input bridge of the app (from the input actions) or the
/// gameplay of a bot. Missing fields take their idle value:
/// `MoveIntent(forward: 1.0, yaw_degrees: 90.0)`.
#[derive(Component, Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MoveIntent {
    /// Forward axis in [-1, 1] (+1 forward, -1 back); values outside are clamped, non-finite
    /// values count as 0.
    pub forward: f32,
    /// Strafe axis in [-1, 1] (+1 right, -1 left), clamped like `forward`.
    pub right: f32,
    /// Jump requested this tick (acts only on the ground).
    pub jump: bool,
    /// Crouch held. Carried for the input bridge and recordings; the v1 movement model has no
    /// crouch, so it has no effect yet (ADR-0042).
    pub crouch: bool,
    /// Walk held: the top speed is `MovementParams::walk_speed`.
    pub walk: bool,
    /// Yaw of the wish direction in degrees: 0 moves along -Z, positive turns towards -X (the
    /// convention of `Transform::from_yaw_degrees`).
    pub yaw_degrees: f32,
}

impl MoveIntent {
    /// The movement model's input for this intent.
    pub fn input(&self) -> MoveInput {
        MoveInput {
            forward: self.forward,
            right: self.right,
            walk: self.walk,
            jump: self.jump,
        }
    }

    /// The yaw of the wish direction in radians.
    pub fn yaw(&self) -> f32 {
        self.yaw_degrees.to_radians()
    }
}

/// Velocity of a dynamic body (zero without the component): written back after every step (and
/// added when missing), so it is in the simulated state and a restored world keeps it. Before
/// every step the body takes it wherever its own velocity differs: when it is created, when it
/// becomes dynamic, when gameplay changed the component. Other bodies ignore it and leave it as
/// it is: the velocity they take if they become dynamic (ADR-0042).
#[derive(Component, Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BodyVelocity {
    /// Linear velocity in m/s.
    #[schemars(with = "[f32; 3]")]
    pub linear: Vec3,
    /// Angular velocity in rad/s around each world axis.
    #[schemars(with = "[f32; 3]")]
    pub angular: Vec3,
}

/// Debug view switches of the physics (`--debug-view colliders`): purely visual, so never
/// registered and never in the state hash. Off by default.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhysicsDebug {
    /// Draw the wireframes of every collider, colored by body kind.
    pub colliders: bool,
    /// Draw the wireframes of every hitbox at the pose of its entity.
    pub hitboxes: bool,
}

impl PhysicsDebug {
    /// Both colliders and hitboxes.
    pub const ALL: Self = Self {
        colliders: true,
        hitboxes: true,
    };
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{BodyVelocity, MoveIntent};

    #[test]
    fn intents_parse_with_defaults_and_map_to_the_movement_input() {
        let intent: MoveIntent =
            ferro_core::from_ron("(forward: 1.0, walk: true, yaw_degrees: -90)", "i.ron")
                .expect("intent");
        assert_eq!(intent.right, 0.0);
        assert!(!intent.jump && !intent.crouch);
        let input = intent.input();
        assert_eq!((input.forward, input.walk), (1.0, true));
        assert!((intent.yaw() + std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        let err = ferro_core::from_ron::<MoveIntent>("(sprint: true)", "i.ron").expect_err("typo");
        assert!(
            err.expected
                .as_deref()
                .is_some_and(|e| e.contains("`walk`"))
        );
    }

    #[test]
    fn velocities_serialize_as_arrays() {
        let velocity = BodyVelocity {
            linear: Vec3::new(1.0, 2.0, 3.0),
            angular: Vec3::ZERO,
        };
        assert_eq!(
            serde_json::to_value(velocity).expect("json"),
            serde_json::json!({"linear": [1.0, 2.0, 3.0], "angular": [0.0, 0.0, 0.0]})
        );
    }
}
