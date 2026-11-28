//! Render interpolation between two ticks (design §4, ADR-0110): the transforms of the state
//! before the last tick, kept by the extract (presentation, never simulated state, ADR-0007).

use std::collections::BTreeMap;

use ferro_core::Transform;
use ferro_ecs::{Entity, World};

/// The `Transform` of every entity in the state before the last tick.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Poses {
    previous: BTreeMap<Entity, Transform>,
}

impl Poses {
    /// Remembers the transforms of `world` (call it right before a tick).
    pub(crate) fn record(&mut self, world: &World) {
        self.previous.clear();
        let mut query = world.query::<&Transform>();
        self.previous
            .extend(query.iter().map(|(entity, transform)| (entity, *transform)));
    }

    /// Forgets every transform (a new world).
    pub(crate) fn clear(&mut self) {
        self.previous.clear();
    }

    /// The transform of `entity` to draw: `current` blended from the previous one by `alpha`
    /// (0 = before the last tick, 1 = now, exactly). Entities without a previous transform,
    /// and an `alpha` that is not a number, give `current`.
    pub(crate) fn pose(&self, entity: Entity, current: &Transform, alpha: f32) -> Transform {
        match self.previous.get(&entity) {
            Some(previous) if alpha <= 0.0 => *previous,
            Some(previous) if alpha < 1.0 => previous.interpolate(current, alpha),
            _ => *current,
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Quat, Vec3};
    use ferro_ecs::World;

    use super::Poses;

    #[test]
    fn poses_blend_the_previous_and_the_current_transform() {
        let mut world = World::new();
        let moving = world.spawn(Transform::IDENTITY).expect("spawn");
        let mut poses = Poses::default();
        poses.record(&world);
        let now = Transform {
            translation: Vec3::new(2.0, 0.0, -4.0),
            rotation: Quat::from_rotation_y(1.0),
            scale: Vec3::splat(3.0),
        };
        *world.get_mut::<Transform>(moving).expect("transform") = now;
        let born = world.spawn(now).expect("spawn");

        let half = poses.pose(moving, &now, 0.5);
        assert!(
            half.translation
                .abs_diff_eq(Vec3::new(1.0, 0.0, -2.0), 1e-6)
        );
        assert!(half.scale.abs_diff_eq(Vec3::splat(2.0), 1e-6));
        assert!(
            half.rotation.abs_diff_eq(Quat::from_rotation_y(0.5), 1e-6),
            "slerp: {}",
            half.rotation
        );
        assert_eq!(
            poses.pose(moving, &now, 1.0),
            now,
            "exactly the current state"
        );
        assert_eq!(poses.pose(moving, &now, 0.0), Transform::IDENTITY);
        assert_eq!(poses.pose(moving, &now, -3.0), Transform::IDENTITY);
        assert_eq!(poses.pose(moving, &now, f32::NAN), now);
        assert_eq!(poses.pose(born, &now, 0.25), now, "no previous pose");
        poses.clear();
        assert_eq!(poses.pose(moving, &now, 0.5), now);
    }
}
