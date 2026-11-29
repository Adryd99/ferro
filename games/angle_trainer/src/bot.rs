//! The bot of a session in a round (ADR-0171): its round, its line of sight to the player and
//! its shots.

use ferro_app::gameplay::{DEFAULT_EYE_HEIGHT, Hitscan};
use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform, WorldRng};
use ferro_ecs::{Component, Entity, Event, World};
use ferro_physics::{Hitboxes, Layer, LayerMask, Pose, QueryFilter, Ray};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::Health;
use crate::damage::hurt;
use crate::ticks::after;

/// Name of the [`bot_sight`] system.
pub const BOT_SIGHT: &str = "bot_sight";

/// Name of the [`bot_fire`] system and of its random stream.
pub const BOT_FIRE: &str = "bot_fire";

/// The round of the bot of a session (simulated state): the session gives it when it starts,
/// inactive, and every round fills it with the round's draws (ADR-0172). A bot with a
/// `BotRound` never makes the free peek.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BotRound {
    /// The number of the round (0 before the first).
    pub round: u32,
    /// Whether the round is on: the bot peeks, looks and shoots.
    pub active: bool,
    /// The angle peeked.
    #[serde(default)]
    pub angle: Option<Entity>,
    /// The player it shoots at.
    #[serde(default)]
    pub target: Option<Entity>,
    /// Unit direction out of cover.
    pub direction: [f32; 3],
    /// How far out it goes, in meters.
    pub distance: f32,
    /// How fast it moves, in meters per second.
    pub speed: f32,
    /// Ticks out before going back; `None` for a hold, which never comes back.
    #[serde(default)]
    pub hold_ticks: Option<u32>,
    /// Ticks behind cover before every peek.
    pub cover_ticks: u32,
    /// Ticks the bot must see the player before its first shot.
    pub reaction_ticks: u32,
    /// Chance that a shot hits, in [0, 1].
    pub accuracy: f32,
    /// Ticks between two shots.
    pub fire_interval_ticks: u32,
    /// Damage of a hit on the player.
    pub damage: u32,
    /// The first tick of the line of sight in progress; `None` when the bot does not see the
    /// player.
    #[serde(default)]
    pub seen_since: Option<Tick>,
    /// The first tick the next shot can fire.
    #[serde(default)]
    pub next_shot: Tick,
}

impl BotRound {
    /// A bot waiting for the first round of a session against `target`.
    pub fn waiting(target: Entity) -> Self {
        Self {
            round: 0,
            active: false,
            angle: None,
            target: Some(target),
            direction: [0.0; 3],
            distance: 0.0,
            speed: 0.0,
            hold_ticks: Some(0),
            cover_ticks: 0,
            reaction_ticks: 0,
            accuracy: 0.0,
            fire_interval_ticks: 1,
            damage: 0,
            seen_since: None,
            next_shot: Tick(0),
        }
    }
}

/// A shot of a bot at the player: hit or miss.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BotShot {
    /// The bot.
    #[event(by)]
    pub by: Entity,
    /// The player.
    #[event(entity)]
    pub target: Entity,
    /// Whether it hit.
    pub hit: bool,
    /// The tick of the shot.
    pub tick: Tick,
}

/// Where a bot looks from: the center of its `head` hitbox at its pose, otherwise the default
/// eye height above its feet.
pub fn bot_eye(world: &World, bot: Entity) -> Option<Vec3> {
    let pose = Pose::from(&*world.get::<Transform>(bot)?);
    let head = world
        .get::<Hitboxes>(bot)
        .and_then(|hitboxes| hitboxes.get("head").map(|head| head.offset.translation))
        .unwrap_or(Vec3::new(0.0, DEFAULT_EYE_HEIGHT, 0.0));
    Some(pose.transform_point(head))
}

/// Where a player looks from: their `Hitscan` eye (the default height without a weapon).
pub fn player_eye(world: &World, player: Entity) -> Option<Vec3> {
    let pose = Pose::from(&*world.get::<Transform>(player)?);
    let height = world
        .get::<Hitscan>(player)
        .map_or(DEFAULT_EYE_HEIGHT, |hitscan| hitscan.eye_height);
    Some(pose.transform_point(Vec3::new(0.0, height, 0.0)))
}

