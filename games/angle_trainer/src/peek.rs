//! The peek motion of the bots: out from behind cover along their right and back, then a
//! random pause (a placeholder of M9's bot behaviour that gives the determinism tests a world
//! that changes every tick, with random numbers and moving parents).

use ferro_core::math::Vec3;
use ferro_core::{Rng, SimTime, Transform, WorldRng};
use ferro_ecs::{Without, World};

use crate::components::{BotBrain, PeekMotion, PeekPhase};

/// Name of the system and of its random stream.
pub const BOT_PEEK: &str = "bot_peek";

/// Moves every bot through its peek (a `Gameplay` system): a bot first seen gets a
/// [`PeekMotion`] anchored where it stands; then it waits, goes out to its peek's reach, comes
/// back and waits `reaction_ms` plus a random extra of up to as much again.
pub fn bot_peek(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let mut rng = world.resource_mut::<WorldRng>();
    let stream = rng.stream(BOT_PEEK);
    {
        let mut new_bots = world.query_filtered::<(&BotBrain, &Transform), Without<PeekMotion>>();
        let mut commands = world.commands();
        for (entity, (brain, transform)) in &mut new_bots {
            commands.insert(
                entity,
                PeekMotion {
                    anchor: transform.translation.to_array(),
                    offset: 0.0,
                    phase: PeekPhase::Waiting,
                    wait_ticks: pause(brain, time, stream),
                },
            );
        }
    }
    let step = time.dt();
    for (_, (brain, motion, transform)) in
        &mut world.query::<(&BotBrain, &mut PeekMotion, &mut Transform)>()
    {
        let (reach, speed) = brain.peek.reach();
        match motion.phase {
            PeekPhase::Waiting if motion.wait_ticks > 0 => motion.wait_ticks -= 1,
            PeekPhase::Waiting if reach > 0.0 => motion.phase = PeekPhase::Out,
            PeekPhase::Waiting => motion.wait_ticks = pause(brain, time, stream),
            PeekPhase::Out => {
                motion.offset += speed * step;
                if motion.offset >= reach {
                    motion.offset = reach;
                    motion.phase = PeekPhase::Back;
                }
            }
            PeekPhase::Back => {
                motion.offset -= speed * step;
                if motion.offset <= 0.0 {
                    motion.offset = 0.0;
                    motion.phase = PeekPhase::Waiting;
                    motion.wait_ticks = pause(brain, time, stream);
                }
            }
        }
        transform.translation = Vec3::from_array(motion.anchor) + transform.right() * motion.offset;
    }
}

/// Ticks to wait behind cover: the reaction time plus a random extra of up to as much again.
fn pause(brain: &BotBrain, time: SimTime, stream: &mut Rng) -> u32 {
    let reaction = u64::from(brain.reaction_ms) * u64::from(time.rate.hz()) / 1000;
    let reaction = u32::try_from(reaction).unwrap_or(u32::MAX);
    reaction.saturating_add(stream.range(0..=reaction))
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, TickRate, Transform, WorldRng};
    use ferro_ecs::{Entity, World};

    use super::bot_peek;
    use crate::components::{BotBrain, Peek, PeekMotion, PeekPhase};

    /// A world at 100 Hz with one bot facing -Z (its right is +X).
    fn world(peek: Peek) -> (World, Entity) {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::new(100).expect("rate")));
        world.insert_resource(WorldRng::new(3));
        let bot = world
            .spawn((
                BotBrain {
                    reaction_ms: 100,
                    peek,
                },
                Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
            ))
            .expect("spawn");
        (world, bot)
    }

    fn tick(world: &mut World) {
        bot_peek(world);
        world.apply_commands();
    }

    #[test]
    fn a_new_bot_waits_then_peeks_out_to_its_reach_and_back() {
        let (mut world, bot) = world(Peek::Jiggle);
        tick(&mut world);
        let motion = world.get::<PeekMotion>(bot).expect("added").clone();
        assert_eq!(motion.anchor, [1.0, 0.0, 0.0]);
        assert_eq!(motion.phase, PeekPhase::Waiting);
        assert!(
            (10..=20).contains(&motion.wait_ticks),
            "100 ms at 100 Hz plus up to as much again: {}",
            motion.wait_ticks
        );
        let mut farthest = 0.0_f32;
        let mut phases = vec![PeekPhase::Waiting];
        for _ in 0..200 {
            tick(&mut world);
            let phase = world.get::<PeekMotion>(bot).expect("motion").phase;
            if phases.last() != Some(&phase) {
                phases.push(phase);
            }
            let x = world
                .get::<Transform>(bot)
                .expect("transform")
                .translation
                .x;
            farthest = farthest.max(x - 1.0);
        }
        assert!(
            (farthest - 0.4).abs() < 1e-6,
            "a jiggle reaches 0.4 m: {farthest}"
        );
        assert_eq!(
            &phases[..4],
            [
                PeekPhase::Waiting,
                PeekPhase::Out,
                PeekPhase::Back,
                PeekPhase::Waiting
            ]
        );
    }

    #[test]
    fn a_holding_bot_never_moves() {
        let (mut world, bot) = world(Peek::Hold);
        for _ in 0..300 {
            tick(&mut world);
        }
        assert_eq!(
            world.get::<Transform>(bot).map(|t| t.translation),
            Some(Vec3::new(1.0, 0.0, 0.0))
        );
        assert_eq!(
            world.get::<PeekMotion>(bot).map(|m| m.phase),
            Some(PeekPhase::Waiting)
        );
    }
}
