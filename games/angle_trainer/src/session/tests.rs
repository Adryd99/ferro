//! The round state machine on a small hand-made world (ADR-0172).

use std::collections::BTreeSet;

use ferro_app::gameplay::{Eye, PoseHistory, eye_rotation};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, Tick, TickRate, Transform, WorldRng};
use ferro_ecs::{Entity, Name, World};
use ferro_input::ViewAngles;
use ferro_physics::{MoveState, Pose};
use ferro_scene::Attachment;

use super::start::yaw_degrees;
use super::{
    AngleOrder, RoundEnded, RoundOutcome, RoundStarted, SessionEnded, SessionLength, SessionPhase,
    SessionPlan, SessionState, round_end, round_start, session,
};
use crate::angle::{Angle, Side};
use crate::bot::BotRound;
use crate::components::{BotBrain, Health, Peek, PeekMotion, PeekPhase, SpawnPoint};
use crate::difficulty::Difficulty;
use crate::logs::errors;
use crate::stats::{RoundStats, SessionStats, StatsSummary};
use crate::weapon::{Weapon, WeaponState};

/// A plan of `length` over the three angles, 2 ticks of delay and 10 of timeout at 128 Hz.
fn plan(length: SessionLength, order: AngleOrder) -> SessionPlan {
    SessionPlan {
        bot: "bot_1".to_owned(),
        player: "player".to_owned(),
        length,
        angles: Vec::new(),
        order,
        round_delay_ms: 16,   // 2.048 ticks: 3
        round_timeout_ms: 78, // 9.98 ticks: 10
        fov: crate::settings::FovSetting::default(),
    }
}

struct Session {
    world: World,
    session: Entity,
    bot: Entity,
    player: Entity,
    angles: [Entity; 3],
}

impl Session {
    fn new(plan: SessionPlan) -> Self {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        world.insert_resource(WorldRng::new(21));
        for result in [
            world.register_event::<RoundStarted>(),
            world.register_event::<RoundEnded>(),
            world.register_event::<SessionEnded>(),
            world.register_event::<crate::weapon::ReloadStarted>(),
        ] {
            result.expect("event");
        }
        let session = world
            .spawn((Name::new("session"), Transform::default(), plan))
            .expect("session");
        world
            .spawn((
                Name::new("session/difficulty"),
                crate::difficulty::tests::medium(),
                Attachment {
                    parent: session,
                    local: Transform::default(),
                },
            ))
            .expect("difficulty");
        let mut angles = Vec::new();
        for (i, x) in [-5.0_f32, 0.0, 5.0].into_iter().enumerate() {
            let start = format!("start_{i}");
            world
                .spawn((
                    Name::new(start.clone()),
                    SpawnPoint,
                    Transform {
                        translation: Vec3::new(x, 0.0, 10.0),
                        ..Transform::from_yaw_degrees(30.0 * i as f32)
                    },
                ))
                .expect("start");
            let angle = world
                .spawn((
                    Name::new(format!("angle_{i}")),
                    Angle {
                        start,
                        side: Side::Left,
                        ..Angle::default()
                    },
                    Transform {
                        translation: Vec3::new(x, 0.0, 0.0),
                        ..Transform::from_yaw_degrees(180.0)
                    },
                ))
                .expect("angle");
            angles.push(angle);
        }
        let bot = world
            .spawn((
                Name::new("bot_1"),
                Transform::from_translation(Vec3::new(0.0, 0.0, -30.0)),
                BotBrain {
                    reaction_ms: 250,
                    peek: Peek::Jiggle,
                },
                Health::new(150),
                PoseHistory::new(Tick(0), Pose::default()),
            ))
            .expect("bot");
        let player = world
            .spawn((
                Name::new("player"),
                Transform::default(),
                Health::new(100),
                ViewAngles::new(90.0, 10.0),
                MoveState {
                    velocity: Vec3::X,
                    grounded: true,
                },
            ))
            .expect("player");
        world
            .spawn((
                Name::new("player/eye"),
                Eye {},
                Attachment {
                    parent: player,
                    local: Transform {
                        translation: Vec3::new(0.0, 1.62, 0.0),
                        rotation: eye_rotation(ViewAngles::new(90.0, 10.0)),
                        ..Transform::default()
                    },
                },
            ))
            .expect("eye");
        world
            .spawn((
                Name::new("player/weapon"),
                crate::weapon::tests::rifle(),
                Attachment {
                    parent: player,
                    local: Transform::default(),
                },
            ))
            .expect("weapon");
        let angles = [angles[0], angles[1], angles[2]];
        Self {
            world,
            session,
            bot,
            player,
            angles,
        }
    }

