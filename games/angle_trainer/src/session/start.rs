//! `trainer_session` and `trainer_round_start`: starting sessions and rounds, and placing the
//! bot and the player.

use ferro_app::gameplay::{Eye, PoseHistory, eye_rotation};
use ferro_core::math::{EulerRot, Quat, Vec3};
use ferro_core::{SimTime, Tick, TickRate, Transform, WorldRng};
use ferro_ecs::{Entity, With, Without, World};
use ferro_input::ViewAngles;
use ferro_physics::MoveState;
use ferro_scene::Attachment;

use super::{
    AngleOrder, RoundStarted, SessionEnded, SessionLength, SessionPhase, SessionPlan, SessionState,
};
use crate::angle::Angle;
use crate::bot::BotRound;
use crate::components::{BotBrain, Health, Peek, PeekMotion, PeekPhase};
use crate::death::stand_up;
use crate::difficulty::{Difficulty, draw_ms};
use crate::problem::Problem;
use crate::stats::{RoundStats, SessionStats, StatsSummary};
use crate::ticks::{after, ticks_for_ms};
use crate::weapon::{Weapon, refill, weapon_of};

/// Name of the [`session`] system and of the sessions' random stream: the angles' order and
/// the draws of every round, whichever of the session's systems draws them.
pub const SESSION: &str = "trainer_session";

/// Name of the [`round_start`] system.
pub const ROUND_START: &str = "trainer_round_start";

/// The problem of a second session in a scene.
const ANOTHER_SESSION: &str = "another session of the scene is running";

/// `trainer_session` (phase `PreUpdate`, before the trigger): starts the sessions of the scene
/// (the first in entity order plays, any other one finishes at once with a problem) with empty
/// [`SessionStats`] next to their state, then sends [`RoundStarted`] in the first tick of every
/// round, which [`round_start`] placed at the end of the tick before (ADR-0172, ADR-0173).
pub fn session(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let new: Vec<(Entity, SessionPlan)> = world
        .query_filtered::<&SessionPlan, Without<SessionState>>()
        .iter()
        .map(|(entity, plan)| (entity, plan.clone()))
        .collect();
    for (entity, plan) in new {
        let running = world
            .query::<&SessionState>()
            .iter()
            .any(|(_, state)| state.phase != SessionPhase::Finished);
        let mut state = if running {
            refused(time.tick, vec![ANOTHER_SESSION.to_owned()])
        } else {
            open(world, entity, &plan, time)
        };
        let finished = state.phase == SessionPhase::Finished;
        if finished {
            state.ended = Some(time.tick);
            report_refusal(world, entity, &state.problems, running);
        }
        // Alive: the query just found it.
        let _ = world.insert_bundle(entity, (state, SessionStats::default()));
        if finished {
            world.send_event(SessionEnded {
                session: entity,
                rounds: 0,
                kills: 0,
                deaths: 0,
                timeouts: 0,
                ticks: 0,
                stats: StatsSummary::default(),
            });
        }
    }
    announce_rounds(world, time.tick);
}

/// Logs why the session of `entity` cannot run: an error for problems of the content (a
/// broken preset, session, angle or weapon: nothing else reports them, as `ferro validate`
/// does not check these values), a warning for a second session of the scene.
fn report_refusal(world: &World, entity: Entity, problems: &[String], running: bool) {
    let session = world.name_of(entity).unwrap_or("?");
    let problems = problems.join("; ");
    if running {
        tracing::warn!(session, problems = %problems, "the session cannot run");
    } else {
        tracing::error!(session, problems = %problems, "the session cannot run");
    }
}

/// Sends [`RoundStarted`] for every session whose round in progress starts at `now`.
fn announce_rounds(world: &mut World, now: Tick) {
    let starting: Vec<SessionState> = world
        .query::<&SessionState>()
        .iter()
        .filter(|(_, state)| state.phase == SessionPhase::Live && state.round_started == now)
        .map(|(_, state)| state.clone())
        .collect();
    for state in starting {
        let (Some(angle), Some(bot)) = (state.angle, state.bot) else {
            continue;
        };
        let Some(brain) = world.get::<BotBrain>(bot).map(|brain| brain.clone()) else {
            continue;
        };
        world.send_event(RoundStarted {
            angle,
            bot,
            round: state.round,
            peek: brain.peek,
            reaction_ms: brain.reaction_ms,
            tick: now,
        });
    }
}

