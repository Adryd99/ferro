//! Angles of the map (ADR-0171): where a bot hides, which way it peeks, how far, and where the
//! player holds the angle from.

use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::Peek;
use crate::problem::{Problem, positive};

/// An angle: on an entity of the map whose `Transform` is the bot's cover (its feet) and,
/// through its rotation, the way the bot faces while it peeks. In a scene:
/// `"Angle": (start: "start_tight", side: Left)`.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Angle {
    /// The entity with a `SpawnPoint` the player holds this angle from; empty: a round leaves
    /// the player where they are.
    #[serde(default)]
    pub start: String,
    /// Which way out of cover the bot steps, seen from the bot.
    #[serde(default)]
    pub side: Side,
    /// How far out a shoulder peek goes: a shoulder shows, the head does not (meters).
    #[serde(default = "default_shoulder")]
    pub shoulder_m: f32,
    /// How far out a jiggle goes: the head just out (meters).
    #[serde(default = "default_jiggle")]
    pub jiggle_m: f32,
    /// Where a holding bot stops to hold the angle (meters).
    #[serde(default = "default_hold")]
    pub hold_m: f32,
    /// How far out a wide peek goes: the whole body in the open (meters).
    #[serde(default = "default_wide")]
    pub wide_m: f32,
}

/// Default shoulder distance: for a cover 0.5 m behind the edge, 6 cm of shoulder and no head.
pub const DEFAULT_SHOULDER_M: f32 = 0.32;

/// Default jiggle distance: the head 0.16 m past the edge.
pub const DEFAULT_JIGGLE_M: f32 = 0.8;

/// Default hold distance: the body mostly out.
pub const DEFAULT_HOLD_M: f32 = 1.0;

/// Default wide distance: the whole body in the open.
pub const DEFAULT_WIDE_M: f32 = 1.8;

fn default_shoulder() -> f32 {
    DEFAULT_SHOULDER_M
}

fn default_jiggle() -> f32 {
    DEFAULT_JIGGLE_M
}

fn default_hold() -> f32 {
    DEFAULT_HOLD_M
}

fn default_wide() -> f32 {
    DEFAULT_WIDE_M
}

impl Default for Angle {
    /// No start, peeking to the right, the default distances.
    fn default() -> Self {
        Self {
            start: String::new(),
            side: Side::Right,
            shoulder_m: DEFAULT_SHOULDER_M,
            jiggle_m: DEFAULT_JIGGLE_M,
            hold_m: DEFAULT_HOLD_M,
            wide_m: DEFAULT_WIDE_M,
        }
    }
}

/// A side, seen from the bot facing the way the angle faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum Side {
    /// The bot's left.
    Left,
    /// The bot's right.
    #[default]
    Right,
}

impl Angle {
    /// How far out of cover `peek` goes at this angle.
    pub fn distance(&self, peek: Peek) -> f32 {
        match peek {
            Peek::Wide => self.wide_m,
            Peek::Jiggle => self.jiggle_m,
            Peek::Shoulder => self.shoulder_m,
            Peek::Hold => self.hold_m,
        }
    }

    /// The horizontal unit direction out of cover for an angle at `cover`: the right or the
    /// left of the way it faces (zero if it faces straight up or down).
    pub fn direction(&self, cover: &Transform) -> Vec3 {
        let right = cover.right();
        let flat = Vec3::new(right.x, 0.0, right.z).normalize_or_zero();
        match self.side {
            Side::Right => flat,
            Side::Left => -flat,
        }
    }

    /// The distances that are not finite and positive.
    pub fn problems(&self) -> Vec<Problem> {
        [
            positive("Angle.shoulder_m", self.shoulder_m),
            positive("Angle.jiggle_m", self.jiggle_m),
            positive("Angle.hold_m", self.hold_m),
            positive("Angle.wide_m", self.wide_m),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::Vec3;

    use super::{Angle, Side};
    use crate::components::Peek;

    #[test]
    fn ron_with_defaults() {
        let angle: Angle =
            ferro_core::from_ron(r#"(start: "start_box", side: Left, wide_m: 2.2)"#, "angle")
                .expect("angle");
        assert_eq!(
            angle,
            Angle {
                start: "start_box".to_owned(),
                side: Side::Left,
                wide_m: 2.2,
                ..Angle::default()
            }
        );
        assert_eq!(angle.distance(Peek::Wide), 2.2);
        assert_eq!(angle.distance(Peek::Shoulder), 0.32);
        assert!(angle.problems().is_empty());
        let typo = ferro_core::from_ron::<Angle>("(wide: 2)", "angle").expect_err("typo");
        assert_eq!(typo.found.as_deref(), Some("`wide`"));
        let broken = Angle {
            jiggle_m: 0.0,
            hold_m: f32::NAN,
            ..Angle::default()
        };
        let fields: Vec<String> = broken.problems().into_iter().map(|p| p.field).collect();
        assert_eq!(fields, ["Angle.jiggle_m", "Angle.hold_m"]);
    }

    #[test]
    fn the_bot_steps_out_to_its_right_or_left() {
        // Facing +Z (yaw 180), the bot's right is -X.
        let cover = Transform::from_yaw_degrees(180.0);
        let right = Angle::default().direction(&cover);
        assert!(right.abs_diff_eq(Vec3::NEG_X, 1e-6), "{right}");
        let left = Angle {
            side: Side::Left,
            ..Angle::default()
        }
        .direction(&cover);
        assert!(left.abs_diff_eq(Vec3::X, 1e-6), "{left}");
        assert!(
            Angle::default()
                .direction(&Transform::default())
                .abs_diff_eq(Vec3::X, 1e-6)
        );
    }
}
