//! Damage and kills (ADR-0170): the player's shots on hitboxes and the bots' hits take hit
//! points from `Health`, and the hit that takes the last one is a kill.

use ferro_app::gameplay::Shot;
use ferro_core::{SimTime, Tick};
use ferro_ecs::{Entity, Event, World};
use ferro_physics::Hitboxes;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::Health;
use crate::weapon::{Weapon, weapon_of};

/// Name of the [`damage`] system.
pub const DAMAGE: &str = "trainer_damage";

/// Hit points taken from an entity.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Damage {
    /// Who dealt it.
    #[event(by)]
    pub by: Entity,
    /// Who took it.
    #[event(entity)]
    pub target: Entity,
    /// The hitbox hit (`head`); `None` for a bot's hit on the player.
    pub part: Option<String>,
    /// Hit points taken.
    pub amount: u32,
    /// Hit points left.
    pub health: u32,
    /// The tick of the hit.
    pub tick: Tick,
}

/// An entity's last hit point was taken: `Event(kind: "Kill", by: "player")` in a scenario.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kill {
    /// Who killed.
    #[event(by)]
    pub by: Entity,
    /// Who died.
    #[event(entity)]
    pub target: Entity,
    /// The hitbox of the killing hit; `None` for a bot's hit on the player.
    pub part: Option<String>,
    /// The tick of the kill.
    pub tick: Tick,
}

/// Takes `amount` hit points from `target`, alive with a [`Health`], for a hit of `by` on
/// `part` at `tick`: sends [`Damage`] and, when no hit point is left, [`Kill`]. Returns whether
/// it killed; a target without health or already dead takes nothing.
///
/// # Panics
///
/// If the events are not registered (the trainer's setup registers them).
pub fn hurt(
    world: &mut World,
    by: Entity,
    target: Entity,
    part: Option<String>,
    amount: u32,
    tick: Tick,
) -> bool {
    let Some(health) = world.get_mut::<Health>(target) else {
        return false;
    };
    if !health.is_alive() {
        return false;
    }
    let left = health.take(amount);
    world.send_event(Damage {
        by,
        target,
        part: part.clone(),
        amount,
        health: left,
        tick,
    });
    if left > 0 {
        return false;
    }
    world.send_event(Kill {
        by,
        target,
        part,
        tick,
    });
    true
}

/// `trainer_damage` (phase `Gameplay`, right after the engine's `gameplay_fire_hitscan`): every
/// `Shot` of the tick on a hitbox, fired by a shooter with a [`Weapon`], hurts the target with
/// the weapon's damage on that part (its multiplier, else the hitbox's), in the order the shots
/// were sent.
pub fn damage(world: &mut World) {
    if !world.contains_event::<Shot>() {
        return;
    }
    let tick = world.resource::<SimTime>().tick;
    let shots: Vec<Shot> = world.events::<Shot>().to_vec();
    for shot in shots {
        let (Some(target), Some(part)) = (shot.entity, shot.part) else {
            continue;
        };
        let Some(weapon) = weapon_of(world, shot.by) else {
            continue;
        };
        let Some(amount) = world.get::<Weapon>(weapon).map(|weapon| {
            let hitbox = world
                .get::<Hitboxes>(target)
                .and_then(|hitboxes| hitboxes.get(&part).map(|hitbox| hitbox.damage_multiplier))
                .unwrap_or(1.0);
            weapon.damage_on(&part, hitbox)
        }) else {
            continue;
        };
        hurt(world, shot.by, target, Some(part), amount, tick);
    }
}

