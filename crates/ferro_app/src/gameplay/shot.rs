//! One hitscan shot against the world and the hitboxes the screen showed (ADR-0009, ADR-0120).

use ferro_core::math::Vec3;
use ferro_ecs::{Entity, World};
use ferro_input::Aim;
use ferro_physics::{Hitboxes, Layer, LayerMask, Pose, QueryFilter, Ray, ShotHit};
use serde::{Deserialize, Serialize};

use super::history::shown_pose;

/// What a shot met first ([`evaluate_shot`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotImpact {
    /// The entity hit: a target (one of its hitboxes) or a piece of world geometry (a wall).
    pub entity: Entity,
    /// The hitbox hit, as the target's `Hitboxes` names its parts (`head`); `None` for world
    /// geometry.
    pub part: Option<String>,
    /// World-space impact point.
    pub point: Vec3,
    /// World-space surface normal at the impact (zero if the ray started inside the volume).
    pub normal: Vec3,
    /// Distance from the eye in meters.
    pub distance: f32,
}

impl ShotImpact {
    /// The impact of `hit` on `entity`, as `ferro_physics::ecs::hitscan` reports it.
    pub fn new(entity: Entity, hit: ShotHit) -> Self {
        match hit {
            ShotHit::Hitbox(hit) => Self {
                entity,
                part: Some(hit.hitbox),
                point: hit.point,
                normal: hit.normal,
                distance: hit.distance,
            },
            ShotHit::World(hit) => Self {
                entity,
                part: None,
                point: hit.point,
                normal: hit.normal,
                distance: hit.distance,
            },
        }
    }
}

/// The layers a shot meets: world geometry (walls stop shots) and hitboxes, never the shooter's
/// own colliders and hitboxes, movement capsules, debris or sensors (ADR-0040, ADR-0120).
pub fn shot_filter(shooter: Entity) -> QueryFilter {
    QueryFilter::new(LayerMask::from_layer(Layer::World).with(Layer::Hitbox))
        .excluding_entity(shooter)
}