    /// Runs the session's systems for one tick, as the app does: events of the previous tick
    /// dropped, then `PreUpdate`, the end of `Gameplay` and the end of `Physics`, then the
    /// clock.
    fn tick(&mut self) {
        self.world.clear_events();
        session(&mut self.world);
        round_end(&mut self.world);
        round_start(&mut self.world);
        self.world.resource_mut::<SimTime>().advance();
    }

    /// The tick about to run.
    fn now(&self) -> u64 {
        self.world.resource::<SimTime>().tick.0
    }

    fn state(&self) -> SessionState {
        self.world
            .get::<SessionState>(self.session)
            .expect("started")
            .clone()
    }

    fn kill(&mut self, entity: Entity) {
        self.world
            .get_mut::<Health>(entity)
            .expect("health")
            .take(1000);
    }

    /// Runs until the session is `phase` (at most `limit` ticks); returns the ticks run.
    fn until(&mut self, phase: SessionPhase, limit: u64) -> u64 {
        for ran in 0..limit {
            if self
                .world
                .get::<SessionState>(self.session)
                .map(|s| s.phase)
                == Some(phase)
            {
                return ran;
            }
            self.tick();
        }
        panic!("the session never reached {phase:?} in {limit} ticks");
    }
}

#[test]
fn a_session_waits_then_places_the_round_at_the_end_of_the_tick_before() {
    let mut s = Session::new(plan(SessionLength::Rounds(3), AngleOrder::Fixed));
    s.tick();
    let state = s.state();
    assert_eq!(state.phase, SessionPhase::Waiting);
    assert!(state.problems.is_empty(), "{:?}", state.problems);
    assert_eq!(
        state.angles, s.angles,
        "every angle of the scene, in entity order"
    );
    assert_eq!(
        state.next_round_at,
        Tick(3),
        "the delay before the first round"
    );
    let waiting = s
        .world
        .get::<BotRound>(s.bot)
        .expect("the bot is taken")
        .clone();
    assert_eq!((waiting.active, waiting.target), (false, Some(s.player)));
    s.tick();
    assert_eq!(s.state().phase, SessionPhase::Waiting);
    // Tick 2 places the round whose first tick is 3, at its end.
    s.tick();
    assert_eq!(s.now(), 3);
    let state = s.state();
    assert_eq!(
        (
            state.phase,
            state.round,
            state.round_started,
            state.round_ends_at
        ),
        (SessionPhase::Live, 1, Tick(3), Tick(13))
    );
    assert!(
        s.world.events::<RoundStarted>().is_empty(),
        "announced in its first tick"
    );
    // The bot behind the first angle, facing as it faces, with the round's draws.
    let bot = s
        .world
        .get::<Transform>(s.bot)
        .expect("transform")
        .translation;
    assert_eq!(bot, Vec3::new(-5.0, 0.0, 0.0));
    let brain = s.world.get::<BotBrain>(s.bot).expect("brain").clone();
    assert!((250..=350).contains(&brain.reaction_ms), "{brain:?}");
    let round = s.world.get::<BotRound>(s.bot).expect("round").clone();
    assert!(round.active);
    assert_eq!(round.next_shot, Tick(3), "from the round's first tick");
    assert_eq!(
        round.reaction_ticks,
        crate::ticks::ticks_for_ms(brain.reaction_ms, TickRate::DEFAULT)
    );
    // Facing +Z, its left is +X.
    assert!(Vec3::from_array(round.direction).abs_diff_eq(Vec3::X, 1e-6));
    let motion = s.world.get::<PeekMotion>(s.bot).expect("motion").clone();
    assert_eq!((motion.phase, motion.offset), (PeekPhase::Waiting, 0.0));
    assert_eq!(motion.wait_ticks, round.cover_ticks);
    assert!(
        !s.world.contains::<PoseHistory>(s.bot),
        "a new history from the new pose"
    );
    // The player at the angle's start, looking where it looks, level, still: the eye has the
    // level view too, so the screen shows it when the round's first tick starts.
    let player = *s.world.get::<Transform>(s.player).expect("transform");
    assert_eq!(player.translation, Vec3::new(-5.0, 0.0, 10.0));
    let view = *s.world.get::<ViewAngles>(s.player).expect("view");
    assert_eq!((view.yaw, view.pitch), (0.0, 0.0));
    let eye = s.world.find_by_name("player/eye").expect("eye");
    let local = s.world.get::<Attachment>(eye).expect("attached").local;
    assert_eq!(local.rotation, Quat::IDENTITY, "pitch 0");
    assert_eq!(local.translation, Vec3::new(0.0, 1.62, 0.0), "where it was");
    assert_eq!(
        s.world.get::<MoveState>(s.player).expect("move").velocity,
        Vec3::ZERO
    );
    let weapon = s.world.find_by_name("player/weapon").expect("weapon");
    let refilled = s
        .world
        .get::<WeaponState>(weapon)
        .expect("refilled")
        .clone();
    assert_eq!((refilled.ammo, refilled.next_fire), (3, Tick(3)));
    // Tick 3, the round's first: the session announces it.
    s.world.clear_events();
    super::session(&mut s.world);
    let started = s.world.events::<RoundStarted>().to_vec();
    assert_eq!(started.len(), 1);
    assert_eq!(
        (started[0].round, started[0].angle, started[0].tick),
        (1, s.angles[0], Tick(3))
    );
    assert_eq!(
        (started[0].peek, started[0].reaction_ms),
        (brain.peek, brain.reaction_ms)
    );
    s.world.resource_mut::<SimTime>().advance();
    s.world.clear_events();
    super::session(&mut s.world);
    assert!(
        s.world.events::<RoundStarted>().is_empty(),
        "once: the next tick is no round's first"
    );
}

