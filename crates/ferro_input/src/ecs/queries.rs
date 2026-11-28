//! What gameplay and rendering read from the input of a world (ADR-0052).

use ferro_core::math::Vec2;
use ferro_ecs::{Entity, World};

use crate::actions::FIRE;
use crate::aim::Aim;
use crate::ecs::components::{InputControlled, TickStartView};
use crate::ecs::source::ActiveSource;
use crate::frame::InputFrame;
use crate::intent::MoveIntent;
use crate::view::{LookSettings, ViewAngles, render_view};

/// The first entity marked [`InputControlled`], in entity order: the player in a single-player
/// world.
pub fn controlled_entity(world: &World) -> Option<Entity> {
    world
        .query::<&InputControlled>()
        .iter()
        .map(|(entity, _)| entity)
        .next()
}

/// The aim of every press of `action` in the current tick by the input-controlled `entity`, in
/// chronological order: its [`TickStartView`] turned by each press's mouse sample, with the
/// tick on screen (ADR-0009). Empty for an entity that is not controlled or has no view. Call
/// it after [`crate::input_look`] (a `Gameplay` system).
///
/// # Panics
///
/// If the `InputFrame` or `LookSettings` resources are missing (see [`crate::register`]).
pub fn press_aims(world: &World, entity: Entity, action: &str) -> Vec<Aim> {
    let Some(view) = world.get::<ViewAngles>(entity).map(|view| *view) else {
        return Vec::new();
    };
    if !world.contains::<InputControlled>(entity) {
        return Vec::new();
    }
    // Before the first `input_look` the view has not turned yet: it is the tick's start.
    let start = world
        .get::<TickStartView>(entity)
        .map_or(view, |start| start.angles());
    let frame = world.resource::<InputFrame>();
    let look = world.resource::<LookSettings>();
    frame
        .presses_of(action)
        .map(|press| Aim::at_press(start, press, frame.tick, &look))
        .collect()
}

/// The aim of every [`FIRE`] press in the current tick: one shot each (ADR-0009). As
/// [`press_aims`].
///
/// # Panics
///
/// As [`press_aims`].
pub fn fire_aims(world: &World, entity: Entity) -> Vec<Aim> {
    press_aims(world, entity, FIRE)
}

/// The movement the current tick's input asks of the input-controlled `entity`, along its view
/// yaw after the tick's mouse motion; `None` for an entity that is not controlled or has no
/// view.
///
/// # Panics
///
/// If the `InputFrame` resource is missing (see [`crate::register`]).
pub fn move_intent(world: &World, entity: Entity) -> Option<MoveIntent> {
    if !world.contains::<InputControlled>(entity) {
        return None;
    }
    let yaw = world.get::<ViewAngles>(entity)?.yaw;
    Some(MoveIntent::from_frame(&world.resource::<InputFrame>(), yaw))
}