/// Whether nothing of the world's geometry (layer `World`, as of the last physics step) stands
/// between the points `from` and `to`.
pub fn clear_line(world: &World, from: Vec3, to: Vec3) -> bool {
    let distance = from.distance(to);
    if !distance.is_finite() {
        return false;
    }
    let filter = QueryFilter::new(LayerMask::from_layer(Layer::World));
    ferro_physics::ecs::raycast(world, Ray::new(from, to - from), distance, &filter).is_none()
}

/// Whether `entity` is alive with hit points left (an entity without `Health` counts as alive).
pub(crate) fn alive(world: &World, entity: Entity) -> bool {
    world.is_alive(entity)
        && world
            .get::<Health>(entity)
            .is_none_or(|health| health.is_alive())
}

/// `bot_sight` (phase `Gameplay`, after the peek): for every bot of a round in progress,
/// alive, against a live player, the line of sight from its head at this tick's pose to the
/// player's eye ([`clear_line`]); `seen_since` keeps the first tick of the sight in progress
/// and goes back to `None` when it is lost, so the reaction starts over.
pub fn bot_sight(world: &mut World) {
    let tick = world.resource::<SimTime>().tick;
    let bots: Vec<(Entity, Option<Entity>, bool)> = world
        .query::<&BotRound>()
        .iter()
        .map(|(bot, round)| (bot, round.target, round.active))
        .collect();
    for (bot, target, active) in bots {
        let sees = active
            && alive(world, bot)
            && target.is_some_and(|player| {
                alive(world, player)
                    && match (bot_eye(world, bot), player_eye(world, player)) {
                        (Some(from), Some(to)) => clear_line(world, from, to),
                        _ => false,
                    }
            });
        if let Some(round) = world.get_mut::<BotRound>(bot) {
            round.seen_since = if sees {
                round.seen_since.or(Some(tick))
            } else {
                None
            };
        }
    }
}

