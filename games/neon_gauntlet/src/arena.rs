//! Escalating wave gauntlet orchestration: wave activation, combo multiplier, scoring,
//! inter-wave recovery, difficulty scaling and run completion (Victory / Defeat).

use ferro_app::gameplay::{PoseHistory, Shot};
use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Component, Entity, Event, With, Without, World};
use ferro_input::InputControlled;
use ferro_physics::Hitboxes;
use ferro_scene::Highlight;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ai::set_child_spot_lights;
use crate::combat::{CRIT_PART, Kill, reset_barrels};
use crate::components::{Enemy, EnemyKind, EnemyState, Health};
use crate::movement::{STOWED_Y, set_child_point_lights};
use crate::ticks::{after, ticks_for_ms};
use crate::weapon::refill;

/// Name of the [`arena_init`] system (`PreUpdate`).
pub const ARENA_INIT: &str = "neon_arena_init";

/// Name of the [`arena_flow`] system (`Gameplay`).
pub const ARENA_FLOW: &str = "neon_arena_flow";

/// Combo decay window in milliseconds (4.5 seconds between kills keeps combo alive).
pub const COMBO_WINDOW_MS: u32 = 4500;

/// Maximum combo multiplier.
pub const MAX_COMBO: u32 = 5;

/// Play mode chosen in the start menu or scene config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum ArenaMode {
    /// Full 5-wave neon gauntlet.
    #[default]
    Standard,
    /// Fast 3-wave blitz run.
    Blitz,
    /// Endless survival loop (waves cycle with escalating stats).
    Endless,
}

/// Difficulty scaling preset selectable from the start menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum DifficultyPreset {
    /// Forgiving enemy damage and accuracy.
    Cadet,
    /// Balanced neon arena pacing.
    #[default]
    Veteran,
    /// Fast, deadly overdrive challenge.
    Overdrive,
}

impl DifficultyPreset {
    /// Enemy damage multiplier.
    pub const fn damage_scale(self) -> f32 {
        match self {
            Self::Cadet => 0.7,
            Self::Veteran => 1.0,
            Self::Overdrive => 1.4,
        }
    }

    /// Enemy accuracy multiplier.
    pub const fn accuracy_scale(self) -> f32 {
        match self {
            Self::Cadet => 0.72,
            Self::Veteran => 1.0,
            Self::Overdrive => 1.28,
        }
    }

    /// Enemy fire interval multiplier (lower = faster fire).
    pub const fn fire_interval_scale(self) -> f32 {
        match self {
            Self::Cadet => 1.25,
            Self::Veteran => 1.0,
            Self::Overdrive => 0.78,
        }
    }

    /// Score multiplier awarded for difficulty.
    pub const fn score_scale(self) -> f32 {
        match self {
            Self::Cadet => 0.8,
            Self::Veteran => 1.0,
            Self::Overdrive => 1.5,
        }
    }
}

/// Configuration component placed on the `"arena"` entity in a scene.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArenaConfig {
    /// Mode: Standard (5 waves), Blitz (3 waves) or Endless.
    #[serde(default)]
    pub mode: ArenaMode,
    /// Difficulty scaling preset.
    #[serde(default)]
    pub difficulty: DifficultyPreset,
    /// Number of waves to win in Standard/Blitz mode.
    #[serde(default = "default_total_waves")]
    pub total_waves: u32,
    /// Countdown delay before wave 1 begins, in milliseconds.
    #[serde(default = "default_countdown_ms")]
    pub countdown_ms: u32,
    /// Breather pause between waves, in milliseconds.
    #[serde(default = "default_intermission_ms")]
    pub intermission_ms: u32,
    /// Health restored to the player upon clearing a wave.
    #[serde(default = "default_wave_heal")]
    pub wave_clear_heal: u32,
}

const fn default_total_waves() -> u32 {
    5
}

const fn default_countdown_ms() -> u32 {
    1200
}

const fn default_intermission_ms() -> u32 {
    2400
}

const fn default_wave_heal() -> u32 {
    30
}

impl Default for ArenaConfig {
    fn default() -> Self {
        Self {
            mode: ArenaMode::Standard,
            difficulty: DifficultyPreset::Veteran,
            total_waves: default_total_waves(),
            countdown_ms: default_countdown_ms(),
            intermission_ms: default_intermission_ms(),
            wave_clear_heal: default_wave_heal(),
        }
    }
}

/// Lifecycle phase of the arena run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ArenaPhase {
    /// Brief pre-wave countdown at the start of the run.
    Countdown,
    /// Active combat wave.
    Fighting,
    /// Breather between cleared wave and next wave.
    WaveClear,
    /// All waves cleared — player won!
    Victory,
    /// Player eliminated.
    Defeat,
}