/// `trainer_round_start` (phase `Physics`, after the engine's physics systems): for every
/// session waiting between rounds, in the tick before `next_round_at`, either finishes it when
/// its time is up by the next tick, or places the next round (ADR-0172): the bot behind the
/// round's angle, the player at its start with the start's view. Placing at the end of the tick
/// before, after the physics moved everything and before the transforms propagate in
/// `PostUpdate`, makes the state the screen shows when the round's first tick starts the placed
/// one: that tick's input (a click, a scripted `look_at`) turns the placed view and its shots
/// start from the placed eye, as in every other tick.
pub fn round_start(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let next = Tick(time.tick.0 + 1);
    let waiting: Vec<(Entity, SessionState)> = world
        .query::<&SessionState>()
        .iter()
        .filter(|(_, state)| state.phase == SessionPhase::Waiting)
        .map(|(entity, state)| (entity, state.clone()))
        .collect();
    for (entity, state) in waiting {
        if state.ends_at.is_some_and(|end| next >= end) {
            super::end::finish(world, entity, time.tick);
        } else if next >= state.next_round_at {
            begin_round(world, entity, time.rate, next);
        }
    }
}

/// A session that finished before it started, because of `problems`.
pub(super) fn refused(now: Tick, problems: Vec<String>) -> SessionState {
    SessionState {
        phase: SessionPhase::Finished,
        round: 0,
        bot: None,
        player: None,
        difficulty: None,
        angles: Vec::new(),
        order: Vec::new(),
        next: 0,
        angle: None,
        started: now,
        ended: None,
        ends_at: None,
        round_started: now,
        round_ends_at: now,
        next_round_at: now,
        kills: 0,
        deaths: 0,
        timeouts: 0,
        results: Vec::new(),
        problems,
    }
}

/// The entity called `name` if it has every component `has` asks for.
fn named(world: &World, name: &str, has: impl Fn(Entity) -> bool) -> Option<Entity> {
    world.find_by_name(name).filter(|&entity| has(entity))
}

/// The entity with the `Difficulty` of `session`: the session itself, otherwise its first child
/// with one in entity order.
pub(crate) fn difficulty_of(world: &World, session: Entity) -> Option<Entity> {
    if world.contains::<Difficulty>(session) {
        return Some(session);
    }
    world
        .query_filtered::<&Attachment, With<Difficulty>>()
        .iter()
        .find(|(_, attachment)| attachment.parent == session)
        .map(|(entity, _)| entity)
}

/// The problems of the values of the weapon of `player`, under the weapon's name; none without
/// a weapon (ADR-0170).
fn weapon_problems(world: &World, player: Entity) -> Vec<Problem> {
    let Some(weapon) = weapon_of(world, player) else {
        return Vec::new();
    };
    let Some(found) = world.get::<Weapon>(weapon).map(|weapon| weapon.problems()) else {
        return Vec::new();
    };
    let name = world.name_of(weapon).unwrap_or("?").to_owned();
    found
        .into_iter()
        .map(|problem| problem.within(&name))
        .collect()
}

/// Starts the session of `entity`: resolves and checks what it plays with, gives the bot its
/// waiting `BotRound` and the angles their first order.
fn open(world: &mut World, entity: Entity, plan: &SessionPlan, time: SimTime) -> SessionState {
    let now = time.tick;
    let mut problems: Vec<Problem> = plan.problems();
    let bot = named(world, &plan.bot, |e| {
        world.contains::<Transform>(e) && world.contains::<BotBrain>(e)
    });
    if bot.is_none() {
        problems.push(Problem::new(
            "SessionPlan.bot",
            "the name of a bot of the scene (an entity with `Transform` and `BotBrain`)",
            format!("`{}`", plan.bot),
        ));
    }
    let player = named(world, &plan.player, |e| world.contains::<Transform>(e));
    match player {
        Some(player) => problems.extend(weapon_problems(world, player)),
        None => problems.push(Problem::new(
            "SessionPlan.player",
            "the name of an entity of the scene with a `Transform`",
            format!("`{}`", plan.player),
        )),
    }
    let difficulty = difficulty_of(world, entity);
    match difficulty.and_then(|d| world.get::<Difficulty>(d).map(|d| d.problems())) {
        Some(found) => {
            let name = difficulty
                .and_then(|d| world.name_of(d))
                .unwrap_or("?")
                .to_owned();
            problems.extend(found.into_iter().map(|problem| problem.within(&name)));
        }
        None => problems.push(Problem::new(
            "Difficulty",
            "a child of the session with a `Difficulty` (a preset of `difficulty/`)",
            "none",
        )),
    }
    let angles = angles_of(world, plan, &mut problems);
    let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
    let (Some(bot), Some(player), false) = (bot, player, !problems.is_empty()) else {
        return refused(now, problems);
    };
    let mut order: Vec<u32> = (0..angles.len())
        .filter_map(|i| u32::try_from(i).ok())
        .collect();
    if plan.order == AngleOrder::Shuffled {
        world
            .resource_mut::<WorldRng>()
            .stream(SESSION)
            .shuffle(&mut order);
    }
    let ends_at = match plan.length {
        SessionLength::Seconds(seconds) => {
            Some(Tick(now.0 + u64::from(seconds) * u64::from(time.rate.hz())))
        }
        SessionLength::Rounds(_) => None,
    };
    // Alive: found by name above.
    let _ = world.insert(bot, BotRound::waiting(player));
    // The first round is placed at the end of a tick of the session, this one at the earliest.
    let first_round = after(now, ticks_for_ms(plan.round_delay_ms, time.rate)).max(Tick(now.0 + 1));
    SessionState {
        phase: SessionPhase::Waiting,
        bot: Some(bot),
        player: Some(player),
        difficulty,
        angles,
        order,
        ends_at,
        next_round_at: first_round,
        ..refused(now, Vec::new())
    }
}

