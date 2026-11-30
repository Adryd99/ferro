//! Dead bots and players (ADR-0180): a bot that dies falls over, away from its killer, and loses
//! its hitboxes and its highlight until a round places it again; a dead player stands still until
//! the next round gives it its health back.

use std::f32::consts::FRAC_PI_2;

use ferro_app::gameplay::PoseHistory;
use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Component, Entity, With, World};
use ferro_input::InputControlled;
use ferro_physics::{Hitboxes, MoveIntent};
use ferro_scene::Highlight;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::Health;
use crate::damage::Kill;
use crate::ticks::ticks_for_ms;

/// Name of the [`fall`] system.
pub const FALL: &str = "trainer_fall";

/// Name of the [`dead_player`] system.
pub const DEAD_PLAYER: &str = "trainer_dead_player";

/// How long a dead bot takes to lie flat, in milliseconds (52 ticks at 128 Hz).
pub const FALL_MS: u32 = 400;

/// How far beyond its feet, along the fall, a bot tips over, in meters: half the depth of its
/// body, so that it lies on the floor instead of sinking into it.
pub const FALL_PIVOT_M: f32 = 0.15;

/// A bot on the floor (simulated state, ADR-0180): [`fall`] adds it in the tick of the bot's
/// death and takes its `Hitboxes` and `Highlight` into it; a round that places the bot again gives
/// them back ([`stand_up`]). Scenes never write it.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fallen {
    /// The tick of the death: the fall starts at the end of it.
    pub tick: Tick,
    /// The pose the bot stood in when it died.
    pub standing: Transform,
    /// The point of the floor it tips over, in world space.
    pub pivot: [f32; 3],
    /// The horizontal unit axis it tips around, in world space.
    pub axis: [f32; 3],
    /// Its hitboxes, given back when a round places it again.
    #[serde(default)]
    pub hitboxes: Option<Hitboxes>,
    /// Its highlight, given back with the hitboxes.
    #[serde(default)]
    pub highlight: Option<Highlight>,
}

impl Fallen {
    /// The fall of a bot standing at `standing` that dies at `tick`, tipping over towards the
    /// horizontal unit `direction`.
    pub fn new(tick: Tick, standing: Transform, direction: Vec3) -> Self {
        let pivot = standing.translation + direction * FALL_PIVOT_M;
        Self {
            tick,
            standing,
            pivot: pivot.to_array(),
            axis: Vec3::Y.cross(direction).normalize_or_zero().to_array(),
            hitboxes: None,
            highlight: None,
        }
    }

    /// The bot's pose `ticks` after its death, for a fall of `duration` ticks: turned by
    /// 90° × p² around the axis through the pivot (p = ticks / duration, at most 1), computed
    /// from the standing pose, so every tick gives the same bits on every platform.
    pub fn pose(&self, ticks: u64, duration: u32) -> Transform {
        let progress = if duration == 0 || ticks >= u64::from(duration) {
            1.0
        } else {
            // Both below `duration`, a u32: exact enough for a ratio in [0, 1).
            ticks as f32 / duration as f32
        };
        let turn =
            Quat::from_axis_angle(Vec3::from_array(self.axis), FRAC_PI_2 * progress * progress);
        let pivot = Vec3::from_array(self.pivot);
        Transform {
            translation: pivot + turn * (self.standing.translation - pivot),
            rotation: (turn * self.standing.rotation).normalize(),
            scale: self.standing.scale,
        }
    }
}

/// `trainer_fall` (phase `Gameplay`, after `trainer_round_end`, ADR-0180): every bot killed in the
/// tick (the target of a [`Kill`] with `Hitboxes`, not already fallen) gets [`Fallen`] and loses
/// its `Hitboxes`, its `Highlight` and its `PoseHistory`; then every fallen entity takes the pose
/// of its fall at this tick ([`Fallen::pose`], [`FALL_MS`]).
pub fn fall(world: &mut World) {
    let time = *world.resource::<SimTime>();
    if world.contains_event::<Kill>() {
        let kills: Vec<(Entity, Entity)> = world
            .events::<Kill>()
            .iter()
            .map(|kill| (kill.target, kill.by))
            .collect();
        for (bot, killer) in kills {
            knock_down(world, bot, killer, time.tick);
        }
    }
    let duration = ticks_for_ms(FALL_MS, time.rate);
    let poses: Vec<(Entity, Transform)> = world
        .query::<&Fallen>()
        .iter()
        .map(|(entity, fallen)| {
            let ticks = time.tick.0.saturating_sub(fallen.tick.0);
            (entity, fallen.pose(ticks, duration))
        })
        .collect();
    for (entity, pose) in poses {
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            *transform = pose;
        }
    }
}

