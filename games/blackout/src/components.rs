//! Core ECS components of Blackout: stealth mission state, sweeping `SpotLight` security
//! cameras and patrol drones, silenced EMP pistol, tactical flashlight, hackable security
//! terminals, exposed power cores, kinematic vault doors and extraction zone.

use std::num::NonZeroU32;

use ferro_core::Tick;
use ferro_ecs::Component;
use ferro_physics::Hitboxes;
use ferro_scene::Highlight;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Stealth rating awarded upon reaching the extraction zone.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize, JsonSchema,
)]
pub enum StealthRating {
    /// Mission not yet extracted.
    #[default]
    None,
    /// Two or more security alerts triggered.
    Detected,
    /// Only one security alert triggered.
    Shadow,
    /// Zero alerts — pure ghost infiltration!
    Ghost,
}

impl StealthRating {
    /// Italian label shown on the extraction results screen.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "--",
            Self::Detected => "RILEVATO",
            Self::Shadow => "OMBRA",
            Self::Ghost => "FANTASMA",
        }
    }
}

/// Mission lifecycle phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum MissionPhase {
    /// Active infiltration.
    Infiltrating,
    /// Vault opened and player extracted safely.
    Extracted,
}

/// Authored configuration on the `"mission"` entity of each stealth sector.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissionConfig {
    /// Sector title shown on HUD and summary.
    pub title: String,
    /// Player start position for reset (`R`).
    pub start_pos: [f32; 3],
    /// Player start yaw in degrees for reset (`R`).
    #[serde(default)]
    pub start_yaw_deg: f32,
    /// Par infiltration time in seconds.
    #[serde(default = "default_par_secs")]
    pub par_secs: f32,
}

const fn default_par_secs() -> f32 {
    60.0
}

impl MissionConfig {
    /// Computes stealth rating from total `alerts` triggered.
    pub const fn rating_for(alerts: u32) -> StealthRating {
        match alerts {
            0 => StealthRating::Ghost,
            1 => StealthRating::Shadow,
            _ => StealthRating::Detected,
        }
    }
}

/// Simulated runtime state on the `"mission"` entity.
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissionState {
    /// Current phase.
    pub phase: MissionPhase,
    /// Completed objectives (hacked terminals + destroyed security cores).
    pub objectives_done: u32,
    /// Total objectives required to unlock the vault door.
    pub objectives_total: u32,
    /// Hacked terminals count.
    pub terminals_hacked: u32,
    /// Destroyed exposed security cores count.
    pub cores_destroyed: u32,
    /// Security devices temporarily disabled by EMP shots.
    pub emp_disables: u32,
    /// Security alerts triggered by spotlights.
    pub alerts: u32,
    /// Peak suspicion percentage across all active detectors (`0..=100`).
    pub suspicion_pct: u32,
    /// Whether the player is currently exposed inside an enemy spotlight cone with LoS.
    pub in_light: bool,
    /// Whether the player is standing near an unhacked terminal (`[E] HACK`).
    pub near_terminal: bool,
    /// Whether the player's tactical flashlight (`F`) is currently switched on.
    pub flashlight_on: bool,
    /// Whether the vault extraction door has unlocked.
    pub door_open: bool,
    /// Number of mission resets (`R`).
    pub resets: u32,
    /// Tick started.
    pub started_tick: Tick,
    /// Tick extracted.
    #[serde(default)]
    pub finished_tick: Option<Tick>,
    /// Final stealth rating.
    pub rating: StealthRating,
}

/// Silenced EMP sidearm component on the player (`Hitscan` fires bolts that disable cameras/drones
/// for 8 seconds or permanently shatter exposed [`SecurityCore`]s).
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmpPistol {
    /// Minimum ticks between consecutive shots.
    pub fire_interval_ticks: NonZeroU32,
    /// Maximum EMP cell capacity.
    #[serde(default = "default_emp_max")]
    pub max_charges: u32,
    /// Current remaining EMP charges.
    #[serde(default = "default_emp_start")]
    pub charges: u32,
    /// Earliest tick the next shot can fire.
    #[serde(default)]
    pub next_fire: Tick,
}

const fn default_emp_max() -> u32 {
    8
}

const fn default_emp_start() -> u32 {
    6
}

/// Toggleable tactical flashlight attached to the player's `eye` (`F`).
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Flashlight {
    /// Whether currently switched on.
    #[serde(default)]
    pub on: bool,
    /// SpotLight intensity when switched on.
    #[serde(default = "default_flashlight_intensity")]
    pub intensity: f32,
}

const fn default_flashlight_intensity() -> f32 {
    38.0
}

/// Sweeping ceiling/wall security camera with a live moving [`ferro_scene::SpotLight`] cone
/// and Rapier raycast line-of-sight detection.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecurityCamera {
    /// Center yaw angle in degrees.
    pub base_yaw_deg: f32,
    /// Downward tilt in degrees (negative looks down).
    #[serde(default = "default_cam_pitch")]
    pub pitch_deg: f32,
    /// Half-amplitude of sinusoidal yaw sweep in degrees.
    #[serde(default = "default_sweep_deg")]
    pub sweep_deg: f32,
    /// Angular oscillation speed in radians/sec.
    #[serde(default = "default_sweep_speed")]
    pub sweep_speed: f32,
    /// Initial sine phase in radians.
    #[serde(default)]
    pub phase: f32,
    /// Maximum detection range matching its `SpotLight.range`.
    #[serde(default = "default_detect_range")]
    pub detect_range: f32,
    /// Detection cone half-angle in degrees matching its `SpotLight.outer_angle_degrees`.
    #[serde(default = "default_detect_angle")]
    pub detect_angle_deg: f32,
    /// Baseline `SpotLight.intensity`.
    #[serde(default = "default_spot_intensity")]
    pub light_intensity: f32,
    /// Current suspicion meter (`0.0..=100.0`).
    #[serde(default)]
    pub suspicion: f32,
    /// Whether currently in full alert state.
    #[serde(default)]
    pub alerted: bool,
    /// Tick until which the camera is EMP-disabled (light off & frozen).
    #[serde(default)]
    pub disabled_until: Tick,
}