/// Simulated state of the active arena run, attached to the `"arena"` entity.
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArenaState {
    /// Current lifecycle phase.
    pub phase: ArenaPhase,
    /// Current 1-based wave number (0 during initial countdown).
    pub wave: u32,
    /// Total waves required to win (`0` in Endless mode).
    pub total_waves: u32,
    /// Active enemies remaining in the current wave.
    pub enemies_remaining: u32,
    /// Total enemies spawned in the current wave.
    pub enemies_in_wave: u32,
    /// Cumulative run score.
    pub score: u32,
    /// Active kill combo multiplier (`1..=5`).
    pub combo: u32,
    /// Highest combo achieved during this run.
    pub max_combo: u32,
    /// Tick after which the combo resets to 1.
    pub combo_until: Tick,
    /// Total enemies destroyed.
    pub kills: u32,
    /// Critical weak-point kills.
    pub crits: u32,
    /// Enemies destroyed by explosive barrel blasts.
    pub barrel_kills: u32,
    /// Total shots fired by the player.
    pub shots_fired: u32,
    /// Shots that struck any hitbox.
    pub shots_hit: u32,
    /// Deadline tick of the current countdown or wave-clear pause.
    pub phase_until: Tick,
    /// Tick when wave 1 started.
    pub started_tick: Tick,
    /// Tick when the run finished (Victory or Defeat).
    #[serde(default)]
    pub finished_tick: Option<Tick>,
}

/// Emitted when a wave activates.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaveStarted {
    /// Arena entity.
    #[event(entity)]
    pub arena: Entity,
    /// 1-based wave number.
    pub wave: u32,
    /// Number of enemies activated.
    pub enemies: u32,
    /// Tick of wave start.
    pub tick: Tick,
}

/// Emitted when the last enemy of a wave is destroyed.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaveCleared {
    /// Arena entity.
    #[event(entity)]
    pub arena: Entity,
    /// Wave just cleared.
    pub wave: u32,
    /// Bonus points awarded for clearing the wave.
    pub bonus: u32,
    /// Tick of wave clear.
    pub tick: Tick,
}

/// Emitted once when the run ends in Victory or Defeat (opens `ui/results.ron`).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArenaEnded {
    /// Arena entity.
    #[event(entity)]
    pub arena: Entity,
    /// `true` on Victory, `false` on Defeat.
    pub victory: bool,
    /// Highest wave reached.
    pub wave: u32,
    /// Final score.
    pub score: u32,
    /// Tick the run ended.
    pub tick: Tick,
}

/// `neon_arena_init` (`PreUpdate`): initializes `Health`, stows all enemies cleanly before wave
/// 1 starts (so wave transitions are uniform and deterministic), and creates `ArenaState` on any
/// `ArenaConfig` entity.
pub fn arena_init(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;

    // Ensure every Health component has current initialized from max.
    for (_, health) in &mut world.query::<&mut Health>() {
        health.ensure_initialized();
    }

    // Initialize EnemyState on every new Enemy and stow it until its wave activates.
    let new_enemies: Vec<(Entity, Enemy)> = world
        .query_filtered::<&Enemy, Without<EnemyState>>()
        .iter()
        .map(|(entity, cfg)| (entity, cfg.clone()))
        .collect();
    for (entity, cfg) in new_enemies {
        let mut home = cfg.home;
        if home == [0.0, 0.0, 0.0] {
            let pos = world
                .get::<Transform>(entity)
                .map(|t| t.translation.to_array());
            if let Some(pos) = pos {
                home = pos;
                if let Some(stored_cfg) = world.get_mut::<Enemy>(entity) {
                    stored_cfg.home = home;
                }
            }
        }
        let hitboxes = world.remove::<Hitboxes>(entity);
        let highlight = world.remove::<Highlight>(entity);
        world.remove::<PoseHistory>(entity);
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            transform.translation = Vec3::new(home[0], STOWED_Y, home[2]);
        }
        set_child_point_lights(world, entity, 0.0);
        set_child_spot_lights(world, entity, 0.0);
        let _ = world.insert(
            entity,
            EnemyState {
                active: false,
                defeated: false,
                next_fire: now,
                activated_at: now,
                died_at: None,
                death_pos: home,
                saved_hitboxes: hitboxes,
                saved_highlight: highlight,
            },
        );
    }

    // Initialize ArenaState on any new ArenaConfig.
    let new_arenas: Vec<(Entity, ArenaConfig)> = world
        .query_filtered::<&ArenaConfig, Without<ArenaState>>()
        .iter()
        .map(|(entity, cfg)| (entity, cfg.clone()))
        .collect();
    for (entity, cfg) in new_arenas {
        let total_waves = match cfg.mode {
            ArenaMode::Standard => cfg.total_waves.max(1),
            ArenaMode::Blitz => 3,
            ArenaMode::Endless => 0,
        };
        let delay = ticks_for_ms(cfg.countdown_ms, time.rate);
        let _ = world.insert(
            entity,
            ArenaState {
                phase: ArenaPhase::Countdown,
                wave: 0,
                total_waves,
                enemies_remaining: 0,
                enemies_in_wave: 0,
                score: 0,
                combo: 1,
                max_combo: 1,
                combo_until: now,
                kills: 0,
                crits: 0,
                barrel_kills: 0,
                shots_fired: 0,
                shots_hit: 0,
                phase_until: after(now, delay),
                started_tick: now,
                finished_tick: None,
            },
        );
    }
}

