//! The systems of the `Input` phase, in the order of [`crate::SYSTEMS`] (ADR-0052).

use ferro_core::SimTime;
use ferro_ecs::{Entity, With, Without, World};

use crate::ecs::components::{InputControlled, TickStartView};
use crate::ecs::recorder::ActiveRecorder;
use crate::ecs::source::ActiveSource;
use crate::frame::InputFrame;
use crate::source::InputSource;
use crate::view::{LookSettings, ViewAngles};

/// `input_read`: asks the [`ActiveSource`] for the frame of the tick being simulated
/// (`SimTime.tick`) and stores it as the [`InputFrame`] resource; without a source the frame is
/// empty. The stored frame always names the tick it was read for. A live source closes the
/// accumulator's open tick: the raw events pushed since the previous tick belong to this one.
///
/// # Panics
///
/// If `SimTime` is not in the world (the app always inserts it).
pub fn input_read(world: &mut World) {
    let tick = world.resource::<SimTime>().tick;
    let mut frame = match world.get_resource_mut::<ActiveSource>() {
        Some(mut source) => source.frame(tick),
        None => InputFrame::empty(tick),
    };
    frame.tick = tick;
    world.insert_resource(frame);
}

/// `input_record`: while an [`ActiveRecorder`] is in the world, adds the tick's frame to it,
/// read with the world's [`LookSettings`].
///
/// # Panics
///
/// If a recorder is present without the `InputFrame` or `LookSettings` resources (both are
/// inserted by [`crate::register`]).
pub fn input_record(world: &mut World) {
    let world: &World = world;
    let Some(mut recorder) = world.get_resource_mut::<ActiveRecorder>() else {
        return;
    };
    let frame = world.resource::<InputFrame>();
    let look = world.resource::<LookSettings>();
    recorder.record(&frame, &look);
}

