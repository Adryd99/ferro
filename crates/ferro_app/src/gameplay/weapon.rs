//! The minimal hitscan weapon of an input-controlled shooter (ADR-0120).

use ferro_core::math::Vec3;
use ferro_ecs::Component;
use ferro_physics::Pose;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Default height of a shooter's eye above its origin (the feet), in meters: the head height of
/// the angle trainer's bots, so a level view keeps the crosshair at head height.
pub const DEFAULT_EYE_HEIGHT: f32 = 1.62;

/// A hitscan weapon: every press of `fire_action` by the input-controlled entity that holds it
/// is one shot from its eye along the aim of the press (ADR-0009, ADR-0120). In a prefab:
/// `"Hitscan": (range_m: 200.0)`. Rate of fire, ammunition and damage are game rules.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hitscan {
    /// How far shots reach, in meters: finite and positive (zero, negative or NaN hit nothing).
    pub range_m: f32,
    /// The `Button` action whose presses fire (default `Fire`).
    #[serde(default = "default_fire_action")]
    pub fire_action: String,
    /// Height of the eye above the shooter's origin, in meters: where shots start (default
    /// [`DEFAULT_EYE_HEIGHT`]).
    #[serde(default = "default_eye_height")]
    pub eye_height: f32,
}

fn default_fire_action() -> String {
    ferro_input::FIRE.to_owned()
}

fn default_eye_height() -> f32 {
    DEFAULT_EYE_HEIGHT
}

impl Hitscan {
    /// A weapon reaching `range_m` meters, fired by `Fire`, with the eye at the default height.
    pub fn new(range_m: f32) -> Self {
        Self {
            range_m,
            fire_action: default_fire_action(),
            eye_height: DEFAULT_EYE_HEIGHT,
        }
    }

    /// The eye of a shooter whose origin is at `pose`: `eye_height` above it, along the pose's
    /// up direction.
    pub fn eye(&self, pose: &Pose) -> Vec3 {
        pose.transform_point(Vec3::new(0.0, self.eye_height, 0.0))
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Quat, Vec3};
    use ferro_physics::Pose;

    use super::{DEFAULT_EYE_HEIGHT, Hitscan};

    #[test]
    fn ron_with_defaults_and_json_by_name() {
        let weapon: Hitscan =
            ferro_core::from_ron("(range_m: 200.0)", "prefabs/player.ron").expect("weapon");
        assert_eq!(weapon, Hitscan::new(200.0));
        assert_eq!(weapon.fire_action, "Fire");
        assert_eq!(weapon.eye_height, DEFAULT_EYE_HEIGHT);
        let custom: Hitscan = ferro_core::from_ron(
            r#"(range_m: 50, fire_action: "Shoot", eye_height: 1.5)"#,
            "prefabs/player.ron",
        )
        .expect("weapon");
        assert_eq!(
            (custom.fire_action.as_str(), custom.eye_height),
            ("Shoot", 1.5)
        );
        let typo = ferro_core::from_ron::<Hitscan>("(range: 200.0)", "prefabs/player.ron")
            .expect_err("unknown field");
        assert_eq!(typo.found.as_deref(), Some("`range`"));
        assert_eq!(
            serde_json::to_string(&weapon).expect("json"),
            r#"{"range_m":200.0,"fire_action":"Fire","eye_height":1.62}"#
        );
    }

    #[test]
    fn the_eye_is_above_the_origin_of_the_pose() {
        let weapon = Hitscan::new(100.0);
        let standing = Pose::new(Vec3::new(1.0, 0.5, -2.0), Quat::from_rotation_y(1.0));
        assert!(
            weapon
                .eye(&standing)
                .abs_diff_eq(Vec3::new(1.0, 0.5 + DEFAULT_EYE_HEIGHT, -2.0), 1e-6),
            "turning around the vertical axis does not move the eye"
        );
    }
}
