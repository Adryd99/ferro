//! Core ECS components of Ricochet Lab: test chamber configuration, pooled dynamic
//! ricochet orbs, dynamic demolition props, energy core targets, pressure plates,
//! localized low-gravity zones and the kinetic orb/impulse launcher.

use ferro_core::Tick;
use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Rating awarded upon solving a physics test chamber based on shots used vs par.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize, JsonSchema,
)]
pub enum LabGrade {
    /// Not solved yet.
    #[default]
    None,
    /// Chamber solved.
    Silver,
    /// Chamber solved within gold shot par.
    Gold,
    /// Chamber solved within elite Ferro shot par.
    Ferro,
}

impl LabGrade {
    /// Italian label shown on the results screen.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "--",
            Self::Silver => "ARGENTO",
            Self::Gold => "ORO",
            Self::Ferro => "FERRO",
        }
    }
}

/// Lifecycle phase of a test chamber attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ChamberPhase {
    /// Solving objectives in progress.
    Active,
    /// All energy cores and pressure plates activated!
    Solved,
}

/// Authored configuration on the `"chamber"` entity of each scene.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChamberConfig {
    /// Chamber title displayed on HUD & summary.
    pub title: String,
    /// Maximum total actions (orbs + impulses) for Ferro rating.
    pub par_ferro: u32,
    /// Maximum total actions for Gold rating.
    pub par_gold: u32,
    /// Player start position for chamber reset (`R`).
    pub start_pos: [f32; 3],
    /// Player start yaw in degrees for reset (`R`).
    #[serde(default)]
    pub start_yaw_deg: f32,
    /// Gravity Y value when Moon/Low-Gravity lab mode (`G`) is enabled.
    #[serde(default = "default_low_g")]
    pub low_gravity_y: f32,
}

const fn default_low_g() -> f32 {
    -2.1
}

impl ChamberConfig {
    /// Evaluates the rating for `total_actions` shots + impulses used.
    pub const fn grade_for(&self, total_actions: u32) -> LabGrade {
        if total_actions <= self.par_ferro {
            LabGrade::Ferro
        } else if total_actions <= self.par_gold {
            LabGrade::Gold
        } else {
            LabGrade::Silver
        }
    }
}

/// Simulated runtime state on the `"chamber"` entity.
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChamberState {
    /// Current chamber phase.
    pub phase: ChamberPhase,
    /// Ricochet orbs fired so far.
    pub orbs_fired: u32,
    /// Force impulses fired so far.
    pub impulses_fired: u32,
    /// Total ricochet bounces registered across all orbs.
    pub total_bounces: u32,
    /// Highest bounce count achieved by a single orb.
    pub max_orb_bounces: u32,
    /// Completed objectives (targets + pressure plates).
    pub objectives_done: u32,
    /// Total objectives required to solve the chamber.
    pub objectives_total: u32,
    /// Whether chamber-wide Moon/Low-Gravity mode (`G`) is active.
    pub low_gravity: bool,
    /// Number of chamber resets performed.
    pub resets: u32,
    /// Tick when the chamber started.
    pub started_tick: Tick,
    /// Tick when solved.
    #[serde(default)]
    pub finished_tick: Option<Tick>,
    /// Next orb pool index to launch (ring buffer).
    pub next_orb_slot: u32,
    /// Final rating once solved.
    pub grade: LabGrade,
}

/// Dual-mode launcher attached to the player: LMB launches dynamic bouncing [`RicochetOrb`]s,
/// RMB fires a radial shockwave [`ImpulseFired`] on dynamic Rapier bodies.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrbLauncher {
    /// Launch speed of ricochet spheres in m/s.
    #[serde(default = "default_orb_speed")]
    pub orb_speed: f32,
    /// Cooldown between orb launches in milliseconds.
    #[serde(default = "default_orb_cd_ms")]
    pub orb_cooldown_ms: u32,
    /// Cooldown between shockwave impulses in milliseconds.
    #[serde(default = "default_impulse_cd_ms")]
    pub impulse_cooldown_ms: u32,
    /// Radius of the radial force shockwave in meters.
    #[serde(default = "default_impulse_radius")]
    pub impulse_radius: f32,
    /// Peak impulse speed imparted to dynamic bodies in m/s.
    #[serde(default = "default_impulse_strength")]
    pub impulse_strength: f32,
    /// Earliest tick the next orb can launch.
    #[serde(default)]
    pub orb_ready_at: Tick,
    /// Earliest tick the next impulse can fire.
    #[serde(default)]
    pub impulse_ready_at: Tick,
}

