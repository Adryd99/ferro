//! Core ECS components of Neon Gauntlet: health, enemy archetypes, explosive barrels,
//! jump pads, pickups, dash ability and animated neon props.

use ferro_core::Tick;
use ferro_ecs::Component;
use ferro_physics::Hitboxes;
use ferro_scene::Highlight;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Hit points of a player, enemy or explosive barrel.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Health {
    /// Maximum hit points.
    pub max: u32,
    /// Current hit points; defaults to `max` when omitted in RON.
    #[serde(default)]
    pub current: u32,
    /// Whether `current` was initialized from `max`.
    #[serde(default)]
    initialized: bool,
}

impl Health {
    /// Full health of `max` hit points.
    pub const fn full(max: u32) -> Self {
        Self {
            max,
            current: max,
            initialized: true,
        }
    }

    /// Initializes `current = max` once if a scene omitted `current`.
    pub fn ensure_initialized(&mut self) {
        if !self.initialized {
            if self.current == 0 {
                self.current = self.max;
            }
            self.initialized = true;
        }
    }

    /// Whether the entity still has hit points left.
    pub fn is_alive(&self) -> bool {
        if !self.initialized && self.current == 0 {
            self.max > 0
        } else {
            self.current > 0
        }
    }

    /// Takes `amount` hit points, clamping at zero, and returns what remains.
    pub fn take(&mut self, amount: u32) -> u32 {
        self.ensure_initialized();
        self.current = self.current.saturating_sub(amount);
        self.current
    }

    /// Restores up to `amount` hit points, clamped to `max`, returning actual healed HP.
    pub fn heal(&mut self, amount: u32) -> u32 {
        self.ensure_initialized();
        let before = self.current;
        self.current = self.current.saturating_add(amount).min(self.max);
        self.current.saturating_sub(before)
    }

    /// Resets hit points to `max`.
    pub fn refill(&mut self) {
        self.current = self.max;
        self.initialized = true;
    }
}

/// Archetype of a neon arena adversary.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum EnemyKind {
    /// Hovering cyber-drone that orbits and strafes in 3D space.
    Striker,
    /// Agile ground stalker that advances and weaves across lanes.
    Sentinel,
    /// Armored elevated turret that tracks the player with heavy bursts.
    Bastion,
}

/// Configuration of an arena enemy, placed in a scene or prefab.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Enemy {
    /// Behavioral archetype.
    pub kind: EnemyKind,
    /// 1-based wave number in which this enemy activates.
    #[serde(default = "default_wave")]
    pub wave: u32,
    /// Arena spawn anchor in world meters.
    #[serde(default)]
    pub home: [f32; 3],
    /// Radius of patrol/orbit around `home` in meters.
    #[serde(default = "default_patrol_radius")]
    pub patrol_radius: f32,
    /// Horizontal movement speed in m/s (0 for static turrets).
    #[serde(default = "default_move_speed")]
    pub move_speed: f32,
    /// Hover altitude for `Striker` drones in meters.
    #[serde(default = "default_hover_height")]
    pub hover_height: f32,
    /// Milliseconds between shots when the player is visible.
    #[serde(default = "default_fire_interval_ms")]
    pub fire_interval_ms: u32,
    /// Damage dealt per hit on the player.
    #[serde(default = "default_enemy_damage")]
    pub damage: u32,
    /// Probability `[0, 1]` that a fired shot hits the player.
    #[serde(default = "default_accuracy")]
    pub accuracy: f32,
    /// Base score awarded on destruction (multiplied by combo).
    #[serde(default = "default_score")]
    pub score_value: u32,
    /// Phase offset in radians so drones do not bob in lockstep.
    #[serde(default)]
    pub phase_offset: f32,
    /// Intensity restored to child lights when active.
    #[serde(default = "default_enemy_light")]
    pub light_intensity: f32,
}

const fn default_wave() -> u32 {
    1
}

const fn default_patrol_radius() -> f32 {
    3.5
}

const fn default_move_speed() -> f32 {
    3.6
}

const fn default_hover_height() -> f32 {
    2.6
}

const fn default_fire_interval_ms() -> u32 {
    1100
}

const fn default_enemy_damage() -> u32 {
    10
}

const fn default_accuracy() -> f32 {
    0.42
}

const fn default_score() -> u32 {
    100
}

const fn default_enemy_light() -> f32 {
    14.0
}

/// Simulated runtime state of an [`Enemy`], added automatically by the arena system.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnemyState {
    /// Whether this enemy is currently alive and fighting in the active wave.
    pub active: bool,
    /// Whether this enemy has been killed in the current wave.
    pub defeated: bool,
    /// Earliest tick this enemy may fire again.
    pub next_fire: Tick,
    /// Tick when this enemy was activated.
    pub activated_at: Tick,
    /// Tick when this enemy died (used to play the collapse and burst before stowing).
    #[serde(default)]
    pub died_at: Option<Tick>,
    /// World position at the moment of death.
    #[serde(default)]
    pub death_pos: [f32; 3],
    /// Stashed hitboxes while stowed or dead.
    #[serde(default)]
    pub saved_hitboxes: Option<Hitboxes>,
    /// Stashed highlight while stowed or dead.
    #[serde(default)]
    pub saved_highlight: Option<Highlight>,
}

