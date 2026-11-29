//! The statistics of the trainer (ADR-0173): when the bot's head is visible to the player, the
//! reaction time, the time to kill, the first shot, the crosshair placement error, per round and
//! for the session, computed inside the simulation from simulated state only.

use ferro_app::gameplay::Shot;
use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{Component, Entity, World};
use ferro_input::ViewAngles;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::bot::{alive, bot_eye, clear_line, player_eye};
use crate::damage::Kill;
use crate::session::{SessionPhase, SessionPlan, SessionState};
use crate::settings::{FovSetting, REFERENCE_ASPECT};

/// Name of the [`stats`] system.
pub const STATS: &str = "trainer_stats";

/// The name of the hitbox that counts as the head.
pub const HEAD: &str = "head";

/// What the statistics measured in one round (ADR-0173).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoundStats {
    /// V, the first tick of the round with the bot's head visible to the player: in the view
    /// frustum and in line of sight.
    #[serde(default)]
    pub visible_at: Option<Tick>,
    /// In tick V, the angle in degrees between the player's view and the direction from the eye
    /// to the head.
    #[serde(default)]
    pub placement_error_deg: Option<f32>,
    /// Shots of the player in the round.
    #[serde(default)]
    pub shots: u32,
    /// Shots that hit the bot.
    #[serde(default)]
    pub hits: u32,
    /// Shots that hit the bot's head.
    #[serde(default)]
    pub headshots: u32,
    /// The first shot of a tick after V.
    #[serde(default)]
    pub first_shot: Option<FirstShot>,
    /// From V to the first shot, in milliseconds: `(S − V + at) × 1000 / Hz`.
    #[serde(default)]
    pub reaction_ms: Option<f32>,
    /// From V to the shot that killed the bot, in milliseconds.
    #[serde(default)]
    pub time_to_kill_ms: Option<f32>,
}

/// The first shot of a round after the bot's head became visible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FirstShot {
    /// The tick of the press.
    pub tick: Tick,
    /// The fraction of the tick elapsed at the press.
    pub at: f32,
    /// The bot's hitbox it hit; `None` when it missed the bot.
    #[serde(default)]
    pub part: Option<String>,
}

/// The statistics of a session over the rounds that ended (ADR-0173).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatsSummary {
    /// Rounds that ended.
    pub rounds: u32,
    /// Shots of the player in them.
    pub shots: u32,
    /// Shots that hit the bot.
    pub hits: u32,
    /// Shots that hit the bot's head.
    pub headshots: u32,
    /// Hits over shots, in %.
    #[serde(default)]
    pub accuracy: Option<f32>,
    /// First shots that hit the bot over the rounds with a first shot, in %.
    #[serde(default)]
    pub first_shot_accuracy: Option<f32>,
    /// Hits on the head over hits, in %.
    #[serde(default)]
    pub headshot_rate: Option<f32>,
    /// Mean reaction time over the rounds that have one, in milliseconds.
    #[serde(default)]
    pub reaction_ms: Option<f32>,
    /// Mean time to kill over the rounds that have one, in milliseconds.
    #[serde(default)]
    pub time_to_kill_ms: Option<f32>,
    /// Mean crosshair placement error over the rounds that have one, in degrees.
    #[serde(default)]
    pub placement_error_deg: Option<f32>,
}

impl StatsSummary {
    /// The summary of `rounds`, summed in their order in `f64`.
    pub fn of<'a>(rounds: impl IntoIterator<Item = &'a RoundStats>) -> Self {
        let mut summary = Self::default();
        let (mut first_shots, mut first_hits) = (0_u32, 0_u32);
        let (mut reaction, mut kill, mut placement) =
            (Mean::default(), Mean::default(), Mean::default());
        for round in rounds {
            summary.rounds += 1;
            summary.shots += round.shots;
            summary.hits += round.hits;
            summary.headshots += round.headshots;
            if let Some(first) = &round.first_shot {
                first_shots += 1;
                first_hits += u32::from(first.part.is_some());
            }
            reaction.add(round.reaction_ms);
            kill.add(round.time_to_kill_ms);
            placement.add(round.placement_error_deg);
        }
        summary.accuracy = percent(summary.hits, summary.shots);
        summary.first_shot_accuracy = percent(first_hits, first_shots);
        summary.headshot_rate = percent(summary.headshots, summary.hits);
        summary.reaction_ms = reaction.value();
        summary.time_to_kill_ms = kill.value();
        summary.placement_error_deg = placement.value();
        summary
    }
}