/// Lays `bot`, killed by `killer` at `now`, on the floor (see [`fall`]).
fn knock_down(world: &mut World, bot: Entity, killer: Entity, now: Tick) {
    if world.contains::<Fallen>(bot) || !world.contains::<Hitboxes>(bot) {
        return;
    }
    let Some(standing) = world.get::<Transform>(bot).map(|transform| *transform) else {
        return;
    };
    let killer_at = world
        .get::<Transform>(killer)
        .map(|transform| transform.translation);
    let mut fallen = Fallen::new(now, standing, fall_direction(&standing, killer_at));
    fallen.hitboxes = world.remove::<Hitboxes>(bot);
    fallen.highlight = world.remove::<Highlight>(bot);
    world.remove::<PoseHistory>(bot);
    // Alive: it has a `Transform` (read above).
    let _ = world.insert(bot, fallen);
}

/// The horizontal unit direction a bot standing at `standing` falls towards: away from its
/// killer at `killer`, or backwards (its +Z) without a killer or with one right above or below.
pub fn fall_direction(standing: &Transform, killer: Option<Vec3>) -> Vec3 {
    let backwards = standing.rotation * Vec3::Z;
    let away = killer.map_or(Vec3::ZERO, |killer| standing.translation - killer);
    let flat = Vec3::new(away.x, 0.0, away.z);
    let flat_back = Vec3::new(backwards.x, 0.0, backwards.z);
    flat.try_normalize()
        .or_else(|| flat_back.try_normalize())
        .unwrap_or(Vec3::Z)
}

/// Gives `bot` back what it lost when it fell (its `Hitboxes` and `Highlight`) and removes its
/// [`Fallen`]; a bot that did not fall is left as it is. The round places it right after
/// (ADR-0172, ADR-0180).
pub fn stand_up(world: &mut World, bot: Entity) {
    let Some(fallen) = world.remove::<Fallen>(bot) else {
        return;
    };
    if let Some(hitboxes) = fallen.hitboxes {
        // Alive: it had a `Fallen`.
        let _ = world.insert(bot, hitboxes);
    }
    if let Some(highlight) = fallen.highlight {
        let _ = world.insert(bot, highlight);
    }
    if let Some(transform) = world.get_mut::<Transform>(bot) {
        *transform = fallen.standing;
    }
}

