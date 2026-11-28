//! Angle trainer: the first game built on Ferro (design §12, milestone M9).
//!
//! A game is a crate that registers its components and systems and points at a content folder
//! (design §3, ADR-0097): [`GAME`] is what the CLI links. In M2 the trainer has only what its
//! example content needs — [`Health`], [`BotBrain`] with its [`Peek`] kinds, [`SpawnPoint`]
//! — and a placeholder bot motion ([`bot_peek`]); `content/` holds the first range
//! (`scenes/range_a.ron`, the scene of design §5 built from primitives), its prefabs and
//! materials. Broken examples for tests live under `tests/data`, never in `content/`.

mod components;
mod peek;

use ferro_app::{AppBuilder, Game, Phase};

pub use components::{BotBrain, Health, Peek, PeekMotion, PeekPhase, SpawnPoint};
pub use peek::{BOT_PEEK, bot_peek};

/// The angle trainer, as the CLI and the tests use it.
pub const GAME: Game = Game {
    name: "angle_trainer",
    description: "Angle trainer: clear corners against peeking bots",
    content_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/content"),
    setup,
};

/// Registers the trainer's components and adds its systems.
pub fn setup(builder: &mut AppBuilder) {
    builder
        .register::<Health>()
        .register::<BotBrain>()
        .register::<SpawnPoint>()
        .register::<PeekMotion>()
        .add_system(Phase::Gameplay, BOT_PEEK, bot_peek);
}