/// The first thing a shot of `shooter` meets within `range_m` meters: a ray from `eye` along
/// `aim.forward` (the view at the press) against the world geometry of the last physics step and
/// the `Hitboxes` of every live entity at the pose the screen showed at the press
/// ([`shown_pose`] for `aim.shown_tick` and `aim.alpha`). The nearest hit wins, the world at
/// equal distance; `None` if nothing is hit. Degenerate input (a zero or non-finite ray, a
/// negative or NaN range) hits nothing.
pub fn evaluate_shot(
    world: &World,
    shooter: Entity,
    aim: &Aim,
    eye: Vec3,
    range_m: f32,
) -> Option<ShotImpact> {
    let targets = world.query::<&Hitboxes>().entities();
    let shown = |target: Entity| shown_pose(world, target, aim.shown_tick, aim.alpha);
    let poses: Vec<(Entity, Pose)> = targets
        .into_iter()
        .filter(|&target| target != shooter)
        .filter_map(|target| shown(target).map(|pose| (target, pose)))
        .collect();
    let ray = Ray::new(eye, aim.forward);
    let (entity, hit) =
        ferro_physics::ecs::hitscan(world, ray, range_m, &shot_filter(shooter), &poses)?;
    Some(ShotImpact::new(entity, hit))
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{Tick, Transform};
    use ferro_ecs::{Entity, World};
    use ferro_input::Aim;
    use ferro_physics::{
        Collider, ColliderShape, Hitbox, Hitboxes, Layer, Pose, PrimitiveShape, QueryFilter,
    };

    use super::{evaluate_shot, shot_filter};
    use crate::gameplay::history::PoseHistory;

    const EYE: Vec3 = Vec3::new(0.0, 1.62, 0.0);

    fn head() -> Hitboxes {
        Hitboxes {
            parts: vec![Hitbox {
                name: "head".to_owned(),
                shape: PrimitiveShape::Sphere { radius: 0.12 },
                offset: Pose::from_translation(Vec3::new(0.0, 1.62, 0.0)),
                damage_multiplier: 4.0,
            }],
        }
    }

    /// An aim straight ahead (-Z) with the previous tick fully shown.
    fn ahead(shown_tick: Option<Tick>, alpha: f32) -> Aim {
        Aim {
            yaw: 0.0,
            pitch: 0.0,
            forward: Vec3::NEG_Z,
            at: 0.5,
            shown_tick,
            alpha,
        }
    }

    fn world_with_physics() -> World {
        let mut world = World::new();
        world.insert_resource(ferro_core::SimTime::default());
        ferro_physics::ecs::register(&mut world).expect("physics");
        world
    }

    #[test]
    fn the_filter_meets_walls_and_hitboxes_but_not_the_shooter() {
        let shooter = Entity::from_raw(3, 1);
        let filter = shot_filter(shooter);
        assert!(filter.layers.contains(Layer::World) && filter.layers.contains(Layer::Hitbox));
        for layer in [Layer::Player, Layer::Bot, Layer::Trigger, Layer::Debris] {
            assert!(!filter.layers.contains(layer), "{layer:?}");
        }
        assert_eq!(
            filter,
            QueryFilter::new(filter.layers).excluding_entity(shooter)
        );
        assert!(!filter.sensors);
    }

    #[test]
    fn targets_are_tested_at_their_shown_pose() {
        let mut world = world_with_physics();
        let shooter = world.spawn(Transform::default()).expect("shooter");
        // The target was 1 m to the left at the start of tick 4, centered at the start of 5.
        let mut history =
            PoseHistory::new(Tick(4), Pose::from_translation(Vec3::new(-1.0, 0.0, -10.0)));
        history.record(Tick(5), Pose::from_translation(Vec3::new(0.0, 0.0, -10.0)));
        let target = world
            .spawn((
                Transform::from_translation(Vec3::new(3.0, 0.0, -10.0)),
                head(),
                history,
            ))
            .expect("target");
        // Tick 4 shown at alpha 1: the head where it was at the start of tick 5, dead ahead.
        let hit =
            evaluate_shot(&world, shooter, &ahead(Some(Tick(4)), 1.0), EYE, 100.0).expect("a hit");
        assert_eq!((hit.entity, hit.part.as_deref()), (target, Some("head")));
        assert!((hit.distance - 9.88).abs() < 1e-4, "{}", hit.distance);
        assert!(hit.point.abs_diff_eq(Vec3::new(0.0, 1.62, -9.88), 1e-4));
        assert!(hit.normal.abs_diff_eq(Vec3::Z, 1e-4));
        // At alpha 0 the screen showed it 1 m to the left: the same ray misses.
        assert_eq!(
            evaluate_shot(&world, shooter, &ahead(Some(Tick(4)), 0.0), EYE, 100.0),
            None
        );
        // Out of range, or a degenerate range, nothing is hit.
        let aim = ahead(Some(Tick(4)), 1.0);
        assert_eq!(evaluate_shot(&world, shooter, &aim, EYE, 5.0), None);
        assert_eq!(evaluate_shot(&world, shooter, &aim, EYE, f32::NAN), None);
        assert_eq!(evaluate_shot(&world, shooter, &aim, EYE, -1.0), None);
    }

    #[test]
    fn the_shooter_is_never_hit_and_walls_stop_shots() {
        let mut world = world_with_physics();
        // The shooter's own head surrounds the eye.
        let shooter = world
            .spawn((Transform::default(), head()))
            .expect("shooter");
        let target = world
            .spawn((
                Transform::from_translation(Vec3::new(0.0, 0.0, -10.0)),
                head(),
            ))
            .expect("target");
        let aim = ahead(Some(Tick(0)), 1.0);
        let hit = evaluate_shot(&world, shooter, &aim, EYE, 100.0).expect("a hit");
        assert_eq!(hit.entity, target, "the shooter's own head is skipped");
        let wall = world
            .spawn((
                Transform::from_translation(Vec3::new(0.0, 1.0, -5.0)),
                Collider::new(ColliderShape::Box {
                    half_extents: Vec3::new(2.0, 1.0, 0.1),
                }),
            ))
            .expect("wall");
        ferro_physics::ecs::rebuild(&mut world);
        let blocked = evaluate_shot(&world, shooter, &aim, EYE, 100.0).expect("the wall");
        assert_eq!((blocked.entity, blocked.part), (wall, None));
        assert!(
            (blocked.distance - 4.9).abs() < 1e-4,
            "{}",
            blocked.distance
        );
        assert!(blocked.normal.abs_diff_eq(Vec3::Z, 1e-4));
    }
}
