//! The trainer's sounds (ADR-0179): requests to play them for the events of the tick, inside the
//! simulation, so that they are lines of `events.jsonl` (ADR-0063). The gunshot of the player's
//! shots belongs to the effects of the engine's `Shot` (not here).
//!
//! | Event | Sound | Where |
//! |-------|-------|-------|
//! | the player's [`Damage`] on a bot | [`HIT`], or [`HEADSHOT`] on the head | 2D |
//! | the player's [`Kill`] | [`KILL`] | 2D |
//! | [`ReloadStarted`] | [`RELOAD`] | 2D |
//! | [`BotShot`] | [`BOT_SHOT`] | 3D, at the bot |
//! | [`RoundStarted`] | [`ROUND_START`] | 2D |
//! | [`RoundEnded`] | [`ROUND_END`] | 2D |

use ferro_audio::PlaySound;
use ferro_ecs::World;
use ferro_input::InputControlled;

use crate::bot::BotShot;
use crate::damage::{Damage, Kill};
use crate::session::{RoundEnded, RoundStarted};
use crate::stats::HEAD;
use crate::weapon::ReloadStarted;

/// Name of the [`sounds`] system.
pub const SOUNDS: &str = "trainer_sounds";

/// A hit of the player on a bot's body or legs.
pub const HIT: &str = "sounds/hit.ron";
/// A hit of the player on a bot's head.
pub const HEADSHOT: &str = "sounds/headshot.ron";
/// The player killed a bot.
pub const KILL: &str = "sounds/kill.ron";
/// The player's weapon starts reloading.
pub const RELOAD: &str = "sounds/reload.ron";
/// A bot fires, heard from where it stands.
pub const BOT_SHOT: &str = "sounds/bot_shot.ron";
/// A round starts.
pub const ROUND_START: &str = "sounds/round_start.ron";
/// A round ends.
pub const ROUND_END: &str = "sounds/round_end.ron";

/// Every sound of the trainer, in the order of the table above.
pub const ALL: [&str; 7] = [
    HIT,
    HEADSHOT,
    KILL,
    RELOAD,
    BOT_SHOT,
    ROUND_START,
    ROUND_END,
];

/// Asks for the sounds of the tick's events, in the order of the table of the module and, for
/// each kind, of the events: the last trainer system of `Gameplay`, after every system that
/// sends them (ADR-0179). The player's sounds have the player as emitter (its variations), the
/// bot's shot the bot (heard from it).
///
/// # Panics
///
/// If the events are not registered (the trainer's setup registers them).
pub fn sounds(world: &mut World) {
    let mut requests = Vec::new();
    for damage in world.events::<Damage>().iter() {
        if world.contains::<InputControlled>(damage.by)
            && !world.contains::<InputControlled>(damage.target)
        {
            let sound = if damage.part.as_deref() == Some(HEAD) {
                HEADSHOT
            } else {
                HIT
            };
            requests.push(PlaySound::new(sound).with_emitter(damage.by));
        }
    }
    for kill in world.events::<Kill>().iter() {
        if world.contains::<InputControlled>(kill.by) {
            requests.push(PlaySound::new(KILL).with_emitter(kill.by));
        }
    }
    for reload in world.events::<ReloadStarted>().iter() {
        requests.push(PlaySound::new(RELOAD).with_emitter(reload.by));
    }
    for shot in world.events::<BotShot>().iter() {
        requests.push(PlaySound::new(BOT_SHOT).with_emitter(shot.by));
    }
    if !world.events::<RoundStarted>().is_empty() {
        requests.push(PlaySound::new(ROUND_START));
    }
    if !world.events::<RoundEnded>().is_empty() {
        requests.push(PlaySound::new(ROUND_END));
    }
    for request in requests {
        world.send_event(request);
    }
}

#[cfg(test)]
mod tests {
    use ferro_audio::PlaySound;
    use ferro_core::{SimTime, Tick, TickRate};
    use ferro_ecs::{Entity, World};
    use ferro_input::InputControlled;

    use super::{BOT_SHOT, HEADSHOT, HIT, KILL, RELOAD, ROUND_END, ROUND_START, sounds};
    use crate::bot::BotShot;
    use crate::components::{Health, Peek};
    use crate::damage::{Damage, Kill, hurt};
    use crate::session::{RoundEnded, RoundOutcome, RoundStarted};
    use crate::stats::RoundStats;
    use crate::weapon::ReloadStarted;

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        world.register::<Health>().expect("register");
        world.register_event::<Damage>().expect("register");
        world.register_event::<Kill>().expect("register");
        world.register_event::<ReloadStarted>().expect("register");
        world.register_event::<BotShot>().expect("register");
        world.register_event::<RoundStarted>().expect("register");
        world.register_event::<RoundEnded>().expect("register");
        world.register_event::<PlaySound>().expect("register");
        world
    }

    fn requested(world: &World) -> Vec<(String, Option<Entity>)> {
        world
            .events::<PlaySound>()
            .iter()
            .map(|request| (request.sound.clone(), request.emitter))
            .collect()
    }

    #[test]
    fn every_event_of_the_tick_asks_for_its_sound() {
        let mut world = world();
        let player = world
            .spawn((InputControlled {}, Health::new(100)))
            .expect("player");
        let bot = world.spawn(Health::new(150)).expect("bot");
        let weapon = world.spawn(()).expect("weapon");
        world.send_event(RoundStarted {
            angle: bot,
            bot,
            round: 1,
            peek: Peek::Wide,
            reaction_ms: 250,
            tick: Tick(0),
        });
        world.send_event(ReloadStarted {
            by: player,
            weapon,
            tick: Tick(0),
            until: Tick(320),
        });
        hurt(&mut world, player, bot, Some("body".into()), 40, Tick(0));
        hurt(&mut world, player, bot, Some("head".into()), 160, Tick(0));
        world.send_event(BotShot {
            by: bot,
            target: player,
            hit: true,
            tick: Tick(0),
        });
        hurt(&mut world, bot, player, None, 30, Tick(0));
        world.send_event(RoundEnded {
            angle: bot,
            round: 1,
            outcome: RoundOutcome::Kill,
            peek: Peek::Wide,
            started: Tick(0),
            ended: Tick(0),
            ticks: 1,
            stats: RoundStats::default(),
        });
        sounds(&mut world);
        assert_eq!(
            requested(&world),
            [
                (HIT.to_owned(), Some(player)),
                (HEADSHOT.to_owned(), Some(player)),
                (KILL.to_owned(), Some(player)),
                (RELOAD.to_owned(), Some(player)),
                (BOT_SHOT.to_owned(), Some(bot)),
                (ROUND_START.to_owned(), None),
                (ROUND_END.to_owned(), None),
            ],
            "the bot's hit on the player has no hit sound of its own: its shot is heard"
        );
    }

    #[test]
    fn a_quiet_tick_asks_for_nothing() {
        let mut world = world();
        sounds(&mut world);
        assert!(requested(&world).is_empty());
    }
}