#[cfg(test)]
mod tests {
    use ferro_app::gameplay::Shot;
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, Tick, Transform};
    use ferro_ecs::{Entity, Name, World};
    use ferro_input::Aim;
    use ferro_physics::{Hitbox, Hitboxes, Pose, PrimitiveShape};
    use ferro_scene::Attachment;

    use super::{Damage, Kill, damage, hurt};
    use crate::components::Health;

    fn hitboxes() -> Hitboxes {
        let part = |name: &str, multiplier: f32| Hitbox {
            name: name.to_owned(),
            shape: PrimitiveShape::Sphere { radius: 0.1 },
            offset: Pose::default(),
            damage_multiplier: multiplier,
        };
        Hitboxes {
            parts: vec![part("head", 4.0), part("body", 1.0), part("legs", 0.75)],
        }
    }

    fn world() -> (World, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(SimTime::default());
        world.register_event::<Shot>().expect("shot");
        world.register_event::<Damage>().expect("damage");
        world.register_event::<Kill>().expect("kill");
        let player = world
            .spawn((Name::new("player"), Transform::default()))
            .expect("player");
        world
            .spawn((
                crate::weapon::tests::rifle(),
                Attachment {
                    parent: player,
                    local: Transform::default(),
                },
            ))
            .expect("weapon");
        let bot = world
            .spawn((Name::new("bot_1"), Health::new(150), hitboxes()))
            .expect("bot");
        (world, player, bot)
    }

    fn shot(by: Entity, target: Option<Entity>, part: Option<&str>) -> Shot {
        let aim = Aim {
            yaw: 0.0,
            pitch: 0.0,
            forward: Vec3::NEG_Z,
            at: 0.5,
            shown_tick: None,
            alpha: 1.0,
        };
        let mut shot = Shot::new(by, Tick(0), &aim, Vec3::ZERO, None);
        shot.entity = target;
        shot.part = part.map(str::to_owned);
        shot
    }

    fn health(world: &World, entity: Entity) -> u32 {
        world.get::<Health>(entity).expect("health").points()
    }

    #[test]
    fn a_headshot_kills_and_body_shots_do_not() {
        let (mut world, player, bot) = world();
        world.send_event(shot(player, Some(bot), Some("body")));
        world.send_event(shot(player, Some(bot), Some("legs")));
        damage(&mut world);
        assert_eq!(
            health(&world, bot),
            150 - 40 - 34,
            "the rifle's legs multiplier wins"
        );
        let hits: Vec<(u32, u32)> = world
            .events::<Damage>()
            .iter()
            .map(|d| (d.amount, d.health))
            .collect();
        assert_eq!(hits, [(40, 110), (34, 76)]);
        assert!(world.events::<Kill>().is_empty());

        world.clear_events();
        world.send_event(shot(player, Some(bot), Some("head")));
        world.send_event(shot(player, Some(bot), Some("head")));
        damage(&mut world);
        assert_eq!(world.get::<Health>(bot).expect("health").current, Some(0));
        let kills = world.events::<Kill>().to_vec();
        assert_eq!(kills.len(), 1, "a dead bot is not killed twice");
        assert_eq!(
            (kills[0].by, kills[0].target, kills[0].part.as_deref()),
            (player, bot, Some("head"))
        );
        assert_eq!(world.events::<Damage>().len(), 1, "nor hurt");
    }

    #[test]
    fn misses_walls_and_shooters_without_a_weapon_deal_nothing() {
        let (mut world, player, bot) = world();
        let wall = world.spawn(Name::new("wall")).expect("wall");
        let unarmed = world.spawn(Name::new("other")).expect("other");
        world.send_event(shot(player, None, None));
        world.send_event(shot(player, Some(wall), None));
        world.send_event(shot(unarmed, Some(bot), Some("head")));
        damage(&mut world);
        assert!(world.events::<Damage>().is_empty());
        assert_eq!(health(&world, bot), 150);
        assert!(
            !hurt(&mut world, player, wall, None, 10, Tick(0)),
            "no health"
        );
        assert!(hurt(&mut world, unarmed, bot, None, 150, Tick(3)), "a kill");
        assert_eq!(world.events::<Kill>()[0].tick, Tick(3));
    }
}