#[test]
fn a_round_ends_in_the_state_of_its_last_tick_even_without_a_pause() {
    let mut s = Session::new(SessionPlan {
        round_delay_ms: 0,
        ..plan(SessionLength::Rounds(2), AngleOrder::Fixed)
    });
    s.tick();
    // The first round is placed at the end of the session's first tick.
    let state = s.state();
    assert_eq!(
        (state.phase, state.round_started),
        (SessionPhase::Live, Tick(1))
    );
    s.kill(s.bot);
    s.tick();
    // The state of tick 1 still shows the dead bot; the next round is placed at the end of
    // tick 2.
    let state = s.state();
    assert_eq!(
        (state.phase, state.kills, state.next_round_at),
        (SessionPhase::Waiting, 1, Tick(3))
    );
    assert_eq!(
        s.world.get::<Health>(s.bot).expect("health").current,
        Some(0)
    );
    s.tick();
    let state = s.state();
    assert_eq!(
        (state.phase, state.round, state.round_started),
        (SessionPhase::Live, 2, Tick(3))
    );
    assert_eq!(s.world.get::<Health>(s.bot).expect("health").current, None);
}

#[test]
fn a_timed_session_ends_between_rounds_in_its_last_tick() {
    // 1 second (128 ticks), and a pause of 2 s before the first round: no round ever starts.
    let mut s = Session::new(SessionPlan {
        round_delay_ms: 2000,
        ..plan(SessionLength::Seconds(1), AngleOrder::Fixed)
    });
    let mut ended = Vec::new();
    for _ in 0..140 {
        let tick = s.now();
        s.tick();
        ended.extend(
            s.world
                .events::<SessionEnded>()
                .iter()
                .map(|e| (tick, e.clone())),
        );
    }
    assert_eq!(ended.len(), 1);
    let (tick, summary) = &ended[0];
    assert_eq!((*tick, summary.rounds, summary.ticks), (127, 0, 128));
    let state = s.state();
    assert_eq!(
        (state.phase, state.ended),
        (SessionPhase::Finished, Some(Tick(127)))
    );
}

