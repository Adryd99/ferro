//! The values the HUD binds (ADR-0173): plain data read from the simulated state, never
//! written, that the game in a window gives the HUD's layout every frame (ADR-0080).

use ferro_core::{SimTime, Tick};
use ferro_ecs::{Entity, World};
use ferro_ui::{Value, Values};

use crate::components::{BotBrain, Health};
use crate::session::{RoundOutcome, SessionLength, SessionPhase, SessionPlan, SessionState};
use crate::stats::SessionStats;
use crate::weapon::{Weapon, WeaponState, weapon_of};

/// The type of the value of a HUD key: a key always has the same one, whatever the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// A number ([`Value::Number`]): counts, seconds, milliseconds, degrees, percentages.
    Number,
    /// A text ([`Value::Text`]): one of the words its key lists.
    Text,
    /// A flag ([`Value::Bool`]).
    Bool,
}

impl ValueKind {
    /// The kind of `value`.
    pub fn of(value: &Value) -> Self {
        match value {
            Value::Number(_) => Self::Number,
            Value::Text(_) => Self::Text,
            Value::Bool(_) => Self::Bool,
        }
    }
}

/// Every key [`values`] can give with the type of its value, in the order of ADR-0173. A key
/// without a value (no session, nothing measured yet, a reserve that is infinite) is left out,
/// and the HUD shows its missing placeholder.
pub const KEYS: &[(&str, ValueKind)] = &[
    // `waiting`, `live` or `finished`.
    ("session.phase", ValueKind::Text),
    ("session.round", ValueKind::Number),
    ("session.rounds", ValueKind::Number),
    // Seconds.
    ("session.time_left", ValueKind::Number),
    ("session.round_time_left", ValueKind::Number),
    ("session.next_round_in", ValueKind::Number),
    ("session.kills", ValueKind::Number),
    ("session.deaths", ValueKind::Number),
    ("session.timeouts", ValueKind::Number),
    ("player.health", ValueKind::Number),
    ("player.health_max", ValueKind::Number),
    ("player.alive", ValueKind::Bool),
    ("weapon.ammo", ValueKind::Number),
    ("weapon.magazine", ValueKind::Number),
    // Rounds in reserve; left out when the reserve is infinite.
    ("weapon.reserve", ValueKind::Number),
    ("weapon.reserve_infinite", ValueKind::Bool),
    ("weapon.reloading", ValueKind::Bool),
    ("round.visible", ValueKind::Bool),
    // Milliseconds, degrees.
    ("round.reaction_ms", ValueKind::Number),
    ("round.time_to_kill_ms", ValueKind::Number),
    ("round.placement_error_deg", ValueKind::Number),
    // `head`, `body`, `legs` or `miss`.
    ("round.first_shot", ValueKind::Text),
    // `wide`, `jiggle`, `shoulder` or `hold`.
    ("round.peek", ValueKind::Text),
    // `kill`, `death` or `timeout`.
    ("round.outcome", ValueKind::Text),
    ("stats.rounds", ValueKind::Number),
    ("stats.shots", ValueKind::Number),
    ("stats.hits", ValueKind::Number),
    ("stats.headshots", ValueKind::Number),
    // Percentages.
    ("stats.accuracy", ValueKind::Number),
    ("stats.first_shot_accuracy", ValueKind::Number),
    ("stats.headshot_rate", ValueKind::Number),
    // Means in milliseconds and degrees.
    ("stats.reaction_ms", ValueKind::Number),
    ("stats.time_to_kill_ms", ValueKind::Number),
    ("stats.placement_error_deg", ValueKind::Number),
];

/// The type of the value of `key`, if [`values`] can give it.
pub fn kind_of(key: &str) -> Option<ValueKind> {
    KEYS.iter()
        .find(|(name, _)| *name == key)
        .map(|(_, kind)| *kind)
}

/// The HUD's values of `world` between two ticks: the first session in entity order, its
/// player (without a session, the first input-controlled entity) and the player's weapon.
pub fn values(world: &World) -> Values {
    let mut values = Values::new();
    let session = world.query::<&SessionState>().entities().first().copied();
    let state = session.and_then(|s| world.get::<SessionState>(s).map(|state| state.clone()));
    let player = state
        .as_ref()
        .and_then(|state| state.player)
        .or_else(|| ferro_input::controlled_entity(world));
    if let (Some(session), Some(state)) = (session, &state) {
        session_values(world, session, state, &mut values);
    }
    if let Some(player) = player {
        player_values(world, player, &mut values);
    }
    values
}

/// Seconds from the tick about to run to `end`, at least 0 (0 in a world without a clock).
fn seconds_until(world: &World, end: Tick) -> f64 {
    world.get_resource::<SimTime>().map_or(0.0, |time| {
        end.0.saturating_sub(time.tick.0) as f64 / f64::from(time.rate.hz())
    })
}

