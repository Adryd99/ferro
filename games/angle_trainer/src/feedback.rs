//! The player's hit and kill feedback (ADR-0178): the ticks of the player's last hit on a bot,
//! last kill and last hit taken, kept on the player's entity so that the HUD shows a hit
//! marker, a kill banner and a damage flash for a moment after them.

use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{Component, Entity, World};
use ferro_input::InputControlled;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::damage::{Damage, Kill};

/// Name of the [`feedback`] system.
pub const FEEDBACK: &str = "trainer_feedback";

/// How long the HUD shows the hit marker after a hit, in milliseconds.
pub const HIT_MARKER_MS: u32 = 250;

/// How long the HUD shows the kill banner after a kill, in milliseconds.
pub const KILL_BANNER_MS: u32 = 1_000;

/// How long the HUD flashes after the player is hit, in milliseconds.
pub const HURT_FLASH_MS: u32 = 300;

/// The last hits of an input-controlled entity (the player), simulated state: the HUD reads it
/// ([`crate::hud::values`]), scenarios can check it. Added by [`feedback`] at the first hit.
#[derive(Component, Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    /// The tick of the last hit on a bot.
    #[serde(default)]
    pub hit: Option<Tick>,
    /// The hitbox of that hit (`head`, `body`, `legs`).
    #[serde(default)]
    pub hit_part: Option<String>,
    /// The tick of the last kill.
    #[serde(default)]
    pub kill: Option<Tick>,
    /// The hitbox of the killing hit.
    #[serde(default)]
    pub kill_part: Option<String>,
    /// The tick of the last hit taken.
    #[serde(default)]
    pub hurt: Option<Tick>,
}

impl Feedback {
    /// Whether the event of tick `at` happened at most `window_ms` before the tick about to
    /// run (`now`) at `rate`: from the end of its tick, for that long.
    pub fn recent(at: Option<Tick>, now: Tick, window_ms: u32, rate: TickRate) -> bool {
        let window = u64::from(crate::ticks::ticks_for_ms(window_ms, rate));
        at.is_some_and(|at| now.0 > at.0 && now.0 - at.0 <= window)
    }
}

/// Keeps the [`Feedback`] of the input-controlled entities from the tick's [`Damage`] and
/// [`Kill`] events: hits and kills they dealt, hits they took. Runs in `Gameplay` after every
/// system that deals damage (ADR-0178).
pub fn feedback(world: &mut World) {
    let tick = world.resource::<SimTime>().tick;
    let damage: Vec<(Entity, Entity, Option<String>)> = world
        .events::<Damage>()
        .iter()
        .map(|damage| (damage.by, damage.target, damage.part.clone()))
        .collect();
    let kills: Vec<(Entity, Option<String>)> = world
        .events::<Kill>()
        .iter()
        .map(|kill| (kill.by, kill.part.clone()))
        .collect();
    for (by, target, part) in damage {
        if world.contains::<InputControlled>(by) {
            let feedback = ensure(world, by);
            feedback.hit = Some(tick);
            feedback.hit_part = part;
        }
        if world.contains::<InputControlled>(target) {
            ensure(world, target).hurt = Some(tick);
        }
    }
    for (by, part) in kills {
        if world.contains::<InputControlled>(by) {
            let feedback = ensure(world, by);
            feedback.kill = Some(tick);
            feedback.kill_part = part;
        }
    }
}

/// The feedback of `entity`, added if it has none.
fn ensure(world: &mut World, entity: Entity) -> &mut Feedback {
    if !world.contains::<Feedback>(entity) {
        world
            .insert(entity, Feedback::default())
            .expect("the entity is alive (it is in this tick's events) and Feedback is registered");
    }
    world.get_mut::<Feedback>(entity).expect("just inserted")
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, Tick, TickRate};
    use ferro_ecs::World;
    use ferro_input::InputControlled;

    use super::{Feedback, feedback};
    use crate::components::Health;
    use crate::damage::{Damage, Kill, hurt};

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        world.register::<Feedback>().expect("register");
        world.register::<Health>().expect("register");
        world.register_event::<Damage>().expect("register");
        world.register_event::<Kill>().expect("register");
        world
    }

    #[test]
    fn hits_kills_and_hits_taken_are_kept_on_the_player() {
        let mut world = world();
        let player = world
            .spawn((InputControlled {}, Health::new(100)))
            .expect("player");
        let bot = world.spawn(Health::new(150)).expect("bot");
        world.resource_mut::<SimTime>().tick = Tick(40);
        hurt(&mut world, player, bot, Some("body".into()), 40, Tick(40));
        hurt(&mut world, bot, player, None, 30, Tick(40));
        feedback(&mut world);
        let kept = world.get::<Feedback>(player).expect("added").clone();
        assert_eq!(kept.hit, Some(Tick(40)));
        assert_eq!(kept.hit_part.as_deref(), Some("body"));
        assert_eq!((kept.kill, kept.hurt), (None, Some(Tick(40))));
        assert!(world.get::<Feedback>(bot).is_none(), "bots keep none");

        world.clear_events();
        world.resource_mut::<SimTime>().tick = Tick(52);
        hurt(&mut world, player, bot, Some("head".into()), 160, Tick(52));
        feedback(&mut world);
        let kept = world.get::<Feedback>(player).expect("kept").clone();
        assert_eq!((kept.hit, kept.kill), (Some(Tick(52)), Some(Tick(52))));
        assert_eq!(kept.kill_part.as_deref(), Some("head"));
        assert_eq!(kept.hurt, Some(Tick(40)), "no new hit taken");
    }

    #[test]
    fn feedback_lasts_from_the_end_of_its_tick() {
        // 250 ms at 128 Hz: 32 ticks.
        let at = Some(Tick(100));
        assert!(
            !Feedback::recent(at, Tick(100), 250, TickRate::DEFAULT),
            "during its own tick"
        );
        assert!(Feedback::recent(at, Tick(101), 250, TickRate::DEFAULT));
        assert!(Feedback::recent(at, Tick(132), 250, TickRate::DEFAULT));
        assert!(!Feedback::recent(at, Tick(133), 250, TickRate::DEFAULT));
        assert!(!Feedback::recent(None, Tick(101), 250, TickRate::DEFAULT));
    }
}