#[test]
fn rounds_end_on_a_kill_a_death_or_a_timeout() {
    let mut s = Session::new(plan(SessionLength::Rounds(3), AngleOrder::Fixed));
    s.until(SessionPhase::Live, 10);
    // The round was placed at the end of tick 2; tick 3, its first, is about to run.
    let first = s.now();
    assert_eq!(first, 3);
    s.kill(s.bot);
    s.world.clear_events();
    round_end(&mut s.world);
    let ended = s.world.events::<RoundEnded>().to_vec();
    assert_eq!(ended.len(), 1);
    assert_eq!(
        (ended[0].round, ended[0].outcome, ended[0].angle),
        (1, RoundOutcome::Kill, s.angles[0])
    );
    assert_eq!((ended[0].started.0, ended[0].ended.0), (first, first));
    let state = s.state();
    assert_eq!((state.phase, state.kills), (SessionPhase::Waiting, 1));
    assert_eq!(
        state.next_round_at,
        Tick(first + 1 + 3),
        "the delay after the round"
    );
    assert!(!s.world.get::<BotRound>(s.bot).expect("round").active);
    round_start(&mut s.world);
    assert_eq!(s.state().phase, SessionPhase::Waiting, "not yet");
    s.world.resource_mut::<SimTime>().advance();

    // The second round: the bot is healed and goes behind the second angle; the player dies.
    s.until(SessionPhase::Live, 10);
    assert_eq!(s.world.get::<Health>(s.bot).expect("health").current, None);
    assert_eq!(s.state().angle, Some(s.angles[1]));
    s.kill(s.player);
    s.tick();
    let state = s.state();
    assert_eq!(
        (state.deaths, state.results[1].outcome),
        (1, RoundOutcome::Death)
    );

    // The third round times out after exactly 10 ticks, and the session is over.
    let live = s.until(SessionPhase::Live, 10);
    assert!(live > 0);
    assert_eq!(
        s.world.get::<Health>(s.player).expect("health").current,
        None
    );
    let start = s.now();
    let ran = s.until(SessionPhase::Finished, 20);
    assert_eq!(ran, 10, "the round's 10 ticks");
    let state = s.state();
    let last = state.results.last().expect("a result").clone();
    assert_eq!(
        (last.outcome, last.started.0, last.ended.0),
        (RoundOutcome::Timeout, start, start + 9)
    );
    assert_eq!(
        (state.kills, state.deaths, state.timeouts, state.round),
        (1, 1, 1, 3)
    );
    let summary = s.world.events::<SessionEnded>().to_vec();
    assert_eq!(summary.len(), 1);
    assert_eq!(
        (
            summary[0].rounds,
            summary[0].kills,
            summary[0].deaths,
            summary[0].timeouts
        ),
        (3, 1, 1, 1)
    );
    assert_eq!(
        summary[0].ticks,
        start + 10,
        "from tick 0 to the end of the last round"
    );
    for _ in 0..50 {
        s.tick();
        assert_eq!(s.state().phase, SessionPhase::Finished);
        assert!(s.world.events::<RoundStarted>().is_empty());
    }
}