/// The angles of `plan`, in its order (every angle of the scene if it names none), each with
/// a valid `Angle` and a `start` that exists; the problems go to `problems`.
fn angles_of(world: &World, plan: &SessionPlan, problems: &mut Vec<Problem>) -> Vec<Entity> {
    let angles: Vec<Entity> = if plan.angles.is_empty() {
        world.query::<&Angle>().entities()
    } else {
        plan.angles
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                let found = named(world, name, |e| {
                    world.contains::<Angle>(e) && world.contains::<Transform>(e)
                });
                if found.is_none() {
                    problems.push(Problem::new(
                        format!("SessionPlan.angles[{i}]"),
                        "the name of an entity of the scene with an `Angle`",
                        format!("`{name}`"),
                    ));
                }
                found
            })
            .collect()
    };
    if angles.is_empty() && plan.angles.is_empty() {
        problems.push(Problem::new(
            "SessionPlan.angles",
            "at least one entity with an `Angle` in the scene",
            "none",
        ));
    }
    for &entity in &angles {
        let name = world.name_of(entity).unwrap_or("?").to_owned();
        let Some(angle) = world.get::<Angle>(entity).map(|angle| angle.clone()) else {
            continue;
        };
        problems.extend(angle.problems().into_iter().map(|p| p.within(&name)));
        if !angle.start.is_empty()
            && named(world, &angle.start, |e| world.contains::<Transform>(e)).is_none()
        {
            problems.push(
                Problem::new(
                    "Angle.start",
                    "the name of an entity of the scene with a `Transform` (a `SpawnPoint`)",
                    format!("`{}`", angle.start),
                )
                .within(&name),
            );
        }
    }
    angles
}

/// The draws of a round from the stream `trainer_session`, in this order.
struct Draws {
    peek: Peek,
    reaction_ms: u32,
    peek_pause_ms: u32,
    cover_pause_ms: u32,
}

impl Draws {
    fn new(world: &World, difficulty: &Difficulty) -> Self {
        let mut rng = world.resource_mut::<WorldRng>();
        let stream = rng.stream(SESSION);
        Self {
            peek: difficulty.peek_weights.draw(stream),
            reaction_ms: draw_ms(difficulty.reaction_ms, stream),
            peek_pause_ms: draw_ms(difficulty.peek_pause_ms, stream),
            cover_pause_ms: draw_ms(difficulty.cover_pause_ms, stream),
        }
    }
}

/// Places the next round of the session of `session`, whose first tick is `first` (the tick
/// after this one), and makes it `Live` (ADR-0172).
fn begin_round(world: &mut World, session: Entity, rate: TickRate, first: Tick) {
    let (Some(mut state), Some(plan)) = (
        world.get::<SessionState>(session).map(|s| s.clone()),
        world.get::<SessionPlan>(session).map(|p| p.clone()),
    ) else {
        return;
    };
    let (Some(bot), Some(player)) = (state.bot, state.player) else {
        return;
    };
    let Some(difficulty) = state
        .difficulty
        .and_then(|d| world.get::<Difficulty>(d).map(|d| d.clone()))
    else {
        return;
    };
    if state.order.is_empty() {
        return;
    }
    if state.next as usize >= state.order.len() {
        state.next = 0;
        if plan.order == AngleOrder::Shuffled {
            world
                .resource_mut::<WorldRng>()
                .stream(SESSION)
                .shuffle(&mut state.order);
        }
    }
    let index = state.order[state.next as usize] as usize;
    state.next += 1;
    let Some(&angle_entity) = state.angles.get(index) else {
        return;
    };
    let (Some(angle), Some(cover)) = (
        world.get::<Angle>(angle_entity).map(|a| a.clone()),
        world.get::<Transform>(angle_entity).map(|t| *t),
    ) else {
        return;
    };
    let draws = Draws::new(world, &difficulty);
    let round = state.round + 1;
    let hold_ticks = match draws.peek {
        Peek::Hold => None,
        Peek::Jiggle => Some(0),
        Peek::Wide | Peek::Shoulder => Some(ticks_for_ms(draws.peek_pause_ms, rate)),
    };
    let cover_ticks = ticks_for_ms(draws.cover_pause_ms, rate);
    let bot_round = BotRound {
        round,
        active: true,
        angle: Some(angle_entity),
        target: Some(player),
        direction: angle.direction(&cover).to_array(),
        distance: angle.distance(draws.peek),
        speed: difficulty.peek_speed,
        hold_ticks,
        cover_ticks,
        reaction_ticks: ticks_for_ms(draws.reaction_ms, rate),
        accuracy: difficulty.accuracy,
        fire_interval_ticks: ticks_for_ms(difficulty.fire_interval_ms, rate).max(1),
        damage: difficulty.damage,
        seen_since: None,
        next_shot: first,
    };
    place_bot(world, bot, &cover, bot_round, &draws);
    let start = (!angle.start.is_empty())
        .then(|| world.find_by_name(&angle.start))
        .flatten();
    place_player(world, player, start, first);
    state.phase = SessionPhase::Live;
    state.round = round;
    state.angle = Some(angle_entity);
    state.round_started = first;
    state.round_ends_at = after(first, ticks_for_ms(plan.round_timeout_ms, rate).max(1));
    if let Some(slot) = world.get_mut::<SessionState>(session) {
        *slot = state;
    }
    if let Some(stats) = world.get_mut::<SessionStats>(session) {
        stats.current = RoundStats::default();
    }
}

