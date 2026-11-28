//! The two gameplay systems: the pose history at the start of the tick and the hitscan shots of
//! the input-controlled shooters (ADR-0120).

use std::collections::BTreeMap;

use ferro_core::{SimTime, Transform};
use ferro_ecs::{Entity, With, World};
use ferro_input::{InputControlled, InputFrame, LookSettings};
use ferro_physics::{Hitboxes, Pose};

use super::event::Shot;
use super::history::{PoseHistory, shown_pose};
use super::shot::evaluate_shot;
use super::weapon::Hitscan;

/// Name of [`record_poses`] in the schedule.
pub const RECORD_POSES: &str = "gameplay_record_poses";

/// Name of [`fire_hitscan`] in the schedule.
pub const FIRE_HITSCAN: &str = "gameplay_fire_hitscan";

/// `gameplay_record_poses` (phase `Input`, the first system of the tick): records the pose of
/// every entity with a `Transform` and `Hitboxes` or [`Hitscan`] in its [`PoseHistory`] as the
/// pose at the start of this tick, which is the state after the previous one (adding the
/// history where it is missing), and removes the history of entities that no longer have those
/// components.
///
/// # Panics
///
/// If `SimTime` is not in the world (the app always inserts it).
pub fn record_poses(world: &mut World) {
    let tick = world.resource::<SimTime>().tick;
    let mut poses: BTreeMap<Entity, Pose> = BTreeMap::new();
    for (entity, transform) in &mut world.query_filtered::<&Transform, With<Hitboxes>>() {
        poses.insert(entity, Pose::from(transform));
    }
    for (entity, transform) in &mut world.query_filtered::<&Transform, With<Hitscan>>() {
        poses.insert(entity, Pose::from(transform));
    }
    let mut stale = Vec::new();
    for (entity, history) in &mut world.query::<&mut PoseHistory>() {
        match poses.remove(&entity) {
            Some(pose) => history.record(tick, pose),
            None => stale.push(entity),
        }
    }
    for entity in stale {
        world.remove::<PoseHistory>(entity);
    }
    for (entity, pose) in poses {
        world
            .insert(entity, PoseHistory::new(tick, pose))
            .expect("the queries above found the entity alive");
    }
}

