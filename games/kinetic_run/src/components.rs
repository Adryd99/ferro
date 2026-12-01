//! Core ECS components of Kinetic Run: course configuration, speedrun timer state,
//! kinematic moving platforms, boost/launch pads, wall-run surfaces, energy targets,
//! locked laser gates, checkpoints and air-dash ability.

use ferro_core::Tick;
use ferro_ecs::Component;
use ferro_physics::Hitboxes;
use ferro_scene::Highlight;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Medal awarded at the finish line based on net time (raw time minus target bonuses).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize, JsonSchema,
)]
pub enum Medal {
    /// No medal yet (run not finished).
    #[default]
    None,
    /// Completed the course.
    Bronze,
    /// Beat the silver threshold.
    Silver,
    /// Beat the gold threshold.
    Gold,
    /// Beat the elite Ferro master threshold.
    Ferro,
}

impl Medal {
    /// Italian display label shown on the results screen.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "--",
            Self::Bronze => "BRONZO",
            Self::Silver => "ARGENTO",
            Self::Gold => "ORO",
            Self::Ferro => "FERRO",
        }
    }
}

/// Lifecycle phase of a speedrun attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum CoursePhase {
    /// Standing at the start line before crossing the start trigger.
    Ready,
    /// Timer is live and the player is running the course.
    Running,
    /// Player crossed the finish arch.
    Finished,
}

/// Course settings authored on the `"course"` entity in each scene.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CourseConfig {
    /// Human-readable course title.
    pub title: String,
    /// Net time in milliseconds required for the Ferro medal.
    pub ferro_ms: u32,
    /// Net time in milliseconds required for the Gold medal.
    pub gold_ms: u32,
    /// Net time in milliseconds required for the Silver medal.
    pub silver_ms: u32,
    /// Y coordinate below which the player snaps back to the latest checkpoint.
    #[serde(default = "default_fall_y")]
    pub fall_y: f32,
    /// Start spawn position for quick-restart (`R`).
    pub start_pos: [f32; 3],
    /// Start yaw in degrees for quick-restart (`R`).
    #[serde(default)]
    pub start_yaw_deg: f32,
}

const fn default_fall_y() -> f32 {
    -6.0
}

impl CourseConfig {
    /// Evaluates the medal earned for `net_ms`.
    pub const fn medal_for(&self, net_ms: u32) -> Medal {
        if net_ms <= self.ferro_ms {
            Medal::Ferro
        } else if net_ms <= self.gold_ms {
            Medal::Gold
        } else if net_ms <= self.silver_ms {
            Medal::Silver
        } else {
            Medal::Bronze
        }
    }
}

/// Simulated speedrun state on the `"course"` entity.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CourseState {
    /// Current attempt phase.
    pub phase: CoursePhase,
    /// Tick when the player crossed the start line.
    pub start_tick: Tick,
    /// Tick when the player crossed the finish arch.
    #[serde(default)]
    pub finish_tick: Option<Tick>,
    /// Unadjusted elapsed time in milliseconds.
    pub raw_ms: u32,
    /// Total time shaved off by shooting bonus targets, in milliseconds.
    pub bonus_ms: u32,
    /// Effective score time (`raw_ms.saturating_sub(bonus_ms)`).
    pub net_ms: u32,
    /// Number of course targets destroyed so far.
    pub targets_hit: u32,
    /// Total course targets present in the scene.
    pub targets_total: u32,
    /// Index of the latest checkpoint reached (`0` = start line).
    pub checkpoint_index: u32,
    /// Respawn position of the latest checkpoint.
    pub checkpoint_pos: [f32; 3],
    /// Respawn yaw of the latest checkpoint.
    pub checkpoint_yaw_deg: f32,
    /// Number of out-of-bounds falls recovered in this attempt.
    pub falls: u32,
    /// Number of quick restarts performed.
    pub restarts: u32,
    /// Player's current horizontal speed in m/s (for the HUD speedometer).
    pub speed_mps: f32,
    /// Peak horizontal speed achieved during this attempt in m/s.
    pub peak_speed_mps: f32,
    /// Medal earned upon finishing.
    pub medal: Medal,
    /// Net time in milliseconds recorded at each intermediate checkpoint.
    #[serde(default)]
    pub splits_ms: Vec<u32>,
}