/// Puts the bot behind its angle's cover, standing (with the hitboxes and highlight it lost when
/// it fell, ADR-0180), with full health, the round's brain and program.
fn place_bot(world: &mut World, bot: Entity, cover: &Transform, round: BotRound, draws: &Draws) {
    stand_up(world, bot);
    if let Some(transform) = world.get_mut::<Transform>(bot) {
        transform.translation = cover.translation;
        transform.rotation = cover.rotation;
    }
    if let Some(health) = world.get_mut::<Health>(bot) {
        health.restore();
    }
    let motion = PeekMotion {
        anchor: cover.translation.to_array(),
        offset: 0.0,
        phase: PeekPhase::Waiting,
        wait_ticks: round.cover_ticks,
    };
    let brain = BotBrain {
        reaction_ms: draws.reaction_ms,
        peek: draws.peek,
    };
    // Alive: the session found it, and only the session moves it.
    let _ = world.insert_bundle(bot, (brain, round, motion));
    // Its history starts again from the new pose: no shot tests the hitboxes on the way.
    world.remove::<PoseHistory>(bot);
}

/// Puts the player at `start` (if any) with the start's yaw and a level view, the eye's pitch
/// with it (the camera shows the new view from the end of this tick, ADR-0121), still, with
/// full health and a full magazine ready at `first`, the round's first tick.
fn place_player(world: &mut World, player: Entity, start: Option<Entity>, first: Tick) {
    if let Some(to) = start.and_then(|start| world.get::<Transform>(start).map(|t| *t)) {
        let yaw = yaw_degrees(to.rotation);
        let view = ViewAngles::new(yaw, 0.0);
        if let Some(transform) = world.get_mut::<Transform>(player) {
            transform.translation = to.translation;
            transform.rotation = Transform::from_yaw_degrees(yaw).rotation;
        }
        if let Some(slot) = world.get_mut::<ViewAngles>(player) {
            *slot = view;
        }
        level_eyes(world, player, view);
        if let Some(movement) = world.get_mut::<MoveState>(player) {
            movement.velocity = Vec3::ZERO;
        }
        world.remove::<PoseHistory>(player);
    }
    if let Some(health) = world.get_mut::<Health>(player) {
        health.restore();
    }
    refill(world, player, first);
}

/// Gives the eyes of `player` (its children marked `Eye`) the pitch of `view`, as
/// `gameplay_eye_pitch` does at the start of the next tick.
fn level_eyes(world: &mut World, player: Entity, view: ViewAngles) {
    let eyes: Vec<Entity> = world
        .query_filtered::<&Attachment, With<Eye>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == player)
        .map(|(eye, _)| eye)
        .collect();
    for eye in eyes {
        if let Some(attachment) = world.get_mut::<Attachment>(eye) {
            attachment.local.rotation = eye_rotation(view);
        }
    }
}

/// The yaw of `rotation` in degrees in [0, 360), with the convention of `ViewAngles` and
/// `Transform::from_yaw_degrees` (glam's Euler angles, deterministic with `libm`).
pub(crate) fn yaw_degrees(rotation: Quat) -> f32 {
    let (yaw, _, _) = rotation.to_euler(EulerRot::YXZ);
    let degrees = yaw.to_degrees();
    let wrapped = if degrees < 0.0 {
        degrees + 360.0
    } else {
        degrees
    };
    if wrapped >= 360.0 { 0.0 } else { wrapped }
}