/// `gameplay_fire_hitscan` (phase `Gameplay`, its first system): for every entity with
/// `InputControlled` and [`Hitscan`], in entity order, each press of the weapon's
/// `fire_action` in this tick, in chronological order, is one shot (ADR-0009): from the
/// shooter's eye where the screen showed it ([`shown_pose`] of the shooter at the press, raised
/// by `eye_height`) along the aim of the press, evaluated by [`evaluate_shot`] and sent as a
/// [`Shot`] event. Nothing is fired when the `InputFrame` is not the frame of this tick (the
/// input systems did not run), so no press fires twice, or without the input's resources
/// (`ferro_input::register`).
///
/// # Panics
///
/// If `SimTime` is missing, or the [`Shot`] event is not registered (see
/// [`crate::gameplay::register`]) when a shot is fired.
pub fn fire_hitscan(world: &mut World) {
    let world: &World = world;
    let tick = world.resource::<SimTime>().tick;
    let current = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == tick);
    if !current || !world.contains_resource::<LookSettings>() {
        return;
    }
    let shooters: Vec<(Entity, Hitscan)> = world
        .query_filtered::<&Hitscan, With<InputControlled>>()
        .iter()
        .map(|(entity, weapon)| (entity, weapon.clone()))
        .collect();
    for (shooter, weapon) in shooters {
        for aim in ferro_input::press_aims(world, shooter, &weapon.fire_action) {
            let Some(pose) = shown_pose(world, shooter, aim.shown_tick, aim.alpha) else {
                continue; // A shooter without a Transform has no eye.
            };
            let eye = weapon.eye(&pose);
            let impact = evaluate_shot(world, shooter, &aim, eye, weapon.range_m);
            world.send_event(Shot::new(shooter, tick, &aim, eye, impact));
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, Tick, Transform};
    use ferro_ecs::{Entity, World};
    use ferro_input::{InputControlled, InputFrame, Press, ViewAngles};
    use ferro_physics::{Hitbox, Hitboxes, Pose, PrimitiveShape};

    use super::{fire_hitscan, record_poses};
    use crate::gameplay::event::Shot;
    use crate::gameplay::history::PoseHistory;
    use crate::gameplay::weapon::Hitscan;

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::default());
        ferro_physics::ecs::register(&mut world).expect("physics");
        ferro_input::register(&mut world).expect("input");
        crate::gameplay::register(&mut world).expect("gameplay");
        world
    }

    fn history(world: &World, entity: Entity) -> Option<PoseHistory> {
        world
            .get::<PoseHistory>(entity)
            .map(|history| history.clone())
    }

    fn next_tick(world: &mut World) {
        world.resource_mut::<SimTime>().advance();
    }

    #[test]
    fn histories_follow_the_entities_that_take_part_in_shots() {
        let mut world = world();
        let at = |x: f32| Transform::from_translation(Vec3::new(x, 0.0, 0.0));
        let target = world.spawn((at(1.0), Hitboxes::default())).expect("target");
        let shooter = world.spawn((at(2.0), Hitscan::new(10.0))).expect("shooter");
        let bystander = world.spawn(at(3.0)).expect("bystander");
        let floating = world.spawn(Hitboxes::default()).expect("no transform");
        record_poses(&mut world);
        let first = |x: f32| PoseHistory::new(Tick(0), Pose::from(at(x)));
        assert_eq!(history(&world, target), Some(first(1.0)));
        assert_eq!(history(&world, shooter), Some(first(2.0)));
        assert_eq!(history(&world, bystander), None);
        assert_eq!(history(&world, floating), None);

        next_tick(&mut world);
        *world.get_mut::<Transform>(target).expect("target") = at(1.5);
        record_poses(&mut world);
        record_poses(&mut world); // twice in one tick: the same history
        let moved = history(&world, target).expect("history");
        assert_eq!((moved.first_tick, moved.poses.len()), (Tick(0), 2));
        assert_eq!(moved.at_start_of(Tick(1)), Some(Pose::from(at(1.5))));

        next_tick(&mut world);
        world.remove::<Hitboxes>(target);
        record_poses(&mut world);
        assert_eq!(history(&world, target), None, "no longer a target");
        assert_eq!(
            history(&world, shooter).and_then(|history| history.last_tick()),
            Some(Tick(2))
        );
    }

    /// A world with a shooter aiming along -Z and a head 10 m ahead, and a frame of `tick`
    /// with one press of `action`.
    fn range(tick: u64, action: &str) -> (World, Entity, Entity) {
        let mut world = world();
        let shooter = world
            .spawn((
                Transform::default(),
                InputControlled {},
                ViewAngles::default(),
                Hitscan::new(100.0),
            ))
            .expect("shooter");
        let head = Hitbox {
            name: "head".to_owned(),
            shape: PrimitiveShape::Sphere { radius: 0.12 },
            offset: Pose::from_translation(Vec3::new(0.0, 1.62, 0.0)),
            damage_multiplier: 4.0,
        };
        let target = world
            .spawn((
                Transform::from_translation(Vec3::new(0.0, 0.0, -10.0)),
                Hitboxes { parts: vec![head] },
            ))
            .expect("target");
        let mut frame = InputFrame::empty(Tick(tick));
        frame.presses.push(Press {
            at: 0.5,
            ..Press::new(action)
        });
        world.insert_resource(frame);
        for _ in 0..tick {
            next_tick(&mut world);
        }
        (world, shooter, target)
    }

    #[test]
    fn each_press_of_the_fire_action_is_one_shot() {
        let (mut world, shooter, target) = range(3, "Fire");
        record_poses(&mut world);
        fire_hitscan(&mut world);
        let shots: Vec<Shot> = world.events::<Shot>().to_vec();
        assert_eq!(shots.len(), 1);
        assert_eq!((shots[0].by, shots[0].entity), (shooter, Some(target)));
        assert_eq!((shots[0].tick, shots[0].at), (Tick(3), 0.5));
        assert!(shots[0].origin.abs_diff_eq(Vec3::new(0.0, 1.62, 0.0), 1e-6));
        // Another action fires nothing.
        let (mut other, _, _) = range(3, "Jump");
        fire_hitscan(&mut other);
        assert!(other.events::<Shot>().is_empty());
        // A weapon fired by another action.
        let (mut custom, shooter, _) = range(3, "Shoot");
        custom
            .get_mut::<Hitscan>(shooter)
            .expect("weapon")
            .fire_action = "Shoot".to_owned();
        fire_hitscan(&mut custom);
        assert_eq!(custom.events::<Shot>().len(), 1);
    }

    #[test]
    fn a_frame_of_another_tick_fires_nothing() {
        // The frame says tick 3 but the world simulates tick 4: the input systems did not run.
        let (mut world, _, _) = range(3, "Fire");
        next_tick(&mut world);
        fire_hitscan(&mut world);
        assert!(world.events::<Shot>().is_empty(), "no press fires twice");
        // Without the controlled marker nothing fires either.
        let (mut unmarked, shooter, _) = range(0, "Fire");
        unmarked.remove::<InputControlled>(shooter);
        fire_hitscan(&mut unmarked);
        assert!(unmarked.events::<Shot>().is_empty());
    }
}