#[test]
fn a_timed_session_stops_at_its_time() {
    // 1 second: 128 ticks; rounds of 10 ticks with 3 between them.
    let mut s = Session::new(plan(SessionLength::Seconds(1), AngleOrder::Fixed));
    let mut summaries = Vec::new();
    for _ in 0..200 {
        s.tick();
        summaries.extend(s.world.events::<SessionEnded>().iter().cloned());
    }
    let state = s.state();
    assert_eq!(state.phase, SessionPhase::Finished);
    assert_eq!(state.ends_at, Some(Tick(128)));
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].ticks, 128);
    let last = state.results.last().expect("rounds");
    assert!(last.ended.0 <= 127, "nothing after the time: {last:?}");
    assert_eq!(state.timeouts, state.round, "every round timed out");
    assert_eq!(
        state.round, 10,
        "rounds start at 3, 16, 29, ...: {:?}",
        state.results
    );
}

#[test]
fn fixed_orders_cycle_and_shuffled_ones_cover_every_angle_each_pass() {
    let angles_played = |order: AngleOrder| {
        let mut s = Session::new(plan(SessionLength::Rounds(9), order));
        s.until(SessionPhase::Finished, 1000);
        let state = s.state();
        let index = |angle: Entity| s.angles.iter().position(|a| *a == angle).expect("an angle");
        state
            .results
            .iter()
            .map(|r| index(r.angle))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        angles_played(AngleOrder::Fixed),
        [0, 1, 2, 0, 1, 2, 0, 1, 2]
    );
    let shuffled = angles_played(AngleOrder::Shuffled);
    for pass in shuffled.chunks(3) {
        let set: BTreeSet<usize> = pass.iter().copied().collect();
        assert_eq!(set.len(), 3, "every angle once per pass: {shuffled:?}");
    }
    assert_ne!(shuffled, [0, 1, 2, 0, 1, 2, 0, 1, 2], "a drawn order");
    assert_eq!(
        angles_played(AngleOrder::Shuffled),
        shuffled,
        "the same with the same seed"
    );
}

#[test]
fn a_session_that_cannot_run_says_why() {
    let mut broken = plan(SessionLength::Rounds(0), AngleOrder::Fixed);
    broken.bot = "bot_9".to_owned();
    broken.angles = vec!["angle_0".to_owned(), "angle_7".to_owned()];
    let mut s = Session::new(broken);
    if let Some(difficulty) = s
        .world
        .find_by_name("session/difficulty")
        .and_then(|d| s.world.get_mut::<Difficulty>(d))
    {
        difficulty.accuracy = 2.0;
    }
    let logged = errors(|| s.tick());
    let state = s.state();
    assert_eq!(state.phase, SessionPhase::Finished);
    assert_eq!(
        state.problems,
        [
            "`SessionPlan.length`: expected at least 1 round, found Rounds(0)",
            "`SessionPlan.bot`: expected the name of a bot of the scene (an entity with \
             `Transform` and `BotBrain`), found `bot_9`",
            "`session/difficulty: Difficulty.accuracy`: expected a chance in [0, 1], found 2",
            "`SessionPlan.angles[1]`: expected the name of an entity of the scene with an \
             `Angle`, found `angle_7`",
        ]
    );
    assert_eq!(s.world.events::<SessionEnded>()[0].rounds, 0);
    assert!(!s.world.contains::<BotRound>(s.bot), "the bot stays free");
    // Logged as an error: nothing else reports these values (`ferro validate` does not
    // check them).
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(
        logged[0].starts_with("the session cannot run; session=session; problems=")
            && logged[0].contains("`SessionPlan.bot`"),
        "{logged:?}"
    );
}