const fn default_orb_speed() -> f32 {
    21.5
}

const fn default_orb_cd_ms() -> u32 {
    340
}

const fn default_impulse_cd_ms() -> u32 {
    550
}

const fn default_impulse_radius() -> f32 {
    5.2
}

const fn default_impulse_strength() -> f32 {
    12.5
}

/// Pooled dynamic bouncing physics sphere launched by [`OrbLauncher`].
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RicochetOrb {
    /// Pool slot index (`0..7`).
    pub slot: u32,
    /// Whether currently flying/bouncing in the chamber.
    #[serde(default)]
    pub active: bool,
    /// Number of ricochet bounces recorded since launch.
    #[serde(default)]
    pub bounces: u32,
    /// Velocity observed on the previous tick (for deterministic bounce detection).
    #[serde(default)]
    pub prev_vel: [f32; 3],
    /// Tick when launched.
    #[serde(default)]
    pub launched_at: Tick,
    /// Last tick a bounce was registered (prevents double-counting multi-tick contacts).
    #[serde(default)]
    pub last_bounce_tick: Tick,
    /// Light intensity of child `PointLight` while active.
    #[serde(default = "default_orb_light")]
    pub light_intensity: f32,
}

const fn default_orb_light() -> f32 {
    18.0
}

/// Marks a dynamic physics crate, domino slab or companion cube so chamber reset (`R`) restores
/// its exact authored pose and zero velocity.
#[derive(Component, Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LabProp {
    /// Initial position recorded at tick 0.
    #[serde(default)]
    pub home_pos: [f32; 3],
    /// Initial quaternion `(x, y, z, w)` recorded at tick 0.
    #[serde(default = "default_quat")]
    pub home_rot: [f32; 4],
    /// Whether `home_pos`/`home_rot` has been captured.
    #[serde(default)]
    pub initialized: bool,
    /// Whether this prop is a heavy weighted cube (highlighted for pressure plate puzzles).
    #[serde(default)]
    pub weighted: bool,
}

const fn default_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

/// Energy core switch activated by a bouncing [`RicochetOrb`] or by a falling dynamic [`LabProp`].
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LabTarget {
    /// Activation trigger radius in meters.
    #[serde(default = "default_target_radius")]
    pub radius: f32,
    /// Minimum orb bounces required if activated by an orb (`0` = direct hit or bounce;
    /// `1` = bank-shot trick target!).
    #[serde(default)]
    pub require_bounces: u32,
    /// Resting position in world meters.
    #[serde(default)]
    pub home: [f32; 3],
    /// Whether already activated.
    #[serde(default)]
    pub activated: bool,
    /// Glow intensity of child `PointLight`.
    #[serde(default = "default_target_light")]
    pub light_intensity: f32,
}

const fn default_target_radius() -> f32 {
    1.15
}

const fn default_target_light() -> f32 {
    18.0
}

/// Floor pressure plate activated when any dynamic [`LabProp`] cube/crate rests on top of it.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PressurePlate {
    /// Trigger box half-extents around the plate entity.
    #[serde(default = "default_plate_extents")]
    pub half_extents: [f32; 3],
    /// Whether latched active.
    #[serde(default)]
    pub activated: bool,
    /// Glow intensity of child `PointLight`.
    #[serde(default = "default_plate_light")]
    pub light_intensity: f32,
}

const fn default_plate_extents() -> [f32; 3] {
    [1.45, 1.3, 1.45]
}

const fn default_plate_light() -> f32 {
    16.0
}

/// Spatial low-gravity test bay that counters gravity on dynamic bodies inside its volume.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LowGravityZone {
    /// Volume half-extents in meters.
    pub half_extents: [f32; 3],
    /// Upward counter-gravity acceleration in m/s^2 (default `8.2` gives eerie slow float).
    #[serde(default = "default_upward_accel")]
    pub upward_accel: f32,
}

const fn default_upward_accel() -> f32 {
    8.2
}