/// An explosive neon plasma barrel with dynamic physics and chain-reaction blast.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExplosiveBarrel {
    /// Blast radius in meters.
    #[serde(default = "default_blast_radius")]
    pub blast_radius: f32,
    /// Maximum blast damage at the center (linear falloff to 35% at the rim).
    #[serde(default = "default_blast_damage")]
    pub blast_damage: u32,
    /// Home position where the barrel resets on new waves.
    #[serde(default)]
    pub home: [f32; 3],
    /// Whether this barrel has already detonated in the current wave.
    #[serde(default)]
    pub exploded: bool,
    /// Tick when the barrel detonated (drives flash decay and stowing).
    #[serde(default)]
    pub exploded_at: Option<Tick>,
    /// World position of the detonation.
    #[serde(default)]
    pub blast_pos: [f32; 3],
    /// Stashed hitboxes while detonated.
    #[serde(default)]
    pub saved_hitboxes: Option<Hitboxes>,
    /// Stashed highlight while detonated.
    #[serde(default)]
    pub saved_highlight: Option<Highlight>,
    /// Base glow intensity of its child light.
    #[serde(default = "default_barrel_light")]
    pub light_intensity: f32,
}

const fn default_blast_radius() -> f32 {
    6.5
}

const fn default_blast_damage() -> u32 {
    180
}

const fn default_barrel_light() -> f32 {
    10.0
}

/// A neon jump pad that launches the player vertically and optionally along a vector.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JumpPad {
    /// Launch velocity applied to the player's `MoveState` in m/s.
    pub boost_velocity: [f32; 3],
    /// Horizontal activation radius in meters.
    #[serde(default = "default_pad_radius")]
    pub radius: f32,
    /// Cooldown in milliseconds before this pad can launch again.
    #[serde(default = "default_pad_cooldown_ms")]
    pub cooldown_ms: u32,
    /// Next tick the pad can trigger.
    #[serde(default)]
    pub ready_at: Tick,
}

const fn default_pad_radius() -> f32 {
    1.45
}

const fn default_pad_cooldown_ms() -> u32 {
    500
}

/// A floating neon health pickup that heals the player and respawns after a delay.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HealthPickup {
    /// Hit points restored when collected.
    #[serde(default = "default_heal_amount")]
    pub heal_amount: u32,
    /// Horizontal pickup radius in meters.
    #[serde(default = "default_pickup_radius")]
    pub radius: f32,
    /// Respawn delay in milliseconds.
    #[serde(default = "default_pickup_respawn_ms")]
    pub respawn_ms: u32,
    /// Next tick the pickup is available (`Tick(0)` at start).
    #[serde(default)]
    pub available_at: Tick,
    /// Base altitude in meters when active.
    #[serde(default = "default_pickup_y")]
    pub base_y: f32,
    /// Glow intensity of its child point light when available.
    #[serde(default = "default_pickup_light")]
    pub light_intensity: f32,
}

const fn default_heal_amount() -> u32 {
    35
}

const fn default_pickup_radius() -> f32 {
    1.35
}

const fn default_pickup_respawn_ms() -> u32 {
    14_000
}

const fn default_pickup_y() -> f32 {
    1.1
}

const fn default_pickup_light() -> f32 {
    14.0
}

/// Arena dash ability on the player entity, triggered by the `Dash` button action.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DashAbility {
    /// Horizontal burst speed in m/s.
    #[serde(default = "default_dash_speed")]
    pub speed: f32,
    /// Slight upward hop in m/s so ground friction does not immediately eat the burst.
    #[serde(default = "default_dash_lift")]
    pub lift: f32,
    /// Cooldown in milliseconds.
    #[serde(default = "default_dash_cooldown_ms")]
    pub cooldown_ms: u32,
    /// Action name in `input/bindings.ron`.
    #[serde(default = "default_dash_action")]
    pub action: String,
    /// Next tick the dash can fire.
    #[serde(default)]
    pub ready_at: Tick,
    /// Tick of the most recent dash (for HUD feedback).
    #[serde(default)]
    pub last_used: Option<Tick>,
}

const fn default_dash_speed() -> f32 {
    16.5
}

const fn default_dash_lift() -> f32 {
    2.2
}

const fn default_dash_cooldown_ms() -> u32 {
    1600
}

fn default_dash_action() -> String {
    "Dash".to_owned()
}

impl Default for DashAbility {
    fn default() -> Self {
        Self {
            speed: default_dash_speed(),
            lift: default_dash_lift(),
            cooldown_ms: default_dash_cooldown_ms(),
            action: default_dash_action(),
            ready_at: Tick(0),
            last_used: None,
        }
    }
}

/// Purely deterministic spinning and bobbing decoration (such as the central energy monolith).
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpinProp {
    /// Yaw rotation speed in degrees per second.
    #[serde(default = "default_spin_speed")]
    pub yaw_deg_per_sec: f32,
    /// Pitch tilt angle in degrees for diamond-like monolith orientation.
    #[serde(default)]
    pub tilt_deg: f32,
    /// Vertical bob amplitude in meters.
    #[serde(default = "default_bob_amp")]
    pub bob_amp: f32,
    /// Vertical bob frequency in radians per second.
    #[serde(default = "default_bob_freq")]
    pub bob_freq: f32,
    /// Resting height in meters.
    #[serde(default = "default_spin_y")]
    pub base_y: f32,
}

const fn default_spin_speed() -> f32 {
    45.0
}

const fn default_bob_amp() -> f32 {
    0.22
}

const fn default_bob_freq() -> f32 {
    2.2
}

const fn default_spin_y() -> f32 {
    3.6
}