#[test]
fn a_session_does_not_run_with_a_weapon_it_cannot_use() {
    let mut s = Session::new(plan(SessionLength::Rounds(1), AngleOrder::Fixed));
    let weapon = s.world.find_by_name("player/weapon").expect("weapon");
    if let Some(weapon) = s.world.get_mut::<Weapon>(weapon) {
        weapon.multipliers.insert("head".to_owned(), f32::NAN);
    }
    let logged = errors(|| s.tick());
    let state = s.state();
    assert_eq!(state.phase, SessionPhase::Finished);
    assert_eq!(
        state.problems,
        ["`player/weapon: Weapon.multipliers.head`: expected a finite number >= 0, found NaN"]
    );
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(
        logged[0].contains("player/weapon: Weapon.multipliers.head"),
        "{logged:?}"
    );
}

#[test]
fn a_second_session_of_the_scene_does_not_run() {
    let mut s = Session::new(plan(SessionLength::Rounds(1), AngleOrder::Fixed));
    let other = s
        .world
        .spawn((
            Name::new("other_session"),
            plan(SessionLength::Rounds(1), AngleOrder::Fixed),
        ))
        .expect("other");
    let logged = errors(|| s.tick());
    assert_eq!(s.state().phase, SessionPhase::Waiting);
    let refused = s.world.get::<SessionState>(other).expect("refused").clone();
    assert_eq!(refused.phase, SessionPhase::Finished);
    assert_eq!(
        refused.problems,
        ["another session of the scene is running"]
    );
    assert!(logged.is_empty(), "a warning, not an error: {logged:?}");
}

#[test]
fn rounds_keep_their_statistics_and_the_session_its_summary() {
    let mut s = Session::new(plan(SessionLength::Rounds(2), AngleOrder::Fixed));
    s.until(SessionPhase::Live, 10);
    let first = RoundStats {
        visible_at: Some(Tick(3)),
        reaction_ms: Some(100.0),
        shots: 2,
        hits: 1,
        ..RoundStats::default()
    };
    s.world
        .get_mut::<SessionStats>(s.session)
        .expect("the session's statistics")
        .current = first.clone();
    s.kill(s.bot);
    s.world.clear_events();
    round_end(&mut s.world);
    let ended = s.world.events::<RoundEnded>().to_vec();
    assert_eq!(ended[0].stats, first, "the round's statistics in its event");
    assert_eq!(ended[0].peek, s.state().results[0].peek);
    assert_eq!(s.state().results[0].stats, first, "and in its result");
    let stats = |s: &Session| {
        s.world
            .get::<SessionStats>(s.session)
            .expect("stats")
            .clone()
    };
    assert_eq!(stats(&s).summary, StatsSummary::of([&first]));
    s.world.resource_mut::<SimTime>().advance();
    // The next round starts from nothing measured; the summary stays.
    s.until(SessionPhase::Live, 10);
    assert_eq!(stats(&s).current, RoundStats::default());
    assert_eq!(stats(&s).summary.reaction_ms, Some(100.0));
    s.kill(s.player);
    s.world.clear_events();
    round_end(&mut s.world);
    let summary = s.world.events::<SessionEnded>().to_vec();
    assert_eq!(summary.len(), 1);
    assert_eq!(
        summary[0].stats,
        StatsSummary::of([&first, &RoundStats::default()])
    );
    assert_eq!(summary[0].stats.rounds, 2);
    assert_eq!(s.state().ended, Some(Tick(s.now())));
}

#[test]
fn yaws_follow_the_view_convention() {
    for degrees in [0.0_f32, 30.0, 90.0, 179.0, 181.0, 270.0, 359.0] {
        let yaw = yaw_degrees(Transform::from_yaw_degrees(degrees).rotation);
        assert!((yaw - degrees).abs() < 1e-3, "{degrees}: {yaw}");
    }
    assert_eq!(
        yaw_degrees(Transform::from_yaw_degrees(-90.0).rotation).round(),
        270.0
    );
    // The player's weapon is refilled to its own magazine.
    let rifle: Weapon = crate::weapon::tests::rifle();
    assert_eq!(
        WeaponState::full(&rifle, Tick(4)).ammo,
        rifle.magazine.get()
    );
}
