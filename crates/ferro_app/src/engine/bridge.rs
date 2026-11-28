//! The input-to-physics bridge (ADR-0140): `ferro_input` and `ferro_physics` sit on the same
//! layer and do not know each other (ADR-0005), so the app turns the movement the input asks for
//! into the intent the character controller reads.

use ferro_core::Transform;
use ferro_ecs::{Entity, With, World};
use ferro_input::InputControlled;
use ferro_physics::{CharacterController, MoveIntent};

/// Name of the bridge system (phase `Input`, right after the input systems).
pub const INPUT_BRIDGE: &str = "input_bridge";

/// The `input_bridge` system: for every entity with [`InputControlled`], a
/// [`CharacterController`] and a view (`ViewAngles`), in entity order, the movement of the tick's
/// input ([`ferro_input::move_intent`]) becomes its [`MoveIntent`] component (added if
/// missing): `forward` and `right` in [-1, 1], `jump` pressed during the tick, `crouch` and
/// `walk` held, `yaw_degrees` the view's yaw after the tick's mouse motion. The same yaw becomes
/// the rotation of its `Transform` (yaw only: the pitch belongs to the camera). An entity
/// without a view gets nothing and stands still.
///
/// # Panics
///
/// If the `InputFrame` resource is missing (`ferro_input::register` inserts it).
pub fn input_bridge(world: &mut World) {
    let characters: Vec<Entity> = world
        .query_filtered::<&CharacterController, With<InputControlled>>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    for entity in characters {
        let Some(input) = ferro_input::move_intent(world, entity) else {
            continue;
        };
        let intent = MoveIntent {
            forward: input.forward,
            right: input.right,
            jump: input.jump,
            crouch: input.crouch,
            walk: input.walk,
            yaw_degrees: input.yaw,
        };
        match world.get_mut::<MoveIntent>(entity) {
            Some(current) => *current = intent,
            None => {
                world
                    .insert(entity, intent)
                    .expect("the query above found the entity alive");
            }
        }
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            transform.rotation = Transform::from_yaw_degrees(input.yaw).rotation;
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, TickRate, Transform};
    use ferro_ecs::World;
    use ferro_input::{
        InputControlled, LookSettings, ScriptedInput, TickStartView, ViewAngles, install_replay,
    };
    use ferro_physics::{CharacterController, MoveIntent};

    use super::input_bridge;
    use crate::engine::default_bindings;

    /// A world with the input state, replaying `script`.
    fn world(script: ScriptedInput) -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        ferro_input::register(&mut world).expect("register");
        let recording = script.build(&default_bindings()).expect("a valid script");
        install_replay(&mut world, recording).expect("same tick rate");
        world
    }

    /// The input systems, then the bridge, as the `Input` phase runs them.
    fn input_phase(world: &mut World) {
        for (_, _, system) in ferro_input::SYSTEMS {
            system(world);
        }
        input_bridge(world);
        world.resource_mut::<SimTime>().advance();
    }

    #[test]
    fn the_input_of_the_tick_becomes_the_intent_and_the_facing() {
        let script = ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
            .axis(0, "MoveForward", 1.0)
            .axis(0, "MoveRight", -0.5)
            .press(0, "Walk")
            .press(1, "Jump")
            .release(2, "Jump")
            .mouse(1, -1000.0, 0.0); // 28 degrees to the left at 0.028 degrees per count
        let mut world = world(script);
        let player = world
            .spawn((
                Transform::from_translation(Vec3::new(1.0, 0.0, 2.0)),
                CharacterController::default(),
                InputControlled {},
                ViewAngles::new(0.0, 10.0),
            ))
            .expect("spawn");
        input_phase(&mut world);
        let intent = *world
            .get::<MoveIntent>(player)
            .expect("added by the bridge");
        assert_eq!(
            intent,
            MoveIntent {
                forward: 1.0,
                right: -0.5,
                jump: false,
                crouch: false,
                walk: true,
                yaw_degrees: 0.0,
            }
        );

        input_phase(&mut world);
        let intent = *world.get::<MoveIntent>(player).expect("intent");
        assert!(intent.jump, "pressed during tick 1");
        assert!((intent.yaw_degrees - 28.0).abs() < 1e-4, "{intent:?}");
        let transform = *world.get::<Transform>(player).expect("transform");
        let expected = Transform::from_yaw_degrees(intent.yaw_degrees).rotation;
        assert_eq!(
            transform.rotation, expected,
            "yaw only: the pitch is not applied"
        );
        assert_eq!(
            transform.translation,
            Vec3::new(1.0, 0.0, 2.0),
            "not moved here"
        );
        assert_eq!(
            world
                .get::<TickStartView>(player)
                .map(|start| start.angles().yaw),
            Some(0.0)
        );

        input_phase(&mut world);
        let intent = *world.get::<MoveIntent>(player).expect("intent");
        assert!(!intent.jump, "a press jumps once");
        assert!(intent.walk && intent.forward == 1.0, "held values stay");
    }

    #[test]
    fn only_controlled_characters_with_a_view_get_an_intent() {
        let script = ScriptedInput::new(TickRate::DEFAULT, LookSettings::default()).axis(
            0,
            "MoveForward",
            1.0,
        );
        let mut world = world(script);
        let bot = world
            .spawn((
                Transform::default(),
                CharacterController::default(),
                ViewAngles::new(90.0, 0.0),
            ))
            .expect("a bot");
        let blind = world
            .spawn((
                Transform::default(),
                CharacterController::default(),
                InputControlled {},
            ))
            .expect("no view");
        let camera = world
            .spawn((
                Transform::default(),
                InputControlled {},
                ViewAngles::new(45.0, 0.0),
            ))
            .expect("not a character");
        input_phase(&mut world);
        for entity in [bot, blind, camera] {
            assert!(world.get::<MoveIntent>(entity).is_none(), "{entity}");
            assert_eq!(
                world.get::<Transform>(entity).map(|t| t.rotation),
                Some(Transform::IDENTITY.rotation),
                "{entity}"
            );
        }
    }
}
