//! Where the entities that take part in shots were at the start of each of the last ticks, and
//! where the screen showed them at a press (ADR-0120).

use ferro_core::{Tick, Transform};
use ferro_ecs::{Component, Entity, World};
use ferro_physics::Pose;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Largest `ticks_behind` of a press whose shown frame the history covers exactly: twice the
/// default catch-up limit of a frame (8 ticks, ADR-0013), 125 ms at 128 Hz. A press further
/// behind is tested against the oldest pose kept.
pub const MAX_TICKS_BEHIND: u32 = 16;

/// Poses a [`PoseHistory`] keeps: the starts of ticks `T - MAX_TICKS_BEHIND ..= T`.
pub const POSE_HISTORY_LEN: usize = MAX_TICKS_BEHIND as usize + 1;

/// The world poses of an entity at the start of its last ticks (simulated state, ADR-0120):
/// `poses[i]` is the pose at the start of tick `first_tick + i`, i.e. after the tick before it,
/// for at most [`POSE_HISTORY_LEN`] consecutive ticks, oldest first.
///
/// [`crate::gameplay::record_poses`] keeps it on every entity with a `Transform` and `Hitboxes`
/// (targets) or [`crate::gameplay::Hitscan`] (shooters); scenes never write it.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PoseHistory {
    /// The tick at whose start `poses[0]` was recorded.
    pub first_tick: Tick,
    /// Poses at the start of consecutive ticks, oldest first.
    pub poses: Vec<Pose>,
}

impl PoseHistory {
    /// A history with one pose, recorded at the start of `tick`.
    pub fn new(tick: Tick, pose: Pose) -> Self {
        Self {
            first_tick: tick,
            poses: vec![pose],
        }
    }

    /// The tick at whose start the newest pose was recorded; `None` if there is no pose.
    pub fn last_tick(&self) -> Option<Tick> {
        let len = u64::try_from(self.poses.len()).ok()?;
        let last = self.first_tick.0.checked_add(len.checked_sub(1)?)?;
        Some(Tick(last))
    }

    /// Records `pose` as the pose at the start of `tick`: appended after the newest pose of the
    /// tick before (the oldest beyond [`POSE_HISTORY_LEN`] dropped), in place of the newest pose
    /// if it is of the same tick; after a gap, or for a tick older than the newest, the history
    /// starts again from `pose`.
    pub fn record(&mut self, tick: Tick, pose: Pose) {
        match self.last_tick() {
            Some(last) if last == tick => {
                if let Some(newest) = self.poses.last_mut() {
                    *newest = pose;
                }
            }
            Some(last) if last.0.checked_add(1) == Some(tick.0) => {
                self.poses.push(pose);
                let excess = self.poses.len().saturating_sub(POSE_HISTORY_LEN);
                if excess > 0 {
                    self.poses.drain(..excess);
                    self.first_tick = Tick(self.first_tick.0 + excess as u64);
                }
            }
            _ => *self = Self::new(tick, pose),
        }
    }

    /// The pose at the start of `tick`, limited to the ticks the history holds (the oldest pose
    /// before them, the newest after); `None` if there is no pose.
    pub fn at_start_of(&self, tick: Tick) -> Option<Pose> {
        let last = self.poses.len().checked_sub(1)?;
        let offset = tick.0.saturating_sub(self.first_tick.0);
        let index = usize::try_from(offset).map_or(last, |offset| offset.min(last));
        self.poses.get(index).copied()
    }

    /// The pose the screen showed for the shown tick `shown_tick` (ADR-0050): interpolated with
    /// `alpha` from the start of tick `shown_tick` (the state after the tick before it) to the
    /// start of the next tick (the state after `shown_tick`); for `None` (the world before tick 0
    /// on screen), the pose at the start of tick 0. Ticks outside the history are limited to it,
    /// `alpha` to [0, 1] (NaN counts as 1). `None` if there is no pose.
    pub fn shown(&self, shown_tick: Option<Tick>, alpha: f32) -> Option<Pose> {
        let (from, to) = match shown_tick {
            Some(shown) => (shown, Tick(shown.0.saturating_add(1))),
            None => (Tick(0), Tick(0)),
        };
        let from = self.at_start_of(from)?;
        let to = self.at_start_of(to)?;
        Some(interpolate_pose(from, to, alpha))
    }
}