/// A smoothly oscillating `Kinematic` platform carrying the player across chasms.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MovingPlatform {
    /// Center point of oscillation in world meters.
    pub origin: [f32; 3],
    /// Half-amplitude travel vector in meters (`origin + travel * sin(t * speed + phase)`).
    pub travel: [f32; 3],
    /// Angular speed in radians per second.
    #[serde(default = "default_platform_speed")]
    pub speed: f32,
    /// Phase offset in radians.
    #[serde(default)]
    pub phase: f32,
    /// Half-extents of the platform top surface (used to carry grounded riders smoothly).
    pub half_extents: [f32; 3],
    /// Previous tick position (simulated state for deterministic rider carry delta).
    #[serde(default)]
    pub last_pos: [f32; 3],
    /// Whether `last_pos` has been initialized.
    #[serde(default)]
    pub initialized: bool,
}

const fn default_platform_speed() -> f32 {
    1.6
}

/// A horizontal speed-boost runway strip.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoostPad {
    /// Unit direction vector of the speed boost.
    pub direction: [f32; 3],
    /// Target horizontal speed in m/s.
    #[serde(default = "default_boost_speed")]
    pub boost_speed: f32,
    /// Slight upward hop in m/s.
    #[serde(default = "default_boost_up")]
    pub upward: f32,
    /// Horizontal activation radius in meters.
    #[serde(default = "default_pad_radius")]
    pub radius: f32,
    /// Cooldown in milliseconds.
    #[serde(default = "default_pad_cooldown_ms")]
    pub cooldown_ms: u32,
    /// Earliest tick this pad can trigger again.
    #[serde(default)]
    pub ready_at: Tick,
}

const fn default_boost_speed() -> f32 {
    18.5
}

const fn default_boost_up() -> f32 {
    1.5
}

const fn default_pad_radius() -> f32 {
    1.65
}

const fn default_pad_cooldown_ms() -> u32 {
    450
}

/// A vertical / arcing jump pad launching the runner onto elevated platforms.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LaunchPad {
    /// Launch velocity applied to `MoveState.velocity` in m/s.
    pub boost_velocity: [f32; 3],
    /// Horizontal activation radius in meters.
    #[serde(default = "default_pad_radius")]
    pub radius: f32,
    /// Cooldown in milliseconds.
    #[serde(default = "default_pad_cooldown_ms")]
    pub cooldown_ms: u32,
    /// Earliest tick this pad can trigger again.
    #[serde(default)]
    pub ready_at: Tick,
}

/// Marks a vertical vermilion parkour wall that supports wall-running and wall-jumping.
#[derive(
    Component, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct RunnerWall;

/// Simulated wall-run state on the player entity.
#[derive(Component, Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WallRunState {
    /// `-1` = wall on left, `0` = not wall-running, `+1` = wall on right.
    pub side: i8,
    /// Outward horizontal unit normal of the current wall.
    pub normal: [f32; 3],
    /// Consecutive ticks spent on the current wall.
    pub active_ticks: u32,
    /// Earliest tick another wall-run can attach (short grace window after wall-jump).
    pub cooldown_until: Tick,
}

/// Air-dash ability on the player; shooting any [`CourseTarget`] refreshes it instantly!
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AirDash {
    /// Horizontal burst speed in m/s.
    #[serde(default = "default_dash_speed")]
    pub speed: f32,
    /// Upward hop in m/s.
    #[serde(default = "default_dash_lift")]
    pub lift: f32,
    /// Cooldown in milliseconds.
    #[serde(default = "default_dash_cooldown_ms")]
    pub cooldown_ms: u32,
    /// Button action name in `input/bindings.ron`.
    #[serde(default = "default_dash_action")]
    pub action: String,
    /// Next tick the dash can fire.
    #[serde(default)]
    pub ready_at: Tick,
    /// Most recent dash tick.
    #[serde(default)]
    pub last_used: Option<Tick>,
}