/// `part` over `whole` in %, if `whole` is not 0.
fn percent(part: u32, whole: u32) -> Option<f32> {
    (whole > 0).then(|| (f64::from(part) * 100.0 / f64::from(whole)) as f32)
}

/// The mean of the values present, summed in `f64`.
#[derive(Default)]
struct Mean {
    sum: f64,
    count: u32,
}

impl Mean {
    fn add(&mut self, value: Option<f32>) {
        if let Some(value) = value {
            self.sum += f64::from(value);
            self.count += 1;
        }
    }

    fn value(&self) -> Option<f32> {
        (self.count > 0).then(|| (self.sum / f64::from(self.count)) as f32)
    }
}

/// The statistics of a session (simulated state, on the session's entity next to its
/// `SessionState`, so a scenario reads them with `At(entity: "session", ...)`).
#[derive(Component, Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionStats {
    /// The round in progress, or the last one until the next starts.
    #[serde(default)]
    pub current: RoundStats,
    /// The rounds that ended.
    #[serde(default)]
    pub summary: StatsSummary,
}

/// Milliseconds from the start of tick `from` to the fraction `at` of tick `to`.
pub fn elapsed_ms(from: Tick, to: Tick, at: f32, rate: TickRate) -> f32 {
    let ticks = to.0.saturating_sub(from.0) as f64 + f64::from(at);
    (ticks * 1000.0 / f64::from(rate.hz())) as f32
}

/// The angle in degrees between the directions `a` and `b` (`atan2(|a × b|, a · b)` with
/// `libm`), in [0, 180].
pub fn angle_deg(a: Vec3, b: Vec3) -> f32 {
    libm::atan2f(a.cross(b).length(), a.dot(b)).to_degrees()
}

/// Whether `offset` (from the eye) is in front of `view` and inside the frustum whose sides have
/// the slopes `half_tangents` (horizontal, vertical).
pub fn in_frustum(view: ViewAngles, offset: Vec3, half_tangents: (f32, f32)) -> bool {
    let local = view.rotation().inverse() * offset;
    let depth = -local.z;
    depth > 0.0
        && local.x.abs() <= depth * half_tangents.0
        && local.y.abs() <= depth * half_tangents.1
}

/// The crosshair placement error in degrees if the head of `bot` is visible to `player` with
/// the field of view `fov` at 16:9: in the frustum of the player's view and in line of sight
/// from the eye (layer `World`); `None` otherwise.
pub fn head_in_sight(world: &World, player: Entity, bot: Entity, fov: FovSetting) -> Option<f32> {
    let eye = player_eye(world, player)?;
    let head = bot_eye(world, bot)?;
    let view = *world.get::<ViewAngles>(player)?;
    let offset = head - eye;
    (in_frustum(view, offset, fov.half_tangents(REFERENCE_ASPECT)) && clear_line(world, eye, head))
        .then(|| angle_deg(view.forward(), offset))
}

/// `trainer_stats` (phase `Gameplay`, after `bot_fire`, before `trainer_round_end`): for every
/// session with a round in progress, counts the player's shots of the tick (the first one of a
/// tick after V gives the reaction, the one that kills the bot the time to kill), then, until the
/// head has been visible, checks whether it is now ([`head_in_sight`]) and keeps V and the
/// placement error (ADR-0173).
pub fn stats(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let live: Vec<(Entity, Entity, Entity)> = world
        .query::<&SessionState>()
        .iter()
        .filter(|(_, state)| state.phase == SessionPhase::Live)
        .filter_map(|(session, state)| Some((session, state.bot?, state.player?)))
        .collect();
    if live.is_empty() {
        return;
    }
    let shots: Vec<Shot> = if world.contains_event::<Shot>() {
        world.events::<Shot>().to_vec()
    } else {
        Vec::new()
    };
    let kills: Vec<Kill> = if world.contains_event::<Kill>() {
        world.events::<Kill>().to_vec()
    } else {
        Vec::new()
    };
    for (session, bot, player) in live {
        let Some(mut stats) = world.get::<SessionStats>(session).map(|s| s.clone()) else {
            continue;
        };
        let fov = world
            .get::<SessionPlan>(session)
            .map_or_else(FovSetting::default, |plan| plan.fov);
        let round = &mut stats.current;
        for shot in shots.iter().filter(|shot| shot.by == player) {
            count(round, shot, bot, time.rate);
        }
        let killed = kills
            .iter()
            .any(|kill| kill.by == player && kill.target == bot);
        let killing = shots
            .iter()
            .find(|shot| shot.by == player && shot.entity == Some(bot));
        if let (true, None, Some(visible), Some(shot)) =
            (killed, round.time_to_kill_ms, round.visible_at, killing)
            && shot.tick > visible
        {
            round.time_to_kill_ms = Some(elapsed_ms(visible, shot.tick, shot.at, time.rate));
        }
        if round.visible_at.is_none()
            && alive(world, bot)
            && alive(world, player)
            && let Some(error) = head_in_sight(world, player, bot, fov)
        {
            round.visible_at = Some(time.tick);
            round.placement_error_deg = Some(error);
        }
        if let Some(slot) = world.get_mut::<SessionStats>(session) {
            *slot = stats;
        }
    }
}