/// The keys `session.*`, `round.*` and `stats.*`.
fn session_values(world: &World, session: Entity, state: &SessionState, values: &mut Values) {
    let phase = match state.phase {
        SessionPhase::Waiting => "waiting",
        SessionPhase::Live => "live",
        SessionPhase::Finished => "finished",
    };
    values
        .set("session.phase", phase)
        .set("session.round", state.round)
        .set("session.kills", state.kills)
        .set("session.deaths", state.deaths)
        .set("session.timeouts", state.timeouts);
    if let Some(SessionLength::Rounds(rounds)) =
        world.get::<SessionPlan>(session).map(|plan| plan.length)
    {
        values.set("session.rounds", rounds);
    }
    if let Some(end) = state
        .ends_at
        .filter(|_| state.phase != SessionPhase::Finished)
    {
        values.set("session.time_left", seconds_until(world, end));
    }
    match state.phase {
        SessionPhase::Live => {
            values.set(
                "session.round_time_left",
                seconds_until(world, state.round_ends_at),
            );
        }
        SessionPhase::Waiting => {
            values.set(
                "session.next_round_in",
                seconds_until(world, state.next_round_at),
            );
        }
        SessionPhase::Finished => {}
    }
    if let Some(last) = state
        .results
        .last()
        .filter(|_| state.phase != SessionPhase::Live)
    {
        let outcome = match last.outcome {
            RoundOutcome::Kill => "kill",
            RoundOutcome::Death => "death",
            RoundOutcome::Timeout => "timeout",
        };
        values.set("round.outcome", outcome);
    }
    let peek = state
        .bot
        .and_then(|bot| world.get::<BotBrain>(bot).map(|brain| brain.peek))
        .filter(|_| state.round > 0);
    if let Some(peek) = peek {
        values.set("round.peek", format!("{peek:?}").to_lowercase());
    }
    let Some(stats) = world.get::<SessionStats>(session) else {
        return;
    };
    let round = &stats.current;
    values.set("round.visible", round.visible_at.is_some());
    let mut number = |key: &str, value: Option<f32>| {
        if let Some(value) = value {
            values.set(key, value);
        }
    };
    number("round.reaction_ms", round.reaction_ms);
    number("round.time_to_kill_ms", round.time_to_kill_ms);
    number("round.placement_error_deg", round.placement_error_deg);
    let summary = &stats.summary;
    number("stats.accuracy", summary.accuracy);
    number("stats.first_shot_accuracy", summary.first_shot_accuracy);
    number("stats.headshot_rate", summary.headshot_rate);
    number("stats.reaction_ms", summary.reaction_ms);
    number("stats.time_to_kill_ms", summary.time_to_kill_ms);
    number("stats.placement_error_deg", summary.placement_error_deg);
    if let Some(first) = &round.first_shot {
        values.set("round.first_shot", first.part.as_deref().unwrap_or("miss"));
    }
    values
        .set("stats.rounds", summary.rounds)
        .set("stats.shots", summary.shots)
        .set("stats.hits", summary.hits)
        .set("stats.headshots", summary.headshots);
}