const fn default_cam_pitch() -> f32 {
    -34.0
}

const fn default_sweep_deg() -> f32 {
    38.0
}

const fn default_sweep_speed() -> f32 {
    0.72
}

const fn default_detect_range() -> f32 {
    14.0
}

const fn default_detect_angle() -> f32 {
    26.0
}

const fn default_spot_intensity() -> f32 {
    68.0
}

/// Hovering patrol drone sweeping a corridor between `point_a` and `point_b` with a forward
/// downward [`ferro_scene::SpotLight`] cone and periodic 3D spatial sonar pings.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatrolDrone {
    /// First patrol waypoint.
    pub point_a: [f32; 3],
    /// Second patrol waypoint.
    pub point_b: [f32; 3],
    /// Patrol speed in m/s.
    #[serde(default = "default_drone_speed")]
    pub speed: f32,
    /// Initial phase offset along patrol cycle (`0.0..1.0`).
    #[serde(default)]
    pub phase: f32,
    /// Downward spotlight tilt in degrees.
    #[serde(default = "default_drone_pitch")]
    pub pitch_deg: f32,
    /// Maximum spotlight detection range.
    #[serde(default = "default_drone_range")]
    pub detect_range: f32,
    /// Detection cone half-angle in degrees.
    #[serde(default = "default_detect_angle")]
    pub detect_angle_deg: f32,
    /// Baseline `SpotLight.intensity`.
    #[serde(default = "default_spot_intensity")]
    pub light_intensity: f32,
    /// Current suspicion meter (`0.0..=100.0`).
    #[serde(default)]
    pub suspicion: f32,
    /// Whether currently in full alert state.
    #[serde(default)]
    pub alerted: bool,
    /// Tick until which the drone is EMP-disabled.
    #[serde(default)]
    pub disabled_until: Tick,
    /// Tick when the next 3D sonar ping should emit.
    #[serde(default)]
    pub next_ping_tick: Tick,
}

const fn default_drone_speed() -> f32 {
    2.6
}

const fn default_drone_pitch() -> f32 {
    -24.0
}

const fn default_drone_range() -> f32 {
    12.5
}

/// Exposed power/security core destroyed by a silenced EMP shot.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecurityCore {
    /// Whether permanently destroyed.
    #[serde(default)]
    pub destroyed: bool,
    /// Glow intensity of its child `PointLight`.
    #[serde(default = "default_core_light")]
    pub light_intensity: f32,
    /// Authored home position for reset.
    #[serde(default)]
    pub home: [f32; 3],
    /// Saved `Hitboxes` for reset (`R`).
    #[serde(default, skip_serializing)]
    pub saved_hitboxes: Option<Hitboxes>,
    /// Saved `Highlight` for reset (`R`).
    #[serde(default, skip_serializing)]
    pub saved_highlight: Option<Highlight>,
}

const fn default_core_light() -> f32 {
    20.0
}

/// Floor/wall security terminal hacked by pressing `E` (`Interact`) within `interact_radius`.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HackTerminal {
    /// Whether already hacked.
    #[serde(default)]
    pub hacked: bool,
    /// Maximum distance in meters to interact (`E`).
    #[serde(default = "default_interact_radius")]
    pub interact_radius: f32,
    /// EMP charges restored to the player upon hacking.
    #[serde(default = "default_emp_refill")]
    pub emp_refill: u32,
    /// Child `PointLight` intensity.
    #[serde(default = "default_term_light")]
    pub light_intensity: f32,
}

const fn default_interact_radius() -> f32 {
    2.8
}

const fn default_emp_refill() -> u32 {
    2
}

const fn default_term_light() -> f32 {
    16.0
}

/// Heavy armored `Kinematic` vault door that slides open once every terminal and core is cleared.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VaultDoor {
    /// World offset added to `closed_pos` when fully open.
    pub open_offset: [f32; 3],
    /// Opening speed in normalized progress per second.
    #[serde(default = "default_slide_speed")]
    pub slide_speed: f32,
    /// Whether unlocked.
    #[serde(default)]
    pub open: bool,
    /// Authored closed position captured at tick 0.
    #[serde(default)]
    pub closed_pos: [f32; 3],
    /// Whether `closed_pos` has been initialized.
    #[serde(default)]
    pub initialized: bool,
    /// Current slide progress (`0.0` closed .. `1.0` open).
    #[serde(default)]
    pub progress: f32,
}

const fn default_slide_speed() -> f32 {
    0.85
}

/// Extraction bay trigger volume reached after the [`VaultDoor`] opens.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtractionZone {
    /// Trigger box half-extents in meters.
    pub half_extents: [f32; 3],
}