/// The view to draw now for `entity`: its [`ViewAngles`] turned by the mouse motion the live
/// accumulator has not given to a tick yet ([`render_view`], ADR-0050), so the camera follows
/// the mouse between ticks; for other sources and entities that are not controlled, the view of
/// the last tick. `None` without a view.
///
/// # Panics
///
/// If the `LookSettings` resource is missing (see [`crate::register`]).
pub fn shown_view(world: &World, entity: Entity) -> Option<ViewAngles> {
    let view = *world.get::<ViewAngles>(entity)?;
    if !world.contains::<InputControlled>(entity) {
        return Some(view);
    }
    let pending = world
        .get_resource::<ActiveSource>()
        .and_then(|source| source.live().map(|live| live.pending_mouse_delta()))
        .filter(|pending| pending.is_finite())
        .unwrap_or(Vec2::ZERO);
    Some(render_view(
        view,
        pending,
        &world.resource::<LookSettings>(),
    ))
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec2;
    use ferro_core::{SimTime, Tick, TickRate};
    use ferro_ecs::World;

    use super::{controlled_entity, fire_aims, move_intent, press_aims, shown_view};
    use crate::accumulator::InputAccumulator;
    use crate::ecs::components::InputControlled;
    use crate::ecs::source::ActiveSource;
    use crate::ecs::systems::{input_look, input_read};
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::{InputFrame, Press};
    use crate::key::Key;
    use crate::view::ViewAngles;

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        crate::register(&mut world).expect("register");
        world.insert_resource(fixtures::look());
        world
    }

    fn shot(at: f32, mouse: [f32; 2], alpha: f32) -> Press {
        Press {
            at,
            mouse,
            ticks_behind: 1,
            alpha,
            ..Press::new("Fire")
        }
    }

    #[test]
    fn aims_start_from_the_view_at_the_tick_start() {
        let mut world = world();
        let bot = world.spawn(ViewAngles::new(10.0, 0.0)).expect("spawn");
        let player = world
            .spawn((InputControlled {}, ViewAngles::new(90.0, 0.0)))
            .expect("spawn");
        assert_eq!(controlled_entity(&world), Some(player));
        let mut frame = InputFrame::empty(Tick(5));
        frame.presses = vec![
            shot(0.25, [50.0, 0.0], 0.5),
            Press {
                at: 0.5,
                ..Press::new("Jump")
            },
            shot(0.75, [100.0, 0.0], 0.9),
        ];
        frame.mouse = [150.0, 0.0];
        world.insert_resource(frame);
        assert_eq!(
            fire_aims(&world, player).len(),
            2,
            "before the first input_look the view has not turned"
        );
        input_look(&mut world);

        let aims = fire_aims(&world, player);
        let look = fixtures::look();
        let start = ViewAngles::new(90.0, 0.0);
        assert_eq!(aims.len(), 2);
        assert_eq!(aims[0].view(), start.rotated(Vec2::new(50.0, 0.0), &look));
        assert_eq!(aims[1].view(), start.rotated(Vec2::new(100.0, 0.0), &look));
        assert_eq!((aims[0].at, aims[1].alpha), (0.25, 0.9));
        assert_eq!(aims[0].shown_tick, Some(Tick(4)));
        assert_eq!(
            *world.get::<ViewAngles>(player).expect("view"),
            start.rotated(Vec2::new(150.0, 0.0), &look),
            "the tick itself turns by its whole motion"
        );
        assert_eq!(press_aims(&world, player, "Jump").len(), 1);
        assert!(fire_aims(&world, bot).is_empty(), "not controlled");
        world.remove::<ViewAngles>(player);
        assert!(fire_aims(&world, player).is_empty(), "no view, no aim");
    }

    #[test]
    fn the_movement_follows_the_view_after_the_tick() {
        let mut world = world();
        let player = world
            .spawn((InputControlled {}, ViewAngles::new(0.0, 0.0)))
            .expect("spawn");
        let bot = world.spawn(ViewAngles::default()).expect("spawn");
        let mut frame = InputFrame::empty(Tick(0));
        frame.axes.insert("MoveForward".to_owned(), 1.0);
        frame.held.insert("Walk".to_owned());
        frame.mouse = [-1000.0, 0.0];
        world.insert_resource(frame);
        input_look(&mut world);
        let intent = move_intent(&world, player).expect("controlled");
        assert!((intent.yaw - 28.0).abs() < 1e-4, "{intent:?}");
        assert!(intent.walk && intent.forward == 1.0);
        assert_eq!(move_intent(&world, bot), None);
    }

    #[test]
    fn the_shown_view_adds_the_pending_mouse_motion() {
        let mut world = world();
        let player = world
            .spawn((InputControlled {}, ViewAngles::new(90.0, 0.0)))
            .expect("spawn");
        assert_eq!(
            shown_view(&world, player),
            Some(ViewAngles::new(90.0, 0.0)),
            "no source: the last tick's view"
        );
        world.insert_resource(ActiveSource::Live(InputAccumulator::new(
            fixtures::bindings(),
        )));
        world
            .resource_mut::<ActiveSource>()
            .live_mut()
            .expect("live")
            .push_all([
                RawEvent::new(0.1, RawInput::motion(100.0, 0.0)),
                RawEvent::new(0.2, RawInput::key_down(Key::KeyW)),
            ]);
        let shown = shown_view(&world, player).expect("view");
        assert!((shown.yaw - 87.2).abs() < 1e-4, "{shown:?}");
        input_read(&mut world);
        input_look(&mut world);
        assert_eq!(
            shown_view(&world, player),
            Some(shown),
            "the tick lands where the screen already was"
        );
        let unmarked = world.spawn(ViewAngles::new(3.0, 0.0)).expect("spawn");
        assert_eq!(
            shown_view(&world, unmarked),
            Some(ViewAngles::new(3.0, 0.0))
        );
        let empty = world.spawn_empty();
        assert_eq!(shown_view(&world, empty), None);
        assert_eq!(controlled_entity(&World::new()), None);
    }
}