/// `neon_arena_flow` (`Gameplay`, after `neon_enemy_ai`): updates shot/kill/combo statistics,
/// checks player survival, clears waves, activates the next wave, and ends the run.
pub fn arena_flow(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let combo_window = ticks_for_ms(COMBO_WINDOW_MS, time.rate);

    let arenas: Vec<(Entity, ArenaConfig, ArenaState)> = world
        .query::<(&ArenaConfig, &ArenaState)>()
        .iter()
        .map(|(entity, (cfg, state))| (entity, cfg.clone(), state.clone()))
        .collect();

    for (arena_entity, cfg, mut state) in arenas {
        if matches!(state.phase, ArenaPhase::Victory | ArenaPhase::Defeat) {
            continue;
        }

        // Count player shots and hits this tick.
        if world.contains_event::<Shot>() {
            for shot in world.events::<Shot>().iter() {
                if world.contains::<InputControlled>(shot.by) {
                    state.shots_fired += 1;
                    if shot.entity.is_some() {
                        state.shots_hit += 1;
                    }
                }
            }
        }

        // Decay combo if window expired.
        if state.combo > 1 && now > state.combo_until {
            state.combo = 1;
        }

        // Score enemy kills from this tick.
        if world.contains_event::<Kill>() {
            let kills: Vec<Kill> = world.events::<Kill>().to_vec();
            for kill in kills {
                let Some(enemy_cfg) = world.get::<Enemy>(kill.target).map(|e| e.clone()) else {
                    continue;
                };
                state.kills += 1;
                if now <= state.combo_until && state.kills > 1 {
                    state.combo = (state.combo + 1).min(MAX_COMBO);
                } else {
                    state.combo = 1;
                }
                state.max_combo = state.max_combo.max(state.combo);
                state.combo_until = after(now, combo_window);

                let is_crit = kill.part.as_deref() == Some(CRIT_PART);
                if is_crit {
                    state.crits += 1;
                }
                if kill.from_blast {
                    state.barrel_kills += 1;
                }
                let base = f32::from(enemy_cfg.score_value as u16) * cfg.difficulty.score_scale();
                let crit_bonus = if is_crit { 1.5 } else { 1.0 };
                let blast_bonus = if kill.from_blast { 100 } else { 0 };
                let gained = (base * crit_bonus * state.combo as f32).round() as u32 + blast_bonus;
                state.score = state.score.saturating_add(gained);
            }
        }

        // Check player defeat.
        let player_dead = world
            .query_filtered::<&Health, With<InputControlled>>()
            .iter()
            .any(|(_, health)| !health.is_alive());
        if player_dead {
            state.phase = ArenaPhase::Defeat;
            state.finished_tick = Some(now);
            let final_wave = state.wave.max(1);
            let final_score = state.score;
            if let Some(stored) = world.get_mut::<ArenaState>(arena_entity) {
                *stored = state;
            }
            world.send_event(ArenaEnded {
                arena: arena_entity,
                victory: false,
                wave: final_wave,
                score: final_score,
                tick: now,
            });
            continue;
        }

        // Advance arena phase machine.
        match state.phase {
            ArenaPhase::Countdown | ArenaPhase::WaveClear => {
                if now >= state.phase_until {
                    let next_wave = state.wave + 1;
                    let spawned = activate_wave(world, next_wave, cfg.difficulty, now, time.rate);
                    reset_barrels(world);
                    if next_wave == 1 {
                        state.started_tick = now;
                    }
                    state.wave = next_wave;
                    state.enemies_in_wave = spawned;
                    state.enemies_remaining = spawned;
                    state.phase = ArenaPhase::Fighting;
                    if let Some(stored) = world.get_mut::<ArenaState>(arena_entity) {
                        *stored = state;
                    }
                    world.send_event(WaveStarted {
                        arena: arena_entity,
                        wave: next_wave,
                        enemies: spawned,
                        tick: now,
                    });
                    continue;
                }
            }
            ArenaPhase::Fighting => {
                let remaining = world
                    .query::<&EnemyState>()
                    .iter()
                    .filter(|(_, es)| es.active && !es.defeated)
                    .count() as u32;
                state.enemies_remaining = remaining;
                if remaining == 0 && state.enemies_in_wave > 0 {
                    let wave_bonus = (250 * state.wave) as f32 * cfg.difficulty.score_scale();
                    let bonus = wave_bonus.round() as u32;
                    state.score = state.score.saturating_add(bonus);

                    // Heal player and refill magazine on wave clear.
                    let players: Vec<Entity> = world
                        .query_filtered::<&Health, With<InputControlled>>()
                        .entities();
                    for player in players {
                        if let Some(health) = world.get_mut::<Health>(player) {
                            health.heal(cfg.wave_clear_heal);
                        }
                        refill(world, player, now);
                    }

                    world.send_event(WaveCleared {
                        arena: arena_entity,
                        wave: state.wave,
                        bonus,
                        tick: now,
                    });

                    let won = state.total_waves > 0 && state.wave >= state.total_waves;
                    if won {
                        state.phase = ArenaPhase::Victory;
                        state.finished_tick = Some(now);
                        let final_wave = state.wave;
                        let final_score = state.score;
                        if let Some(stored) = world.get_mut::<ArenaState>(arena_entity) {
                            *stored = state;
                        }
                        world.send_event(ArenaEnded {
                            arena: arena_entity,
                            victory: true,
                            wave: final_wave,
                            score: final_score,
                            tick: now,
                        });
                        continue;
                    }
                    let pause = ticks_for_ms(cfg.intermission_ms, time.rate);
                    state.phase = ArenaPhase::WaveClear;
                    state.phase_until = after(now, pause);
                }
            }
            ArenaPhase::Victory | ArenaPhase::Defeat => {}
        }

        if let Some(stored) = world.get_mut::<ArenaState>(arena_entity) {
            *stored = state;
        }
    }
}

