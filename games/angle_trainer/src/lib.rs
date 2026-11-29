//! Angle trainer: the first game built on Ferro (design §12, milestone M9).
//!
//! A game is a crate that registers its components and systems and points at a content folder
//! (design §3, ADR-0097): [`GAME`] is what the CLI links. The engine gives every game physics,
//! input, audio and the sub-tick hitscan of the FPS controller (ADR-0121, ADR-0140); the
//! trainer adds its rules:
//!
//! - the player's [`Weapon`] (a weapon file instanced as the player's child `weapon`), its
//!   [`trigger`] that lets the engine fire only the shots the weapon can fire, and the
//!   [`damage`] of shots on hitboxes, with [`Damage`] and [`Kill`] events (ADR-0170);
//! - the bots: the [`Angle`]s of the map, the peek programs and the free peek ([`bot_peek`]),
//!   their line of sight, reaction and accuracy ([`bot_sight`], [`bot_fire`]) (ADR-0171);
//! - sessions of rounds from a session file with a [`Difficulty`] preset, as simulated state on
//!   the session's entity ([`session`], [`round_end`], ADR-0172).
//!
//! `content/` holds the training map (`scenes/trainer_map.ron`, built from the modular pieces
//! of `prefabs/blockout/`), the first range (`scenes/range_a.ron`, the scene of design §5), the
//! course of the FPS controller (`scenes/fps_course.ron`), the player and bot prefabs, the
//! rifle (`weapons/`), the difficulty presets (`difficulty/`), the sessions (`sessions/`), the
//! materials, the controls (`input/bindings.ron`) and the session of M6 (`recordings/`).
//! Broken examples for tests live under `tests/data`, never in `content/`.
//!
//! The order of the trainer's systems, after the engine's of each phase:
//!
//! | Phase | Systems |
//! |-------|---------|
//! | `PreUpdate` | [`SESSION`], [`TRIGGER`] |
//! | `Gameplay` | [`DAMAGE`], [`BOT_PEEK`], [`BOT_SIGHT`], [`BOT_FIRE`], [`ROUND_END`] |

mod angle;
mod bot;
mod components;
mod damage;
mod difficulty;
mod peek;
mod problem;
mod session;
mod ticks;
mod weapon;

use ferro_app::{AppBuilder, Game, Phase};

pub use angle::{
    Angle, DEFAULT_HOLD_M, DEFAULT_JIGGLE_M, DEFAULT_SHOULDER_M, DEFAULT_WIDE_M, Side,
};
pub use bot::{
    BOT_FIRE, BOT_SIGHT, BotRound, BotShot, bot_eye, bot_fire, bot_sight, clear_line, player_eye,
};
pub use components::{BotBrain, Health, Peek, PeekMotion, PeekPhase, SpawnPoint};
pub use damage::{DAMAGE, Damage, Kill, damage, hurt};
pub use difficulty::{Difficulty, PeekWeights, draw_ms};
pub use peek::{BOT_PEEK, bot_peek, step_program};
pub use problem::Problem;
pub use session::{
    AngleOrder, ROUND_END, RoundEnded, RoundOutcome, RoundResult, RoundStarted, SESSION,
    SessionEnded, SessionLength, SessionPhase, SessionPlan, SessionState, round_end, session,
};
pub use ticks::ticks_for_ms;
pub use weapon::{
    RELOAD, ReloadStarted, Reserve, TRIGGER, Weapon, WeaponState, refill, trigger, weapon_of,
};

/// The angle trainer, as the CLI and the tests use it.
pub const GAME: Game = Game {
    name: "angle_trainer",
    description: "Angle trainer: clear corners against peeking bots",
    content_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/content"),
    setup,
};

/// Registers the trainer's components and events and adds its systems in their order.
pub fn setup(builder: &mut AppBuilder) {
    builder
        .register::<Health>()
        .register::<BotBrain>()
        .register::<SpawnPoint>()
        .register::<PeekMotion>()
        .register::<Weapon>()
        .register::<WeaponState>()
        .register::<Angle>()
        .register::<BotRound>()
        .register::<Difficulty>()
        .register::<SessionPlan>()
        .register::<SessionState>()
        .register_event::<Damage>()
        .register_event::<Kill>()
        .register_event::<ReloadStarted>()
        .register_event::<BotShot>()
        .register_event::<RoundStarted>()
        .register_event::<RoundEnded>()
        .register_event::<SessionEnded>()
        .add_system(Phase::PreUpdate, SESSION, session)
        .add_system(Phase::PreUpdate, TRIGGER, trigger)
        .add_system(Phase::Gameplay, DAMAGE, damage)
        .add_system(Phase::Gameplay, BOT_PEEK, bot_peek)
        .add_system(Phase::Gameplay, BOT_SIGHT, bot_sight)
        .add_system(Phase::Gameplay, BOT_FIRE, bot_fire)
        .add_system(Phase::Gameplay, ROUND_END, round_end);
}