/// `bot_fire` (phase `Gameplay`, after the sight): a bot that has seen the player for
/// `reaction_ticks` fires once `next_shot` is reached, one draw of `chance(accuracy)` from the
/// stream `bot_fire` per shot in entity order, sends [`BotShot`] and, on a hit, hurts the player
/// with its `damage` (a `Kill` without a part when it is the last hit point).
pub fn bot_fire(world: &mut World) {
    let tick = world.resource::<SimTime>().tick;
    let bots: Vec<(Entity, BotRound)> = world
        .query::<&BotRound>()
        .iter()
        .map(|(bot, round)| (bot, round.clone()))
        .collect();
    for (bot, round) in bots {
        let (Some(target), Some(since)) = (round.target, round.seen_since) else {
            continue;
        };
        let ready = round.active
            && tick >= after(since, round.reaction_ticks)
            && tick >= round.next_shot
            && alive(world, bot)
            && alive(world, target);
        if !ready {
            continue;
        }
        let hit = world
            .resource_mut::<WorldRng>()
            .stream(BOT_FIRE)
            .chance(round.accuracy);
        world.send_event(BotShot {
            by: bot,
            target,
            hit,
            tick,
        });
        if let Some(slot) = world.get_mut::<BotRound>(bot) {
            slot.next_shot = after(tick, round.fire_interval_ticks.max(1));
        }
        if hit {
            hurt(world, bot, target, None, round.damage, tick);
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, Tick, Transform, WorldRng};
    use ferro_ecs::{Entity, World};
    use ferro_physics::{Collider, ColliderShape};

    use super::{BotRound, BotShot, bot_eye, bot_fire, bot_sight, clear_line, player_eye};
    use crate::components::Health;
    use crate::damage::{Damage, Kill};

    /// A world with physics, a bot at the origin facing +Z and a player 6 m away along +Z.
    fn world() -> (World, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(SimTime::default());
        world.insert_resource(WorldRng::new(11));
        ferro_physics::ecs::register(&mut world).expect("physics");
        for result in [
            world.register_event::<BotShot>(),
            world.register_event::<Damage>(),
            world.register_event::<Kill>(),
        ] {
            result.expect("event");
        }
        let player = world
            .spawn((
                Transform::from_translation(Vec3::new(0.0, 0.0, 6.0)),
                Health::new(100),
            ))
            .expect("player");
        let round = BotRound {
            active: true,
            reaction_ticks: 3,
            accuracy: 1.0,
            fire_interval_ticks: 4,
            damage: 30,
            ..BotRound::waiting(player)
        };
        let bot = world
            .spawn((Transform::from_yaw_degrees(180.0), Health::new(150), round))
            .expect("bot");
        ferro_physics::ecs::rebuild(&mut world);
        (world, bot, player)
    }

    fn step(world: &mut World, tick: u64) {
        world.resource_mut::<SimTime>().tick = Tick(tick);
        world.clear_events();
        bot_sight(world);
        bot_fire(world);
    }

    fn round(world: &World, bot: Entity) -> BotRound {
        world.get::<BotRound>(bot).expect("round").clone()
    }

    #[test]
    fn eyes_are_the_head_and_the_weapons_eye() {
        let (world, bot, player) = world();
        assert_eq!(bot_eye(&world, bot), Some(Vec3::new(0.0, 1.62, 0.0)));
        assert_eq!(player_eye(&world, player), Some(Vec3::new(0.0, 1.62, 6.0)));
        assert!(clear_line(&world, Vec3::ZERO, Vec3::X));
    }

    #[test]
    fn the_bot_fires_after_its_reaction_then_at_its_interval() {
        let (mut world, bot, player) = world();
        let mut shots = Vec::new();
        for tick in 0..12 {
            step(&mut world, tick);
            shots.extend(world.events::<BotShot>().iter().map(|shot| shot.tick.0));
        }
        assert_eq!(round(&world, bot).seen_since, Some(Tick(0)));
        assert_eq!(shots, [3, 7, 11], "seen at 0, reaction 3, interval 4");
        assert_eq!(world.get::<Health>(player).expect("health").points(), 10);
        step(&mut world, 15);
        assert_eq!(world.events::<Kill>().len(), 1, "the fourth hit kills");
        assert_eq!(world.events::<Kill>()[0].part, None);
        step(&mut world, 19);
        assert!(world.events::<BotShot>().is_empty(), "the player is dead");
    }

    #[test]
    fn a_wall_breaks_the_sight_and_the_reaction_starts_over() {
        let (mut world, bot, _) = world();
        step(&mut world, 0);
        step(&mut world, 1);
        let wall = world
            .spawn((
                Transform::from_translation(Vec3::new(0.0, 1.5, 3.0)),
                Collider::new(ColliderShape::Box {
                    half_extents: Vec3::new(2.0, 1.5, 0.2),
                }),
            ))
            .expect("wall");
        ferro_physics::ecs::rebuild(&mut world);
        step(&mut world, 2);
        assert_eq!(round(&world, bot).seen_since, None);
        assert!(world.despawn(wall));
        ferro_physics::ecs::rebuild(&mut world);
        let mut shots = Vec::new();
        for tick in 5..10 {
            step(&mut world, tick);
            shots.extend(world.events::<BotShot>().iter().map(|shot| shot.tick.0));
        }
        assert_eq!(round(&world, bot).seen_since, Some(Tick(5)));
        assert_eq!(shots, [8], "seen again at 5, reaction 3");
    }

    #[test]
    fn accuracy_is_a_seeded_chance_per_shot() {
        let misses = |accuracy: f32| {
            let (mut world, bot, player) = world();
            if let Some(round) = world.get_mut::<BotRound>(bot) {
                round.accuracy = accuracy;
                round.damage = 1;
            }
            let mut hits = Vec::new();
            for tick in 0..400 {
                step(&mut world, tick);
                hits.extend(world.events::<BotShot>().iter().map(|shot| shot.hit));
            }
            let left = world.get::<Health>(player).expect("health").points();
            (hits, left)
        };
        let (never, full) = misses(0.0);
        assert!(!never.is_empty() && never.iter().all(|hit| !hit));
        assert_eq!(full, 100);
        let (some, left) = misses(0.5);
        let hits = some.iter().filter(|hit| **hit).count();
        assert_eq!(left as usize, 100 - hits, "one point per hit");
        assert!(hits > 30 && hits < 70, "{hits} hits of {}", some.len());
        assert_eq!(misses(0.5), (some, left), "the same draws every run");
    }

    #[test]
    fn an_inactive_or_dead_bot_neither_looks_nor_fires() {
        let (mut world, bot, _) = world();
        if let Some(round) = world.get_mut::<BotRound>(bot) {
            round.active = false;
        }
        step(&mut world, 0);
        assert_eq!(round(&world, bot).seen_since, None);
        if let Some(round) = world.get_mut::<BotRound>(bot) {
            round.active = true;
        }
        world.get_mut::<Health>(bot).expect("health").take(150);
        for tick in 1..10 {
            step(&mut world, tick);
            assert!(world.events::<BotShot>().is_empty());
        }
    }
}