/// Counts one shot of the player in `round`: a hit if it met `bot`, the first shot if it is the
/// first of a tick after V.
fn count(round: &mut RoundStats, shot: &Shot, bot: Entity, rate: TickRate) {
    let on_bot = shot.entity == Some(bot);
    round.shots += 1;
    if on_bot {
        round.hits += 1;
        round.headshots += u32::from(shot.part.as_deref() == Some(HEAD));
    }
    if let (None, Some(visible)) = (&round.first_shot, round.visible_at)
        && shot.tick > visible
    {
        round.first_shot = Some(FirstShot {
            tick: shot.tick,
            at: shot.at,
            part: if on_bot { shot.part.clone() } else { None },
        });
        round.reaction_ms = Some(elapsed_ms(visible, shot.tick, shot.at, rate));
    }
}

#[cfg(test)]
mod tests {
    use ferro_app::gameplay::{Hitscan, Shot};
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, Tick, TickRate, Transform};
    use ferro_ecs::{Entity, World};
    use ferro_input::{Aim, ViewAngles};
    use ferro_physics::{Collider, ColliderShape, Hitbox, Hitboxes, Pose, PrimitiveShape};

    use super::{
        FirstShot, RoundStats, SessionStats, StatsSummary, angle_deg, elapsed_ms, in_frustum, stats,
    };
    use crate::components::Health;
    use crate::damage::Kill;
    use crate::session::tests_support::live_state;
    use crate::session::{SessionPhase, SessionState};
    use crate::settings::{FovSetting, REFERENCE_ASPECT};

    #[test]
    fn times_count_from_the_start_of_the_visible_tick() {
        let rate = TickRate::DEFAULT;
        assert_eq!(elapsed_ms(Tick(100), Tick(120), 0.0, rate), 156.25);
        assert_eq!(elapsed_ms(Tick(100), Tick(120), 0.5, rate), 160.156_25);
        assert_eq!(elapsed_ms(Tick(100), Tick(101), 0.0, rate), 7.8125);
        assert_eq!(
            elapsed_ms(Tick(5), Tick(69), 0.0, TickRate::new(64).expect("rate")),
            1000.0
        );
    }

    #[test]
    fn angles_and_the_frustum() {
        assert_eq!(angle_deg(Vec3::NEG_Z, Vec3::NEG_Z * 3.0), 0.0);
        assert!((angle_deg(Vec3::NEG_Z, Vec3::X) - 90.0).abs() < 1e-5);
        assert!((angle_deg(Vec3::NEG_Z, Vec3::Z) - 180.0).abs() < 1e-5);
        let error = angle_deg(Vec3::NEG_Z, Vec3::new(3.0, 0.0, -10.0));
        assert!((error - 16.699_244).abs() < 1e-4, "{error}");
        let valorant = FovSetting::Valorant.half_tangents(REFERENCE_ASPECT);
        let ahead = ViewAngles::default();
        assert!(in_frustum(ahead, Vec3::new(0.0, 0.0, -5.0), valorant));
        assert!(
            !in_frustum(ahead, Vec3::new(0.0, 0.0, 5.0), valorant),
            "behind"
        );
        // 103° across: 51.5° to each side.
        assert!(
            in_frustum(ahead, Vec3::new(1.25, 0.0, -1.0), valorant),
            "51.3°"
        );
        assert!(
            !in_frustum(ahead, Vec3::new(1.27, 0.0, -1.0), valorant),
            "51.8°"
        );
        // 70.53° from top to bottom: 35.26° up and down.
        assert!(
            in_frustum(ahead, Vec3::new(0.0, 0.70, -1.0), valorant),
            "35.0°"
        );
        assert!(
            !in_frustum(ahead, Vec3::new(0.0, 0.72, -1.0), valorant),
            "35.8°"
        );
        // A view turned to the left (yaw 90 looks along -X).
        let left = ViewAngles::new(90.0, 0.0);
        assert!(in_frustum(left, Vec3::new(-5.0, 0.0, 1.0), valorant));
        assert!(!in_frustum(left, Vec3::new(0.0, 0.0, -5.0), valorant));
    }

    /// A world with a live round: the player at the origin looking along -Z, the bot 10 m ahead
    /// and 3 m to the left (its head at the player's eye height), at 128 Hz.
    fn world() -> (World, Entity, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        ferro_physics::ecs::register(&mut world).expect("physics");
        world.register_event::<Shot>().expect("shot");
        world.register_event::<Kill>().expect("kill");
        let player = world
            .spawn((
                Transform::default(),
                Hitscan::new(100.0),
                ViewAngles::default(),
                Health::new(100),
            ))
            .expect("player");
        let head = Hitbox {
            name: "head".to_owned(),
            shape: PrimitiveShape::Sphere { radius: 0.14 },
            offset: Pose::from(&Transform::from_translation(Vec3::new(0.0, 1.62, 0.0))),
            damage_multiplier: 4.0,
        };
        let bot = world
            .spawn((
                Transform::from_translation(Vec3::new(-3.0, 0.0, -10.0)),
                Hitboxes { parts: vec![head] },
                Health::new(150),
            ))
            .expect("bot");
        let session = world
            .spawn((live_state(bot, player), SessionStats::default()))
            .expect("session");
        ferro_physics::ecs::rebuild(&mut world);
        (world, session, bot, player)
    }

    /// A shot of the player: the fraction of the tick, what it met and the hitbox.
    type Fired<'a> = (f32, Option<Entity>, Option<&'a str>);

    /// Runs the system in `tick` after the player's `shots` and, if `kill`, the `Kill` of the
    /// bot by the player that the trainer's damage sends.
    fn tick(
        world: &mut World,
        players: (Entity, Entity),
        tick: u64,
        shots: &[Fired<'_>],
        kill: bool,
    ) {
        let (player, bot) = players;
        world.resource_mut::<SimTime>().tick = Tick(tick);
        world.clear_events();
        for &(at, target, part) in shots {
            let aim = Aim {
                yaw: 0.0,
                pitch: 0.0,
                forward: Vec3::NEG_Z,
                at,
                shown_tick: None,
                alpha: 1.0,
            };
            let mut shot = Shot::new(player, Tick(tick), &aim, Vec3::ZERO, None);
            shot.entity = target;
            shot.part = part.map(str::to_owned);
            world.send_event(shot);
        }
        if kill {
            world.send_event(Kill {
                by: player,
                target: bot,
                part: Some("head".to_owned()),
                tick: Tick(tick),
            });
        }
        stats(world);
    }

    fn current(world: &World, session: Entity) -> RoundStats {
        world
            .get::<SessionStats>(session)
            .expect("stats")
            .current
            .clone()
    }

    #[test]
    fn a_round_measures_the_sight_the_reaction_and_the_kill() {
        let (mut world, session, bot, player) = world();
        let both = (player, bot);
        // A shot before the head is visible: a pre-fire, not the first shot.
        world.get_mut::<ViewAngles>(player).expect("view").yaw = 180.0;
        tick(&mut world, both, 10, &[(0.0, None, None)], false);
        assert_eq!(
            current(&world, session).visible_at,
            None,
            "behind the player"
        );
        // Turned to the bot: visible from tick 11, 16.7° off the crosshair.
        *world.get_mut::<ViewAngles>(player).expect("view") = ViewAngles::default();
        tick(&mut world, both, 11, &[], false);
        let seen = current(&world, session);
        assert_eq!(seen.visible_at, Some(Tick(11)));
        let error = seen.placement_error_deg.expect("an error");
        assert!((error - 16.699).abs() < 1e-3, "{error}");
        // The next tick's shot is the first shot.
        tick(
            &mut world,
            both,
            12,
            &[(0.25, Some(bot), Some("body"))],
            false,
        );
        let first = current(&world, session);
        assert_eq!(
            first.first_shot,
            Some(FirstShot {
                tick: Tick(12),
                at: 0.25,
                part: Some("body".to_owned())
            })
        );
        assert_eq!(first.reaction_ms, Some(9.765_625), "1.25 ticks at 128 Hz");
        // The kill: a headshot and the `Kill` of the trainer's damage in the same tick.
        tick(
            &mut world,
            both,
            31,
            &[(0.0, Some(bot), Some("head"))],
            true,
        );
        let done = current(&world, session);
        assert_eq!(done.time_to_kill_ms, Some(156.25), "20 ticks after tick 11");
        assert_eq!((done.shots, done.hits, done.headshots), (3, 2, 1));
        assert_eq!(
            done.first_shot.map(|shot| shot.tick),
            Some(Tick(12)),
            "unchanged"
        );
    }

    #[test]
    fn a_shot_in_the_tick_the_head_shows_is_not_the_first_shot() {
        let (mut world, session, bot, player) = world();
        tick(&mut world, (player, bot), 5, &[(0.9, None, None)], false);
        let round = current(&world, session);
        assert_eq!((round.visible_at, round.shots), (Some(Tick(5)), 1));
        assert_eq!((round.first_shot, round.reaction_ms), (None, None));
        // A kill without a first shot after V (here a kill in tick V) has no time to kill.
        let (mut early, session, bot, player) = self::world();
        tick(
            &mut early,
            (player, bot),
            5,
            &[(0.0, Some(bot), Some("head"))],
            true,
        );
        assert_eq!(current(&early, session).time_to_kill_ms, None);
    }

    #[test]
    fn a_wall_or_a_dead_player_hides_the_head() {
        let (mut world, session, bot, player) = world();
        world
            .spawn((
                Transform::from_translation(Vec3::new(-1.5, 1.5, -5.0)),
                Collider::new(ColliderShape::Box {
                    half_extents: Vec3::new(1.0, 1.5, 0.2),
                }),
            ))
            .expect("wall");
        ferro_physics::ecs::rebuild(&mut world);
        tick(&mut world, (player, bot), 3, &[], false);
        assert_eq!(current(&world, session).visible_at, None, "behind the wall");
        let (mut open, session, bot, player) = self::world();
        open.get_mut::<Health>(player).expect("health").take(100);
        tick(&mut open, (player, bot), 3, &[], false);
        assert_eq!(
            current(&open, session).visible_at,
            None,
            "a dead player sees nothing"
        );
        // Outside a live round nothing is measured.
        let (mut waiting, session, bot, player) = self::world();
        if let Some(state) = waiting.get_mut::<SessionState>(session) {
            state.phase = SessionPhase::Waiting;
        }
        tick(&mut waiting, (player, bot), 3, &[(0.0, None, None)], false);
        assert_eq!(current(&waiting, session), RoundStats::default());
    }

    #[test]
    fn the_summary_sums_the_rounds_in_order() {
        let round =
            |shots: u32, hits: u32, heads: u32, first: Option<bool>, reaction: Option<f32>| {
                RoundStats {
                    shots,
                    hits,
                    headshots: heads,
                    first_shot: first.map(|hit| FirstShot {
                        tick: Tick(1),
                        at: 0.0,
                        part: hit.then(|| "head".to_owned()),
                    }),
                    reaction_ms: reaction,
                    time_to_kill_ms: reaction,
                    placement_error_deg: reaction.map(|r| r / 100.0),
                    ..RoundStats::default()
                }
            };
        let rounds = [
            round(4, 2, 1, Some(true), Some(200.0)),
            round(0, 0, 0, None, None),
            round(6, 3, 2, Some(false), Some(300.0)),
        ];
        let summary = StatsSummary::of(&rounds);
        assert_eq!(
            summary,
            StatsSummary {
                rounds: 3,
                shots: 10,
                hits: 5,
                headshots: 3,
                accuracy: Some(50.0),
                first_shot_accuracy: Some(50.0),
                headshot_rate: Some(60.0),
                reaction_ms: Some(250.0),
                time_to_kill_ms: Some(250.0),
                placement_error_deg: Some(2.5),
            }
        );
        assert_eq!(StatsSummary::of(&[]), StatsSummary::default());
        assert_eq!(StatsSummary::of(&rounds[1..2]).accuracy, None, "no shot");
    }
}
