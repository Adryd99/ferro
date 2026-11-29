//! `trainer_round_end`: ending rounds and sessions.

use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{Entity, World};

use super::{
    RoundEnded, RoundOutcome, RoundResult, SessionEnded, SessionLength, SessionPhase, SessionPlan,
    SessionState,
};
use crate::bot::{BotRound, alive};
use crate::components::BotBrain;
use crate::stats::{SessionStats, StatsSummary};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`round_end`] system.
pub const ROUND_END: &str = "trainer_round_end";

/// `trainer_round_end` (phase `Gameplay`, the last trainer system of the phase): a round in
/// progress ends in the tick of the bot's death (`Kill`), else of the player's (`Death`), else
/// in its last tick before the timeout or the end of the session's time (`Timeout`). The bot
/// stops where it is, the round's statistics go into its result and into `RoundEnded`, the
/// session's summary is computed again from every result, and the session waits for the next
/// round, at least one tick, or finishes (ADR-0172, ADR-0173).
pub fn round_end(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let next = Tick(now.0 + 1);
    let live: Vec<(Entity, SessionState)> = world
        .query::<&SessionState>()
        .iter()
        .filter(|(_, state)| state.phase == SessionPhase::Live)
        .map(|(entity, state)| (entity, state.clone()))
        .collect();
    for (session, state) in live {
        let bot_dead = state.bot.is_none_or(|bot| !alive(world, bot));
        let player_dead = state.player.is_none_or(|player| !alive(world, player));
        let time_up = state.ends_at.is_some_and(|end| next >= end);
        let outcome = if bot_dead {
            RoundOutcome::Kill
        } else if player_dead {
            RoundOutcome::Death
        } else if next >= state.round_ends_at || time_up {
            RoundOutcome::Timeout
        } else {
            continue;
        };
        close(world, session, state, outcome, time.rate, time_up);
    }
}

/// Ends the round of `session` with `outcome` in the current tick.
fn close(
    world: &mut World,
    session: Entity,
    mut state: SessionState,
    outcome: RoundOutcome,
    rate: TickRate,
    time_up: bool,
) {
    let now = world.resource::<SimTime>().tick;
    let peek = state
        .bot
        .and_then(|bot| world.get::<BotBrain>(bot).map(|brain| brain.peek));
    if let Some(round) = state.bot.and_then(|bot| world.get_mut::<BotRound>(bot)) {
        round.active = false;
        round.seen_since = None;
    }
    match outcome {
        RoundOutcome::Kill => state.kills += 1,
        RoundOutcome::Death => state.deaths += 1,
        RoundOutcome::Timeout => state.timeouts += 1,
    }
    let stats = world
        .get::<SessionStats>(session)
        .map(|stats| stats.current.clone())
        .unwrap_or_default();
    if let (Some(angle), Some(peek)) = (state.angle, peek) {
        state.results.push(RoundResult {
            round: state.round,
            angle,
            peek,
            outcome,
            started: state.round_started,
            ended: now,
            stats: stats.clone(),
        });
        world.send_event(RoundEnded {
            angle,
            round: state.round,
            outcome,
            peek,
            started: state.round_started,
            ended: now,
            ticks: now.0 + 1 - state.round_started.0,
            stats,
        });
    }
    let summary = StatsSummary::of(state.results.iter().map(|result| &result.stats));
    if let Some(slot) = world.get_mut::<SessionStats>(session) {
        slot.summary = summary;
    }
    let plan = world.get::<SessionPlan>(session).map(|plan| plan.clone());
    let rounds_done = plan.as_ref().is_some_and(
        |plan| matches!(plan.length, SessionLength::Rounds(rounds) if state.round >= rounds),
    );
    let delay = plan.map_or(0, |plan| ticks_for_ms(plan.round_delay_ms, rate));
    state.phase = SessionPhase::Waiting;
    // At least one tick of pause: the next round is placed at the end of the tick before its
    // first, so the state of this tick still shows how this round ended.
    state.next_round_at = after(Tick(now.0 + 1), delay).max(Tick(now.0 + 2));
    if let Some(slot) = world.get_mut::<SessionState>(session) {
        *slot = state;
    }
    if rounds_done || time_up {
        finish(world, session, now);
    }
}

/// Finishes the session of `session`, whose last tick was `ended`, and sends `SessionEnded`
/// with the summary of its statistics.
pub(super) fn finish(world: &mut World, session: Entity, ended: Tick) {
    let stats = world
        .get::<SessionStats>(session)
        .map(|stats| stats.summary.clone())
        .unwrap_or_default();
    let Some(state) = world.get_mut::<SessionState>(session) else {
        return;
    };
    state.phase = SessionPhase::Finished;
    state.ended = Some(ended);
    let summary = SessionEnded {
        session,
        rounds: state.round,
        kills: state.kills,
        deaths: state.deaths,
        timeouts: state.timeouts,
        ticks: (ended.0 + 1).saturating_sub(state.started.0),
        stats,
    };
    world.send_event(summary);
}
