//! Neon Gauntlet: a stylized neon arena FPS demo built on Ferro.
//!
//! Showcases Ferro's Forward+ clustered local lighting, baked SH L2 light probes, emissive
//! materials with bloom, GPU compute particles, decals, Rapier 3D physics (arena FPS movement,
//! emerald jump pads, cyber-dash, dynamic explosive barrels with chain reactions), 3D spatial
//! audio, HUD/menus in RON and deterministic wave-gauntlet gameplay.
//!
//! ## System schedule (after engine systems of each phase)
//!
//! | Phase | Systems |
//! |-------|---------|
//! | `PreUpdate` | [`ARENA_INIT`], [`TRIGGER`], [`DEAD_PLAYER`] |
//! | `Gameplay` | [`DAMAGE`], [`BARREL_BLAST`], [`JUMP_PADS`], [`DASH`], [`PICKUPS`], [`SPIN_PROPS`], [`ENEMY_AI`], [`ARENA_FLOW`], [`FEEDBACK`], [`SOUNDS`] |

pub mod ai;
pub mod arena;
pub mod combat;
pub mod components;
pub mod feedback;
pub mod hud;
pub mod movement;
pub mod play;
pub mod settings;
pub mod sounds;
pub mod summary;
pub mod ticks;
pub mod weapon;

use ferro_app::{AppBuilder, Game, Phase};

pub use ai::{ENEMY_AI, enemy_ai, has_line_of_sight};
pub use arena::{
    ARENA_FLOW, ARENA_INIT, ArenaConfig, ArenaEnded, ArenaMode, ArenaPhase, ArenaState,
    COMBO_WINDOW_MS, DifficultyPreset, MAX_COMBO, WaveCleared, WaveStarted, arena_flow, arena_init,
};
pub use combat::{
    BARREL_BLAST, BarrelExploded, CRIT_PART, DAMAGE, DEAD_PLAYER, Damage, EnemyShot, Kill,
    barrel_blast, damage, dead_player, hurt, reset_barrels,
};
pub use components::{
    DashAbility, Enemy, EnemyKind, EnemyState, ExplosiveBarrel, Health, HealthPickup, JumpPad,
    SpinProp,
};
pub use feedback::{FEEDBACK, Feedback, feedback};
pub use movement::{
    DASH, DashUsed, JUMP_PADS, JumpPadTriggered, PICKUPS, PickupCollected, SPIN_PROPS, STOWED_Y,
    dash, jump_pads, pickups, spin_props,
};
pub use settings::Settings;
pub use sounds::{SOUNDS, sounds};
pub use summary::RunSummary;
pub use weapon::{PulseWeapon, RELOAD, ReloadStarted, TRIGGER, WeaponState, refill, trigger};

/// The Neon Gauntlet game linked into the `ferro` CLI.
pub const GAME: Game = Game {
    name: "neon_gauntlet",
    description: "Neon Gauntlet: stylized neon arena FPS showcase",
    content_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/content"),
    setup,
};

/// Registers all Neon Gauntlet components, events, systems and window runner hooks.
pub fn setup(builder: &mut AppBuilder) {
    *builder.hooks_mut() = play::hooks();
    builder
        .register::<Health>()
        .register::<Enemy>()
        .register::<EnemyState>()
        .register::<ExplosiveBarrel>()
        .register::<JumpPad>()
        .register::<HealthPickup>()
        .register::<DashAbility>()
        .register::<SpinProp>()
        .register::<PulseWeapon>()
        .register::<WeaponState>()
        .register::<ArenaConfig>()
        .register::<ArenaState>()
        .register::<Feedback>()
        .register::<Settings>()
        .register_event::<ReloadStarted>()
        .register_event::<Damage>()
        .register_event::<Kill>()
        .register_event::<BarrelExploded>()
        .register_event::<EnemyShot>()
        .register_event::<JumpPadTriggered>()
        .register_event::<DashUsed>()
        .register_event::<PickupCollected>()
        .register_event::<WaveStarted>()
        .register_event::<WaveCleared>()
        .register_event::<ArenaEnded>()
        .add_system(Phase::PreUpdate, ARENA_INIT, arena_init)
        .add_system(Phase::PreUpdate, TRIGGER, trigger)
        .add_system(Phase::PreUpdate, DEAD_PLAYER, dead_player)
        .add_system(Phase::Gameplay, DAMAGE, damage)
        .add_system(Phase::Gameplay, BARREL_BLAST, barrel_blast)
        .add_system(Phase::Gameplay, JUMP_PADS, jump_pads)
        .add_system(Phase::Gameplay, DASH, dash)
        .add_system(Phase::Gameplay, PICKUPS, pickups)
        .add_system(Phase::Gameplay, SPIN_PROPS, spin_props)
        .add_system(Phase::Gameplay, ENEMY_AI, enemy_ai)
        .add_system(Phase::Gameplay, ARENA_FLOW, arena_flow)
        .add_system(Phase::Gameplay, FEEDBACK, feedback)
        .add_system(Phase::Gameplay, SOUNDS, sounds);
}
