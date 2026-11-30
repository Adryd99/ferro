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
//!   the session's entity ([`session`], [`round_end`], [`round_start`], ADR-0172);
//! - the statistics of every round and of the session ([`stats`], [`SessionStats`]), the
//!   values the HUD binds ([`hud::values`]) and the JSON summary of a session
//!   ([`SessionSummary`]) (ADR-0173);
//! - the player's settings, read outside the simulation ([`settings::load`], ADR-0174);
//! - the game in a window (ADR-0176, ADR-0178): the hooks of [`play`] (the settings file as the
//!   base of the player's, the HUD values, the session's end and its JSON summary in
//!   `sessions/` of the run's output folder, the start menu's preset), the player's hit and kill
//!   [`Feedback`] for the HUD, the screens of `content/ui/` (HUD, start, pause, settings,
//!   results);
//! - the sounds of hits, kills, reloads, the bots' shots and the rounds, asked for inside the
//!   simulation ([`sounds`], ADR-0179);
//! - dead bots that fall over and lose their hitboxes until the next round, and dead players
//!   who stand still until then ([`Fallen`], [`fall`], [`dead_player`], ADR-0180).
//!
//! `content/` holds the training map (`scenes/trainer_map.ron`, built from the modular pieces
//! of `prefabs/blockout/`), the drills of one angle each (`scenes/drills/`), the first range
//! (`scenes/range_a.ron`, the scene of design §5), the course of the FPS controller
//! (`scenes/fps_course.ron`), the player and bot prefabs, the rifle (`weapons/`), the difficulty
//! presets (`difficulty/`), the sessions (`sessions/`), the player's settings (`settings.ron`),
//! the materials, the controls (`input/bindings.ron`), the session of M6 (`recordings/`) and
//! the scenarios (`scenarios/`). Broken examples for tests live under `tests/data`, never in
//! `content/`.
//!
//! The order of the trainer's systems, after the engine's of each phase:
//!
//! | Phase | Systems |
//! |-------|---------|
//! | `PreUpdate` | [`SESSION`], [`TRIGGER`], [`DEAD_PLAYER`] |
//! | `Gameplay` | [`DAMAGE`], [`BOT_PEEK`], [`BOT_SIGHT`], [`BOT_FIRE`], [`STATS`], [`ROUND_END`], [`FALL`], [`FEEDBACK`], [`SOUNDS`] |
//! | `Physics` | [`ROUND_START`] |

mod angle;
mod bot;
mod components;
mod damage;
mod death;
mod difficulty;
mod feedback;
pub mod hud;
#[cfg(test)]
mod logs;
mod peek;
pub mod play;
mod prefab_file;
mod problem;
mod session;
pub mod settings;
pub mod sounds;
mod stats;
mod summary;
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
pub use death::{
    DEAD_PLAYER, FALL, FALL_MS, FALL_PIVOT_M, Fallen, dead_player, fall, fall_direction, stand_up,
};
pub use difficulty::{Difficulty, PeekWeights, draw_ms};
pub use feedback::{FEEDBACK, Feedback, HIT_MARKER_MS, HURT_FLASH_MS, KILL_BANNER_MS, feedback};
pub use peek::{BOT_PEEK, bot_peek, step_program};
pub use problem::Problem;
pub use session::{
    AngleOrder, ROUND_END, ROUND_START, RoundEnded, RoundOutcome, RoundResult, RoundStarted,
    SESSION, SessionEnded, SessionLength, SessionPhase, SessionPlan, SessionState, round_end,
    round_start, session,
};
pub use settings::{FovSetting, Settings};
pub use sounds::{SOUNDS, sounds};
pub use stats::{
    FirstShot, HEAD, RoundStats, STATS, SessionStats, StatsSummary, angle_deg, elapsed_ms,
    head_in_sight, in_frustum, stats,
};
pub use summary::{RoundSummary, SessionSummary, SummaryError};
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

/// Registers the trainer's components and events, adds its systems in their order and its
/// hooks for the runners ([`play::hooks`], ADR-0176). `Settings` is registered for the schema of
/// the settings file only: no scene instances it (ADR-0174).
pub fn setup(builder: &mut AppBuilder) {
    *builder.hooks_mut() = play::hooks();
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
        .register::<SessionStats>()
        .register::<Feedback>()
        .register::<Fallen>()
        .register::<Settings>()
        .register_event::<Damage>()
        .register_event::<Kill>()
        .register_event::<ReloadStarted>()
        .register_event::<BotShot>()
        .register_event::<RoundStarted>()
        .register_event::<RoundEnded>()
        .register_event::<SessionEnded>()
        .add_system(Phase::PreUpdate, SESSION, session)
        .add_system(Phase::PreUpdate, TRIGGER, trigger)
        .add_system(Phase::PreUpdate, DEAD_PLAYER, dead_player)
        .add_system(Phase::Gameplay, DAMAGE, damage)
        .add_system(Phase::Gameplay, BOT_PEEK, bot_peek)
        .add_system(Phase::Gameplay, BOT_SIGHT, bot_sight)
        .add_system(Phase::Gameplay, BOT_FIRE, bot_fire)
        .add_system(Phase::Gameplay, STATS, stats)
        .add_system(Phase::Gameplay, ROUND_END, round_end)
        .add_system(Phase::Gameplay, FALL, fall)
        .add_system(Phase::Gameplay, FEEDBACK, feedback)
        .add_system(Phase::Gameplay, SOUNDS, sounds)
        .add_system(Phase::Physics, ROUND_START, round_start);
}
