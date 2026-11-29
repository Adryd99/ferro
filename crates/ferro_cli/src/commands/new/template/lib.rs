//! __GAME__: a game built on Ferro, created by `ferro new`.
//!
//! A game is a crate that registers its own components, resources, events and systems and
//! points at a content folder (design §3, ADR-0097): [`GAME`] is what the `ferro` CLI links.
//! `content/` holds its scenes and the other content formats; `CLAUDE.md` describes both.

use ferro_app::{AppBuilder, Game};

/// The game, as the CLI and the tests use it.
pub const GAME: Game = Game {
    name: "__GAME__",
    description: "__GAME__: a game built on Ferro",
    content_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/content"),
    setup,
};

/// Registers the game's components, resources and events and adds its systems (none yet).
pub fn setup(_builder: &mut AppBuilder) {}