/// Activates all enemies assigned to `wave` (in Endless mode, cycles authored waves cleanly).
fn activate_wave(
    world: &mut World,
    wave: u32,
    _difficulty: DifficultyPreset,
    now: Tick,
    rate: ferro_core::TickRate,
) -> u32 {
    let max_authored_wave = world
        .query::<&Enemy>()
        .iter()
        .map(|(_, cfg)| cfg.wave)
        .max()
        .unwrap_or(1)
        .max(1);
    let template_wave = ((wave - 1) % max_authored_wave) + 1;

    let candidates: Vec<(Entity, Enemy, EnemyState)> = world
        .query::<(&Enemy, &EnemyState)>()
        .iter()
        .filter(|(_, (cfg, _))| cfg.wave == template_wave)
        .map(|(entity, (cfg, state))| (entity, cfg.clone(), state.clone()))
        .collect();

    let mut count = 0_u32;
    for (idx, (entity, cfg, mut state)) in candidates.into_iter().enumerate() {
        if let Some(health) = world.get_mut::<Health>(entity) {
            health.refill();
        }
        let pos = Vec3::new(
            cfg.home[0],
            if cfg.kind == EnemyKind::Striker {
                cfg.hover_height
            } else {
                cfg.home[1]
            },
            cfg.home[2],
        );
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            *transform = Transform::from_translation(pos);
        }
        if let Some(hitboxes) = state.saved_hitboxes.take() {
            let _ = world.insert(entity, hitboxes);
        }
        if let Some(highlight) = state.saved_highlight.take() {
            let _ = world.insert(entity, highlight);
        }
        set_child_point_lights(world, entity, cfg.light_intensity);
        if cfg.kind == EnemyKind::Bastion {
            set_child_spot_lights(world, entity, 36.0);
        }

        // Stagger initial enemy shots slightly so the wave does not fire on tick 0.
        let stagger_ms = 650 + (idx as u32 * 210);
        state.active = true;
        state.defeated = false;
        state.died_at = None;
        state.activated_at = now;
        state.next_fire = after(now, ticks_for_ms(stagger_ms, rate));
        if let Some(stored) = world.get_mut::<EnemyState>(entity) {
            *stored = state;
        }
        count += 1;
    }
    count
}
