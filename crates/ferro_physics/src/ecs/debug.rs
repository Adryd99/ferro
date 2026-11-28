//! The `physics_debug_draw` system: collider and hitbox wireframes for the debug view.

use ferro_core::{DebugLines, Transform};
use ferro_ecs::World;

use super::components::PhysicsDebug;
use crate::debug::draw_hitboxes;
use crate::hitbox::Hitboxes;
use crate::pose::Pose;
use crate::world::PhysicsWorld;

/// The `physics_debug_draw` system (phase `Extract`: it runs only when the app renders, and
/// writes no simulated state). When [`PhysicsDebug`] asks for them, appends to the
/// `DebugLines` resource (inserted if missing) the wireframes of every collider of the
/// [`PhysicsWorld`] (in id order, colored by body kind) and of every entity's [`Hitboxes`] at
/// its `Transform` (in entity order). It only appends, like every producer of debug lines:
/// `Extract` runs at the end of every tick and a frame can run several ticks, so the app empties
/// `DebugLines` at the start of every tick, and after the ticks of a frame it holds the lines of
/// the last one (ADR-0042).
pub fn draw_debug(world: &mut World) {
    let Some(debug) = world.get_resource::<PhysicsDebug>().map(|debug| *debug) else {
        return;
    };
    if !(debug.colliders || debug.hitboxes) {
        return;
    }
    if !world.contains_resource::<DebugLines>() {
        world.insert_resource(DebugLines::default());
    }
    let mut lines = world.resource_mut::<DebugLines>();
    if debug.colliders
        && let Some(physics) = world.get_resource::<PhysicsWorld>()
    {
        physics.debug_lines(&mut lines);
    }
    if debug.hitboxes {
        for (_, (transform, hitboxes)) in &mut world.query::<(&Transform, &Hitboxes)>() {
            draw_hitboxes(&mut lines, Pose::from(transform), hitboxes);
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{DebugLines, SimTime, Transform};
    use ferro_ecs::World;

    use super::draw_debug;
    use crate::body::Collider;
    use crate::debug::colors;
    use crate::ecs::{PhysicsDebug, register, sync_bodies};
    use crate::hitbox::{Hitbox, Hitboxes};
    use crate::pose::Pose;
    use crate::shapes::{ColliderShape, PrimitiveShape};

    fn scene() -> World {
        let mut world = World::new();
        register(&mut world).expect("register");
        world.insert_resource(SimTime::default());
        world
            .spawn((
                Transform::default(),
                Collider::new(ColliderShape::Box {
                    half_extents: Vec3::ONE,
                }),
            ))
            .expect("box");
        let head = Hitbox {
            name: "head".to_owned(),
            shape: PrimitiveShape::Sphere { radius: 0.1 },
            offset: Pose::from_translation(Vec3::new(0.0, 1.6, 0.0)),
            damage_multiplier: 4.0,
        };
        world
            .spawn((
                Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)),
                Hitboxes { parts: vec![head] },
            ))
            .expect("target");
        sync_bodies(&mut world);
        world
    }

    #[test]
    fn nothing_is_drawn_unless_asked() {
        let mut world = scene();
        draw_debug(&mut world);
        assert!(!world.contains_resource::<DebugLines>());
        world.remove_resource::<PhysicsDebug>();
        draw_debug(&mut world);
        assert!(!world.contains_resource::<DebugLines>());
    }

    #[test]
    fn colliders_and_hitboxes_are_drawn_on_request() {
        let mut world = scene();
        world.insert_resource(PhysicsDebug {
            colliders: true,
            hitboxes: false,
        });
        draw_debug(&mut world);
        let box_lines = 12;
        assert_eq!(world.resource::<DebugLines>().len(), box_lines);
        world.insert_resource(DebugLines::default());
        world.insert_resource(PhysicsDebug::ALL);
        draw_debug(&mut world);
        let lines = world.resource::<DebugLines>();
        let sphere_lines = 3 * 16;
        assert_eq!(lines.len(), box_lines + sphere_lines);
        assert_eq!(lines.lines()[0].color, colors::STATIC);
        let head = &lines.lines()[box_lines..];
        assert!(head.iter().all(|line| line.color == colors::HITBOX));
        assert!(
            head.iter()
                .all(|line| (line.start - Vec3::new(5.0, 1.6, 0.0)).length() < 0.1 + 1e-4),
            "drawn at the entity's pose"
        );
    }
}