/// `from` interpolated towards `to` by `alpha` in [0, 1] (NaN counts as 1): lerp of the
/// translation and slerp of the rotation, the formula of `Transform::interpolate` with which the
/// renderer draws between two ticks, so a shot tests the poses that were drawn. Deterministic:
/// glam computes it with `libm`.
pub fn interpolate_pose(from: Pose, to: Pose, alpha: f32) -> Pose {
    let alpha = if alpha.is_nan() {
        1.0
    } else {
        alpha.clamp(0.0, 1.0)
    };
    Pose::new(
        from.translation.lerp(to.translation, alpha),
        from.rotation.slerp(to.rotation, alpha),
    )
}

/// Where the screen showed `entity` for the shown tick `shown_tick` and `alpha` of a press
/// ([`PoseHistory::shown`]); an entity without a history (or with an empty one) is where its
/// `Transform` is now. `None` without either.
pub fn shown_pose(
    world: &World,
    entity: Entity,
    shown_tick: Option<Tick>,
    alpha: f32,
) -> Option<Pose> {
    let shown = world
        .get::<PoseHistory>(entity)
        .and_then(|history| history.shown(shown_tick, alpha));
    shown.or_else(|| {
        world
            .get::<Transform>(entity)
            .map(|transform| Pose::from(&*transform))
    })
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Quat, Vec3};
    use ferro_core::{Tick, Transform};
    use ferro_ecs::World;
    use ferro_physics::Pose;

    use super::{POSE_HISTORY_LEN, PoseHistory, interpolate_pose, shown_pose};

    fn at_x(x: f32) -> Pose {
        Pose::from_translation(Vec3::new(x, 0.0, 0.0))
    }

    /// A history of the poses `x = tick` from the start of `first` to the start of `last`.
    fn history(first: u64, last: u64) -> PoseHistory {
        let mut history = PoseHistory::new(Tick(first), at_x(first as f32));
        for tick in first + 1..=last {
            history.record(Tick(tick), at_x(tick as f32));
        }
        history
    }

    fn x_of(pose: Option<Pose>) -> f32 {
        pose.expect("a pose").translation.x
    }

    #[test]
    fn consecutive_ticks_are_kept_up_to_the_length() {
        let short = history(3, 5);
        assert_eq!((short.first_tick, short.poses.len()), (Tick(3), 3));
        assert_eq!(short.last_tick(), Some(Tick(5)));
        let long = history(0, 40);
        assert_eq!(long.poses.len(), POSE_HISTORY_LEN);
        assert_eq!(long.last_tick(), Some(Tick(40)));
        assert_eq!(long.first_tick, Tick(40 - POSE_HISTORY_LEN as u64 + 1));
        assert_eq!(x_of(long.at_start_of(Tick(30))), 30.0);
        assert_eq!(x_of(long.at_start_of(Tick(40))), 40.0);
    }

    #[test]
    fn the_same_tick_replaces_and_a_gap_restarts() {
        let mut poses = history(0, 4);
        poses.record(Tick(4), at_x(-4.0));
        assert_eq!(
            (poses.poses.len(), x_of(poses.at_start_of(Tick(4)))),
            (5, -4.0)
        );
        poses.record(Tick(9), at_x(9.0));
        assert_eq!(poses, PoseHistory::new(Tick(9), at_x(9.0)), "a gap");
        poses.record(Tick(2), at_x(2.0));
        assert_eq!(poses, PoseHistory::new(Tick(2), at_x(2.0)), "back in time");
        let mut empty = PoseHistory {
            first_tick: Tick(7),
            poses: Vec::new(),
        };
        assert_eq!(
            (empty.last_tick(), empty.at_start_of(Tick(7))),
            (None, None)
        );
        assert_eq!(empty.shown(Some(Tick(7)), 0.5), None);
        empty.record(Tick(8), at_x(8.0));
        assert_eq!(empty, PoseHistory::new(Tick(8), at_x(8.0)));
        let mut far = PoseHistory::new(Tick(u64::MAX), at_x(1.0));
        far.record(Tick(0), at_x(0.0));
        assert_eq!(far, PoseHistory::new(Tick(0), at_x(0.0)), "no overflow");
    }

    #[test]
    fn ticks_outside_the_history_are_limited_to_it() {
        let poses = history(10, 20);
        assert_eq!(x_of(poses.at_start_of(Tick(0))), 10.0, "older: the oldest");
        assert_eq!(x_of(poses.at_start_of(Tick(99))), 20.0, "newer: the newest");
        assert_eq!(x_of(poses.at_start_of(Tick(u64::MAX))), 20.0);
    }

    #[test]
    fn the_shown_frame_interpolates_from_the_shown_tick_to_the_next() {
        // A press in tick 20 with `ticks_behind` 1 shows tick 19: from the state after tick 18
        // (the start of tick 19) to the state after tick 19 (the start of tick 20).
        let poses = history(0, 20);
        assert_eq!(x_of(poses.shown(Some(Tick(19)), 0.0)), 19.0);
        assert_eq!(x_of(poses.shown(Some(Tick(19)), 1.0)), 20.0);
        assert!((x_of(poses.shown(Some(Tick(19)), 0.25)) - 19.25).abs() < 1e-6);
        assert_eq!(x_of(poses.shown(Some(Tick(19)), f32::NAN)), 20.0);
        assert_eq!(x_of(poses.shown(Some(Tick(19)), 7.0)), 20.0);
        assert_eq!(x_of(poses.shown(Some(Tick(19)), -1.0)), 19.0);
        // Before tick 0 the screen showed the world at the start of tick 0 (a press in tick 0
        // whose frame was drawn before any tick ran).
        assert_eq!(x_of(history(0, 0).shown(None, 0.5)), 0.0);
        assert_eq!(x_of(history(0, 3).shown(Some(Tick(0)), 0.5)), 0.5);
        // Further back than the history: its oldest pose.
        let recent = history(30, 46);
        assert_eq!(x_of(recent.shown(Some(Tick(10)), 0.5)), 30.0);
        assert_eq!(x_of(recent.shown(Some(Tick(u64::MAX)), 0.5)), 46.0);
    }

    #[test]
    fn interpolation_is_the_one_the_renderer_draws() {
        let from = Pose::new(
            Vec3::new(1.0, 2.0, -3.0),
            Quat::from_rotation_y(0.3) * Quat::from_rotation_x(-0.2),
        );
        let to = Pose::new(Vec3::new(-0.5, 2.25, 4.0), Quat::from_rotation_y(-1.1));
        let drawn = |alpha: f32| {
            let transform = |pose: Pose| Transform {
                translation: pose.translation,
                rotation: pose.rotation,
                scale: Vec3::ONE,
            };
            Pose::from(transform(from).interpolate(&transform(to), alpha))
        };
        for alpha in [0.0, 0.1, 0.25, 0.5, 0.875, 1.0] {
            let shot = interpolate_pose(from, to, alpha);
            assert_eq!(
                shot.translation.to_array(),
                drawn(alpha).translation.to_array()
            );
            assert_eq!(shot.rotation.to_array(), drawn(alpha).rotation.to_array());
        }
        assert_eq!(
            interpolate_pose(from, to, 0.0).translation,
            from.translation
        );
        assert_eq!(interpolate_pose(from, to, 1.0).translation, to.translation);
    }

    #[test]
    fn entities_without_a_history_are_where_their_transform_is() {
        let mut world = World::new();
        let moving = world
            .spawn((
                Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)),
                history(0, 3),
            ))
            .expect("spawn");
        let plain = world
            .spawn(Transform::from_translation(Vec3::new(-2.0, 0.0, 1.0)))
            .expect("spawn");
        let empty = world
            .spawn((
                Transform::from_translation(Vec3::new(8.0, 0.0, 0.0)),
                PoseHistory {
                    first_tick: Tick(0),
                    poses: Vec::new(),
                },
            ))
            .expect("spawn");
        let nothing = world.spawn_empty();
        assert_eq!(x_of(shown_pose(&world, moving, Some(Tick(1)), 0.5)), 1.5);
        assert_eq!(x_of(shown_pose(&world, plain, Some(Tick(1)), 0.5)), -2.0);
        assert_eq!(x_of(shown_pose(&world, empty, None, 0.5)), 8.0);
        assert_eq!(shown_pose(&world, nothing, None, 0.5), None);
    }

    #[test]
    fn serializes_as_plain_data() {
        let history = history(4, 5);
        let json = serde_json::to_value(&history).expect("json");
        assert_eq!(
            json,
            serde_json::json!({
                "first_tick": 4,
                "poses": [
                    {"translation": [4.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0]},
                    {"translation": [5.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0]}
                ]
            })
        );
        assert_eq!(
            serde_json::from_value::<PoseHistory>(json).expect("back"),
            history
        );
    }
}