/// The keys `player.*` and `weapon.*`.
fn player_values(world: &World, player: Entity, values: &mut Values) {
    if let Some(health) = world.get::<Health>(player) {
        values
            .set("player.health", health.points())
            .set("player.health_max", health.max)
            .set("player.alive", health.is_alive());
    }
    let Some(weapon) = weapon_of(world, player) else {
        return;
    };
    if let Some(definition) = world.get::<Weapon>(weapon) {
        values.set("weapon.magazine", definition.magazine.get());
    }
    if let Some(state) = world.get::<WeaponState>(weapon) {
        values
            .set("weapon.ammo", state.ammo)
            .set("weapon.reloading", state.reload_until.is_some())
            .set("weapon.reserve_infinite", state.reserve.is_none());
        if let Some(rounds) = state.reserve {
            values.set("weapon.reserve", rounds);
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, Tick, TickRate, Transform};
    use ferro_ecs::{Entity, World};
    use ferro_input::InputControlled;
    use ferro_scene::Attachment;
    use ferro_ui::{Value, ValueSource};

    use super::{KEYS, ValueKind, kind_of, values};
    use crate::components::{BotBrain, Health, Peek};
    use crate::session::tests_support::live_state;
    use crate::session::{SessionLength, SessionPhase, SessionPlan, SessionState};
    use crate::stats::{FirstShot, RoundStats, SessionStats, StatsSummary};
    use crate::weapon::{WeaponState, tests::rifle};

    /// Every value of `values` is under a listed key, with the kind the key lists.
    fn assert_listed(values: &ferro_ui::Values) {
        for (key, value) in &values.0 {
            assert_eq!(
                kind_of(key),
                Some(ValueKind::of(value)),
                "{key} = {value:?} is listed with its kind"
            );
        }
    }

    #[test]
    fn keys_are_listed_once() {
        let mut names: Vec<&str> = KEYS.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), KEYS.len());
        assert_eq!(kind_of("weapon.reserve"), Some(ValueKind::Number));
        assert_eq!(kind_of("weapon.reserve_infinite"), Some(ValueKind::Bool));
        assert_eq!(kind_of("session.phase"), Some(ValueKind::Text));
        assert_eq!(kind_of("stats.nothing"), None);
    }

    fn world() -> (World, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        let player = world
            .spawn((Transform::default(), InputControlled {}, Health::new(100)))
            .expect("player");
        let weapon = rifle();
        let state = WeaponState::full(&weapon, Tick(0));
        world
            .spawn((
                weapon,
                state,
                Attachment {
                    parent: player,
                    local: Transform::default(),
                },
            ))
            .expect("weapon");
        (world, player, Entity::from_raw(99, 0))
    }

    #[test]
    fn without_a_session_the_player_and_the_weapon() {
        let (mut world, player, _) = world();
        world.get_mut::<Health>(player).expect("health").take(30);
        let values = values(&world);
        assert_eq!(values.number("player.health"), Some(70.0));
        assert_eq!(values.value("player.alive"), Some(Value::Bool(true)));
        assert_eq!(values.number("weapon.ammo"), Some(3.0));
        assert_eq!(values.number("weapon.magazine"), Some(3.0));
        assert_eq!(values.number("weapon.reserve"), Some(4.0));
        assert_eq!(
            values.value("weapon.reserve_infinite"),
            Some(Value::Bool(false))
        );
        assert_eq!(values.value("weapon.reloading"), Some(Value::Bool(false)));
        assert_eq!(values.value("session.round"), None, "no session");
        assert_listed(&values);
    }

    #[test]
    fn a_live_round_and_the_stats_of_the_session() {
        let (mut world, player, _) = world();
        let bot = world
            .spawn((
                BotBrain {
                    reaction_ms: 250,
                    peek: Peek::Wide,
                },
                Health::new(150),
            ))
            .expect("bot");
        let state = SessionState {
            ends_at: Some(Tick(1280)),
            round_ends_at: Tick(640),
            ..live_state(bot, player)
        };
        let stats = SessionStats {
            current: RoundStats {
                visible_at: Some(Tick(100)),
                reaction_ms: Some(156.25),
                first_shot: Some(FirstShot {
                    tick: Tick(120),
                    at: 0.0,
                    part: None,
                }),
                ..RoundStats::default()
            },
            summary: StatsSummary {
                rounds: 2,
                accuracy: Some(50.0),
                ..StatsSummary::default()
            },
        };
        let plan = SessionPlan {
            bot: "bot_1".to_owned(),
            player: "player".to_owned(),
            length: SessionLength::Seconds(10),
            angles: Vec::new(),
            order: crate::session::AngleOrder::Fixed,
            round_delay_ms: 0,
            round_timeout_ms: 5000,
            fov: crate::settings::FovSetting::default(),
        };
        world.spawn((state, stats, plan)).expect("session");
        world.resource_mut::<SimTime>().tick = Tick(512);
        let values = values(&world);
        assert_eq!(
            values.value("session.phase"),
            Some(Value::Text("live".into()))
        );
        assert_eq!(values.number("session.round"), Some(1.0));
        assert_eq!(values.number("session.time_left"), Some(6.0), "768 ticks");
        assert_eq!(values.number("session.round_time_left"), Some(1.0));
        assert_eq!(values.value("session.rounds"), None, "a timed session");
        assert_eq!(values.value("round.peek"), Some(Value::Text("wide".into())));
        assert_eq!(values.value("round.visible"), Some(Value::Bool(true)));
        assert_eq!(values.number("round.reaction_ms"), Some(156.25));
        assert_eq!(
            values.value("round.first_shot"),
            Some(Value::Text("miss".into()))
        );
        assert_eq!(values.number("stats.accuracy"), Some(50.0));
        assert_eq!(values.value("stats.reaction_ms"), None, "nothing measured");
        assert_eq!(values.number("stats.rounds"), Some(2.0));
        assert_listed(&values);
        // Between rounds: the time to the next one and the last outcome.
        let session = world.query::<&SessionState>().entities()[0];
        if let Some(state) = world.get_mut::<SessionState>(session) {
            state.phase = SessionPhase::Waiting;
            state.next_round_at = Tick(576);
            state.results.push(crate::session::RoundResult {
                round: 1,
                angle: bot,
                peek: Peek::Wide,
                outcome: crate::session::RoundOutcome::Death,
                started: Tick(0),
                ended: Tick(500),
                stats: RoundStats::default(),
            });
        }
        let waiting = super::values(&world);
        assert_eq!(waiting.number("session.next_round_in"), Some(0.5));
        assert_eq!(
            waiting.value("round.outcome"),
            Some(Value::Text("death".into()))
        );
        assert_eq!(waiting.value("session.round_time_left"), None);
        assert_listed(&waiting);
    }

    #[test]
    fn an_infinite_reserve_is_a_flag_without_a_number() {
        let (mut world, _, _) = world();
        let weapon = world.query::<&WeaponState>().entities()[0];
        if let Some(state) = world.get_mut::<WeaponState>(weapon) {
            state.reserve = None;
        }
        let values = values(&world);
        assert_eq!(values.value("weapon.reserve"), None);
        assert_eq!(
            values.value("weapon.reserve_infinite"),
            Some(Value::Bool(true))
        );
        assert_listed(&values);
    }
}