/// `input_look`: for every entity with [`InputControlled`] and [`ViewAngles`], copies the view
/// into [`TickStartView`] (adding the component if missing), then turns the view by the frame's
/// raw mouse counts with the world's [`LookSettings`] (ADR-0050). Counts that are not finite
/// (a faulty custom source) do not turn.
///
/// # Panics
///
/// If the `InputFrame` or `LookSettings` resources are missing (see [`crate::register`]).
pub fn input_look(world: &mut World) {
    let missing: Vec<(Entity, ViewAngles)> = world
        .query_filtered::<&ViewAngles, (With<InputControlled>, Without<TickStartView>)>()
        .iter()
        .map(|(entity, view)| (entity, *view))
        .collect();
    for (entity, view) in missing {
        world
            .insert(entity, TickStartView::from(view))
            .expect("the query above found the entity alive");
    }
    let world: &World = world;
    let counts = world.resource::<InputFrame>().mouse_delta();
    let look = *world.resource::<LookSettings>();
    let counts = if counts.is_finite() {
        counts
    } else {
        ferro_core::math::Vec2::ZERO
    };
    let mut views =
        world.query_filtered::<(&mut ViewAngles, &mut TickStartView), With<InputControlled>>();
    for (_, (view, start)) in &mut views {
        *start = TickStartView::from(*view);
        *view = view.rotated(counts, &look);
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec2;
    use ferro_core::{SimTime, Tick, TickRate};
    use ferro_ecs::World;

    use super::{input_look, input_read, input_record};
    use crate::accumulator::InputAccumulator;
    use crate::ecs::components::{InputControlled, TickStartView};
    use crate::ecs::recorder::ActiveRecorder;
    use crate::ecs::source::ActiveSource;
    use crate::event::{RawEvent, RawInput};
    use crate::fixtures;
    use crate::frame::InputFrame;
    use crate::recording::InputRecorder;
    use crate::source::InputSource;
    use crate::view::{LookSettings, ViewAngles};

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        crate::register(&mut world).expect("register");
        world.insert_resource(fixtures::look());
        world
    }

    /// A source that returns frames labeled with a wrong tick and broken mouse counts.
    struct Broken;

    impl InputSource for Broken {
        fn frame(&mut self, _tick: Tick) -> InputFrame {
            let mut frame = InputFrame::empty(Tick(999));
            frame.mouse = [f32::NAN, 3.0];
            frame
        }
    }

    #[test]
    fn without_a_source_every_tick_is_empty() {
        let mut world = world();
        world.resource_mut::<SimTime>().tick = Tick(7);
        input_read(&mut world);
        assert_eq!(*world.resource::<InputFrame>(), InputFrame::empty(Tick(7)));
    }

    #[test]
    fn the_frame_names_the_tick_it_was_read_for() {
        let mut world = world();
        world.insert_resource(ActiveSource::Custom(Box::new(Broken)));
        world.resource_mut::<SimTime>().tick = Tick(3);
        input_read(&mut world);
        assert_eq!(world.resource::<InputFrame>().tick, Tick(3));
        let player = world
            .spawn((InputControlled {}, ViewAngles::new(20.0, 1.0)))
            .expect("spawn");
        input_look(&mut world);
        assert_eq!(
            *world.get::<ViewAngles>(player).expect("view"),
            ViewAngles::new(20.0, 1.0),
            "counts that are not finite do not turn"
        );
    }

    #[test]
    fn a_live_source_closes_the_open_tick() {
        let mut world = world();
        world.insert_resource(ActiveSource::Live(InputAccumulator::new(
            fixtures::bindings(),
        )));
        world
            .resource_mut::<ActiveSource>()
            .live_mut()
            .expect("live")
            .push(RawEvent::new(0.25, RawInput::motion(10.0, 0.0)));
        input_read(&mut world);
        let frame = world.resource::<InputFrame>().clone();
        assert_eq!((frame.tick, frame.mouse), (Tick(0), [10.0, 0.0]));
        let source = world.resource::<ActiveSource>();
        let pending = source.live().expect("live").pending_mouse_delta();
        assert_eq!(pending, Vec2::ZERO, "the next tick starts from zero");
    }

    #[test]
    fn only_controlled_entities_turn_and_remember_the_tick_start() {
        let mut world = world();
        let player = world
            .spawn((InputControlled {}, ViewAngles::new(90.0, 0.0)))
            .expect("spawn");
        let bot = world.spawn(ViewAngles::new(45.0, 0.0)).expect("spawn");
        let marker_only = world.spawn(InputControlled {}).expect("spawn");
        let mut frame = InputFrame::empty(Tick(0));
        frame.mouse = [100.0, -50.0];
        world.insert_resource(frame);
        input_look(&mut world);

        let view = *world.get::<ViewAngles>(player).expect("view");
        assert_eq!(
            view,
            ViewAngles::new(90.0, 0.0).rotated(Vec2::new(100.0, -50.0), &fixtures::look())
        );
        assert_eq!(
            world.get::<TickStartView>(player).expect("added").angles(),
            ViewAngles::new(90.0, 0.0)
        );
        assert_eq!(
            *world.get::<ViewAngles>(bot).expect("view"),
            ViewAngles::new(45.0, 0.0),
            "not controlled"
        );
        assert!(!world.contains::<TickStartView>(bot));
        assert!(
            !world.contains::<TickStartView>(marker_only),
            "nothing to turn"
        );

        // The next tick starts where this one ended.
        world.insert_resource(InputFrame::empty(Tick(1)));
        input_look(&mut world);
        assert_eq!(
            world.get::<TickStartView>(player).expect("start").angles(),
            view
        );
        assert_eq!(*world.get::<ViewAngles>(player).expect("view"), view);
    }

    #[test]
    fn the_world_look_settings_turn_the_view() {
        let mut world = world();
        world.insert_resource(LookSettings {
            invert_y: true,
            ..fixtures::look()
        });
        let player = world
            .spawn((InputControlled {}, ViewAngles::default()))
            .expect("spawn");
        let mut frame = InputFrame::empty(Tick(0));
        frame.mouse = [0.0, -100_000.0];
        world.insert_resource(frame);
        input_look(&mut world);
        assert_eq!(
            world.get::<ViewAngles>(player).expect("view").pitch,
            -89.0,
            "inverted: moving the mouse forward looks down, clamped"
        );
    }

    #[test]
    fn records_only_while_a_recorder_is_present() {
        let mut world = world();
        input_read(&mut world);
        input_record(&mut world); // No recorder: nothing happens.
        world.insert_resource(ActiveRecorder::new(InputRecorder::new(
            TickRate::DEFAULT,
            &fixtures::bindings(),
            fixtures::look(),
        )));
        input_record(&mut world);
        world.resource_mut::<SimTime>().advance();
        input_read(&mut world);
        input_record(&mut world);
        let recorder = world.remove_resource::<ActiveRecorder>().expect("recorder");
        assert_eq!(recorder.finish().expect("valid").ticks, 2);
    }
}