const fn default_dash_speed() -> f32 {
    17.5
}

const fn default_dash_lift() -> f32 {
    2.6
}

const fn default_dash_cooldown_ms() -> u32 {
    1800
}

fn default_dash_action() -> String {
    "Dash".to_owned()
}

/// A floating cobalt energy target: shooting it shaves `bonus_ms` off the run timer,
/// instantly refreshes `AirDash`, and unlocks any [`TargetGate`] sharing `gate_id`.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CourseTarget {
    /// Time bonus shaved off the run timer in milliseconds.
    #[serde(default = "default_target_bonus_ms")]
    pub bonus_ms: u32,
    /// Optional laser gate identifier unlocked when all targets with this ID are destroyed.
    #[serde(default)]
    pub gate_id: Option<String>,
    /// Resting position in world meters.
    #[serde(default)]
    pub home: [f32; 3],
    /// Vertical bob amplitude in meters.
    #[serde(default = "default_bob_amp")]
    pub bob_amp: f32,
    /// Bob speed in radians per second.
    #[serde(default = "default_bob_speed")]
    pub bob_speed: f32,
    /// Base glow intensity of child `PointLight`.
    #[serde(default = "default_target_light")]
    pub light_intensity: f32,
    /// Whether destroyed in the current attempt.
    #[serde(default)]
    pub destroyed: bool,
    /// Tick of destruction (drives shatter burst before stowing).
    #[serde(default)]
    pub destroyed_at: Option<Tick>,
    /// Stashed hitboxes for instant quick-restart.
    #[serde(default)]
    pub saved_hitboxes: Option<Hitboxes>,
    /// Stashed highlight for instant quick-restart.
    #[serde(default)]
    pub saved_highlight: Option<Highlight>,
}

const fn default_target_bonus_ms() -> u32 {
    1500
}

const fn default_bob_amp() -> f32 {
    0.2
}

const fn default_bob_speed() -> f32 {
    2.8
}

const fn default_target_light() -> f32 {
    14.0
}

/// A laser barrier gate that slides open once all [`CourseTarget`]s with matching `gate_id`
/// are destroyed.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetGate {
    /// Identifier linking this gate to its lock targets.
    pub gate_id: String,
    /// Closed resting position in world meters.
    #[serde(default)]
    pub closed_pos: [f32; 3],
    /// World-space translation offset applied when fully open (e.g. `(0, -6.5, 0)`).
    #[serde(default = "default_open_offset")]
    pub open_offset: [f32; 3],
    /// Whether unlocked.
    #[serde(default)]
    pub open: bool,
    /// Opening animation progress in `[0, 1]`.
    #[serde(default)]
    pub progress: f32,
}

const fn default_open_offset() -> [f32; 3] {
    [0.0, -6.5, 0.0]
}

/// A start line, intermediate checkpoint or finish arch trigger volume.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    /// Ordered checkpoint number (`0` = start, `1..N` = splits, `99` = finish).
    pub index: u32,
    /// Respawn yaw in degrees when recovering to this checkpoint.
    #[serde(default)]
    pub spawn_yaw_deg: f32,
    /// Trigger half-extents around the entity's transform.
    #[serde(default = "default_checkpoint_extents")]
    pub half_extents: [f32; 3],
    /// Crossing this volume starts the speedrun timer.
    #[serde(default)]
    pub is_start: bool,
    /// Crossing this volume completes the speedrun.
    #[serde(default)]
    pub is_finish: bool,
    /// Whether already triggered in the current attempt.
    #[serde(default)]
    pub reached: bool,
}

const fn default_checkpoint_extents() -> [f32; 3] {
    [3.2, 2.5, 1.4]
}