/// `trainer_dead_player` (phase `PreUpdate`, after `trainer_trigger`, ADR-0180): every
/// input-controlled character with no hit point left gets the idle `MoveIntent` (no movement,
/// jump, crouch or walk; the view's yaw kept), so it stands still until a round gives it its
/// health back. Its shots and reloads are already dropped by the trigger (ADR-0170).
pub fn dead_player(world: &mut World) {
    let dead: Vec<Entity> = world
        .query_filtered::<&Health, With<InputControlled>>()
        .iter()
        .filter(|(_, health)| !health.is_alive())
        .map(|(entity, _)| entity)
        .collect();
    for entity in dead {
        if let Some(intent) = world.get_mut::<MoveIntent>(entity) {
            *intent = MoveIntent {
                yaw_degrees: intent.yaw_degrees,
                ..MoveIntent::default()
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, Tick, TickRate, Transform};
    use ferro_ecs::{Entity, World};
    use ferro_input::InputControlled;
    use ferro_physics::{Hitbox, Hitboxes, MoveIntent, Pose, PrimitiveShape};
    use ferro_scene::Highlight;

    use super::{FALL_PIVOT_M, Fallen, dead_player, fall, fall_direction, stand_up};
    use crate::components::Health;
    use crate::damage::{Damage, Kill, hurt};

    fn hitboxes() -> Hitboxes {
        Hitboxes {
            parts: vec![Hitbox {
                name: "head".to_owned(),
                shape: PrimitiveShape::Sphere { radius: 0.14 },
                offset: Pose::from(&Transform::from_translation(Vec3::new(0.0, 1.62, 0.0))),
                damage_multiplier: 4.0,
            }],
        }
    }

    /// A world with the player at the origin and a bot 6 m ahead (-Z), facing the player.
    fn world() -> (World, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        world.register::<Fallen>().expect("register");
        world.register_event::<Damage>().expect("register");
        world.register_event::<Kill>().expect("register");
        let player = world
            .spawn((
                Transform::IDENTITY,
                InputControlled {},
                Health::new(100),
                MoveIntent::default(),
            ))
            .expect("player");
        let bot = world
            .spawn((
                Transform {
                    translation: Vec3::new(0.0, 0.0, -6.0),
                    ..Transform::from_yaw_degrees(180.0)
                },
                Health::new(150),
                hitboxes(),
                Highlight::default(),
            ))
            .expect("bot");
        (world, player, bot)
    }

    fn step(world: &mut World, tick: u64) {
        world.resource_mut::<SimTime>().tick = Tick(tick);
        fall(world);
        world.clear_events();
    }

    fn head_height(world: &World, bot: Entity) -> f32 {
        let transform = *world.get::<Transform>(bot).expect("transform");
        transform.transform_point(Vec3::new(0.0, 1.62, 0.0)).y
    }

    #[test]
    fn a_killed_bot_falls_away_from_its_killer_and_loses_its_hitboxes_and_highlight() {
        let (mut world, player, bot) = world();
        world.resource_mut::<SimTime>().tick = Tick(10);
        assert!(hurt(
            &mut world,
            player,
            bot,
            Some("head".into()),
            160,
            Tick(10)
        ));
        step(&mut world, 10);
        let fallen = world.get::<Fallen>(bot).expect("fallen").clone();
        assert_eq!(fallen.tick, Tick(10));
        assert_eq!(fallen.hitboxes, Some(hitboxes()));
        assert_eq!(fallen.highlight, Some(Highlight::default()));
        assert!(!world.contains::<Hitboxes>(bot) && !world.contains::<Highlight>(bot));
        assert_eq!(
            fallen.pivot,
            [0.0, 0.0, -6.0 - FALL_PIVOT_M],
            "beyond its feet, away from the player"
        );
        assert!(
            (head_height(&world, bot) - 1.62).abs() < 1e-6,
            "still upright"
        );

        // Halfway through the 52 ticks of the fall: a quarter of the angle (ease-in).
        step(&mut world, 36);
        let half = head_height(&world, bot);
        assert!(half > 1.4 && half < 1.62, "{half}");
        // Flat after 52 ticks and from then on, its head on the floor, away from the player.
        step(&mut world, 62);
        let flat = *world.get::<Transform>(bot).expect("transform");
        let head = flat.transform_point(Vec3::new(0.0, 1.62, 0.0));
        assert!(head.y.abs() < 0.2, "{head}");
        assert!(head.z < -7.5, "{head}");
        step(&mut world, 500);
        assert_eq!(*world.get::<Transform>(bot).expect("transform"), flat);

        // A round stands it up: its hitboxes and highlight are back, the standing pose too.
        stand_up(&mut world, bot);
        assert!(!world.contains::<Fallen>(bot));
        assert_eq!(world.get::<Hitboxes>(bot).as_deref(), Some(&hitboxes()));
        assert!(world.contains::<Highlight>(bot));
        assert_eq!(
            *world.get::<Transform>(bot).expect("transform"),
            fallen.standing
        );
        stand_up(&mut world, bot);
        assert!(
            world.contains::<Hitboxes>(bot),
            "a standing bot is left as it is"
        );
    }

    #[test]
    fn only_targets_with_hitboxes_fall_and_only_once() {
        let (mut world, player, bot) = world();
        // The player killed by the bot has no hitboxes: it does not fall.
        hurt(&mut world, bot, player, None, 100, Tick(0));
        step(&mut world, 0);
        assert!(!world.contains::<Fallen>(player));
        assert_eq!(
            *world.get::<Transform>(player).expect("pose"),
            Transform::IDENTITY
        );
        // A second kill event on a fallen bot changes nothing.
        hurt(&mut world, player, bot, Some("head".into()), 160, Tick(1));
        step(&mut world, 1);
        let first = world.get::<Fallen>(bot).expect("fallen").clone();
        world.send_event(Kill {
            by: player,
            target: bot,
            part: None,
            tick: Tick(2),
        });
        step(&mut world, 2);
        assert_eq!(world.get::<Fallen>(bot).as_deref(), Some(&first));
    }

    #[test]
    fn the_fall_goes_backwards_without_a_killer_to_fall_away_from() {
        let facing_player = Transform::from_yaw_degrees(180.0);
        assert!(fall_direction(&facing_player, None).abs_diff_eq(Vec3::NEG_Z, 1e-6));
        let above = Some(Vec3::new(0.0, 5.0, 0.0));
        assert!(fall_direction(&facing_player, above).abs_diff_eq(Vec3::NEG_Z, 1e-6));
        let from_the_right = Some(Vec3::new(3.0, 1.0, 0.0));
        assert!(
            fall_direction(&Transform::IDENTITY, from_the_right).abs_diff_eq(Vec3::NEG_X, 1e-6)
        );
        let fallen = Fallen::new(Tick(0), Transform::IDENTITY, Vec3::NEG_X);
        assert_eq!(fallen.pose(0, 52), Transform::IDENTITY);
        assert_eq!(
            fallen.pose(52, 0),
            fallen.pose(52, 52),
            "no duration: flat at once"
        );
    }

    #[test]
    fn a_dead_player_gets_the_idle_intent_and_a_live_one_keeps_its_own() {
        let (mut world, player, _) = world();
        let walking = MoveIntent {
            forward: 1.0,
            right: -1.0,
            jump: true,
            crouch: true,
            walk: true,
            yaw_degrees: 30.0,
        };
        *world.get_mut::<MoveIntent>(player).expect("intent") = walking;
        dead_player(&mut world);
        assert_eq!(*world.get::<MoveIntent>(player).expect("intent"), walking);
        world.get_mut::<Health>(player).expect("health").take(100);
        dead_player(&mut world);
        assert_eq!(
            *world.get::<MoveIntent>(player).expect("intent"),
            MoveIntent {
                yaw_degrees: 30.0,
                ..MoveIntent::default()
            }
        );
    }
}
