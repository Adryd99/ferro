//! The peek motion of the bots (ADR-0171): the programs of the bot of a round, relative to its
//! angle, and the free peek of the bots that no session drives, unchanged from the provisional
//! motion of M2 (out along their right and back, then a random pause).

use ferro_core::math::Vec3;
use ferro_core::{Rng, SimTime, Transform, WorldRng};
use ferro_ecs::{Without, World};

use crate::bot::BotRound;
use crate::components::{BotBrain, Health, PeekMotion, PeekPhase};

/// Name of the system and of the free peek's random stream.
pub const BOT_PEEK: &str = "bot_peek";

/// Moves every bot through its peek (a `Gameplay` system).
///
/// - The bot of a round (with a [`BotRound`]) runs its program when the round is on and it is
///   alive: it waits behind cover `cover_ticks`, goes out to `distance` at `speed`, stays out
///   `hold_ticks` (for good for a hold), comes back, and starts over ([`step_program`]).
/// - Any other bot makes the free peek: the first tick it is seen it gets a [`PeekMotion`]
///   anchored where it stands; then it waits, goes out to its peek's reach along its right,
///   comes back and waits `reaction_ms` plus a random extra of up to as much again, from the
///   stream `bot_peek` (asked for every tick, with or without bots). A dead bot stands still.
pub fn bot_peek(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let step = time.dt();
    {
        let mut rng = world.resource_mut::<WorldRng>();
        let stream = rng.stream(BOT_PEEK);
        {
            let mut new_bots = world.query_filtered::<
                (&BotBrain, &Transform),
                (Without<PeekMotion>, Without<BotRound>),
            >();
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
        for (_, (brain, motion, transform, health)) in &mut world.query_filtered::<(
            &BotBrain,
            &mut PeekMotion,
            &mut Transform,
            Option<&Health>,
        ), Without<BotRound>>()
        {
            if health.is_some_and(|health| !health.is_alive()) {
                continue;
            }
            free_step(brain, motion, step, time, stream);
            transform.translation =
                Vec3::from_array(motion.anchor) + transform.right() * motion.offset;
        }
    }
    for (_, (round, motion, transform, health)) in
        &mut world.query::<(&BotRound, &mut PeekMotion, &mut Transform, Option<&Health>)>()
    {
        if !round.active || health.is_some_and(|health| !health.is_alive()) {
            continue;
        }
        step_program(round, motion, step);
        transform.translation =
            Vec3::from_array(motion.anchor) + Vec3::from_array(round.direction) * motion.offset;
    }
}

/// One tick of the program of the bot of a round (ADR-0171): `Waiting` counts down and then
/// turns to `Out` without moving; `Out` moves `speed × step` and on arrival stands exactly at
/// `distance`, then `Back` without a pause, `Holding` otherwise; `Holding` counts its pause
/// down and turns to `Back` at zero (a hold never does); `Back` moves to cover, then `Waiting`
/// with the cover pause.
pub fn step_program(round: &BotRound, motion: &mut PeekMotion, step: f32) {
    match motion.phase {
        PeekPhase::Waiting if motion.wait_ticks > 0 => motion.wait_ticks -= 1,
        PeekPhase::Waiting => motion.phase = PeekPhase::Out,
        PeekPhase::Out => {
            motion.offset += round.speed * step;
            if motion.offset >= round.distance {
                motion.offset = round.distance;
                match round.hold_ticks {
                    Some(0) => motion.phase = PeekPhase::Back,
                    Some(hold) => {
                        motion.phase = PeekPhase::Holding;
                        motion.wait_ticks = hold;
                    }
                    None => {
                        motion.phase = PeekPhase::Holding;
                        motion.wait_ticks = 0;
                    }
                }
            }
        }
        PeekPhase::Holding => {
            if round.hold_ticks.is_some() {
                motion.wait_ticks = motion.wait_ticks.saturating_sub(1);
                if motion.wait_ticks == 0 {
                    motion.phase = PeekPhase::Back;
                }
            }
        }
        PeekPhase::Back => {
            motion.offset -= round.speed * step;
            if motion.offset <= 0.0 {
                motion.offset = 0.0;
                motion.phase = PeekPhase::Waiting;
                motion.wait_ticks = round.cover_ticks;
            }
        }
    }
}

/// One tick of the free peek, exactly the provisional motion of M2.
fn free_step(brain: &BotBrain, motion: &mut PeekMotion, step: f32, time: SimTime, rng: &mut Rng) {
    let (reach, speed) = brain.peek.reach();
    match motion.phase {
        PeekPhase::Waiting if motion.wait_ticks > 0 => motion.wait_ticks -= 1,
        PeekPhase::Waiting if reach > 0.0 => motion.phase = PeekPhase::Out,
        PeekPhase::Waiting => motion.wait_ticks = pause(brain, time, rng),
        PeekPhase::Out => {
            motion.offset += speed * step;
            if motion.offset >= reach {
                motion.offset = reach;
                motion.phase = PeekPhase::Back;
            }
        }
        // A free peek never holds; a motion written by hand comes back.
        PeekPhase::Holding => motion.phase = PeekPhase::Back,
        PeekPhase::Back => {
            motion.offset -= speed * step;
            if motion.offset <= 0.0 {
                motion.offset = 0.0;
                motion.phase = PeekPhase::Waiting;
                motion.wait_ticks = pause(brain, time, rng);
            }
        }
    }
}

/// Ticks to wait behind cover in the free peek: the reaction time plus a random extra of up to
/// as much again.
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

    use super::{bot_peek, step_program};
    use crate::bot::BotRound;
    use crate::components::{BotBrain, Health, Peek, PeekMotion, PeekPhase};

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

    #[test]
    fn a_dead_free_bot_stands_still() {
        let (mut world, bot) = world(Peek::Wide);
        world
            .insert(bot, Health::new(150))
            .expect("the bot is alive");
        tick(&mut world);
        for _ in 0..40 {
            tick(&mut world);
        }
        let out = world.get::<Transform>(bot).expect("transform").translation;
        world.get_mut::<Health>(bot).expect("health").take(150);
        for _ in 0..40 {
            tick(&mut world);
        }
        assert_eq!(
            world.get::<Transform>(bot).expect("transform").translation,
            out
        );
    }

    /// The round of a bot that peeks `distance` m along +X at 16 m/s: 0.125 m per tick at
    /// 128 Hz, exact in `f32`.
    fn program(distance: f32, hold_ticks: Option<u32>) -> BotRound {
        BotRound {
            active: true,
            direction: [1.0, 0.0, 0.0],
            distance,
            speed: 16.0,
            hold_ticks,
            cover_ticks: 2,
            ..BotRound::waiting(Entity::from_raw(9, 0))
        }
    }

    /// The (phase, offset) after each of `ticks` ticks of `round`'s program from cover.
    fn run(round: &BotRound, ticks: usize) -> Vec<(PeekPhase, f32)> {
        let mut motion = PeekMotion {
            anchor: [0.0; 3],
            offset: 0.0,
            phase: PeekPhase::Waiting,
            wait_ticks: round.cover_ticks,
        };
        (0..ticks)
            .map(|_| {
                step_program(round, &mut motion, 1.0 / 128.0);
                (motion.phase, motion.offset)
            })
            .collect()
    }

    #[test]
    fn programs_go_out_pause_and_come_back_at_known_ticks() {
        use PeekPhase::{Back, Holding, Out, Waiting};
        // A wide or shoulder peek: out to 0.375 m, there for 1 + 2 ticks, back, then the
        // cover pause.
        assert_eq!(
            run(&program(0.375, Some(2)), 13),
            [
                (Waiting, 0.0),
                (Waiting, 0.0),
                (Out, 0.0),
                (Out, 0.125),
                (Out, 0.25),
                (Holding, 0.375),
                (Holding, 0.375),
                (Back, 0.375),
                (Back, 0.25),
                (Back, 0.125),
                (Waiting, 0.0),
                (Waiting, 0.0),
                (Waiting, 0.0),
            ]
        );
        // A jiggle comes straight back.
        assert_eq!(
            run(&program(0.25, Some(0)), 7),
            [
                (Waiting, 0.0),
                (Waiting, 0.0),
                (Out, 0.0),
                (Out, 0.125),
                (Back, 0.25),
                (Back, 0.125),
                (Waiting, 0.0),
            ]
        );
        // A hold stays out.
        let hold = run(&program(0.25, None), 30);
        assert_eq!(hold[4], (Holding, 0.25));
        assert!(hold[4..].iter().all(|state| *state == (Holding, 0.25)));
    }

    #[test]
    fn the_bot_of_a_round_moves_along_its_angle_and_free_bots_keep_their_peek() {
        let (mut world, free) = world(Peek::Wide);
        let round = BotRound {
            direction: [0.0, 0.0, -1.0],
            ..program(0.3, Some(1))
        };
        let anchor = [5.0, 0.0, 5.0];
        let driven = world
            .spawn((
                BotBrain {
                    reaction_ms: 100,
                    peek: Peek::Wide,
                },
                Transform::from_translation(Vec3::from_array(anchor)),
                round,
                PeekMotion {
                    anchor,
                    offset: 0.0,
                    phase: PeekPhase::Waiting,
                    wait_ticks: 0,
                },
            ))
            .expect("driven");
        // The same free bot alone, for comparison.
        let (mut alone, single) = self::world(Peek::Wide);
        let (mut farthest, mut returned) = (0.0_f32, false);
        for _ in 0..60 {
            tick(&mut world);
            tick(&mut alone);
            assert_eq!(
                world.get::<PeekMotion>(free).map(|m| m.clone()),
                alone.get::<PeekMotion>(single).map(|m| m.clone()),
                "the bot of a round changes nothing of the free peek"
            );
            let motion = world.get::<PeekMotion>(driven).expect("motion").clone();
            let at = world
                .get::<Transform>(driven)
                .expect("transform")
                .translation;
            let expected = Vec3::new(5.0, 0.0, 5.0 - motion.offset);
            assert!(at.abs_diff_eq(expected, 1e-6), "{at} vs {expected}");
            farthest = farthest.max(motion.offset);
            returned |= farthest > 0.0 && motion.phase == PeekPhase::Waiting;
        }
        assert!(
            (farthest - 0.3).abs() < 1e-6,
            "out to its distance: {farthest}"
        );
        assert!(returned, "and back behind cover");
        // An inactive round stands still.
        if let Some(round) = world.get_mut::<BotRound>(driven) {
            round.active = false;
        }
        if let Some(motion) = world.get_mut::<PeekMotion>(driven) {
            motion.phase = PeekPhase::Out;
        }
        let before = world.get::<PeekMotion>(driven).expect("motion").clone();
        for _ in 0..5 {
            tick(&mut world);
        }
        assert_eq!(
            world.get::<PeekMotion>(driven).map(|m| m.clone()),
            Some(before)
        );
    }
}
