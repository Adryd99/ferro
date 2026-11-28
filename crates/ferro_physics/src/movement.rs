//! Player movement model in the Quake/Source style of CS2, as pure functions (ADR-0041).
//!
//! One tick: [`plan_velocity`] turns input into a velocity, the caller moves the character by
//! `velocity * dt` with [`crate::PhysicsWorld::move_character`], and [`resolve_move`] clips the
//! velocity against the walls the move ran into and takes the grounded flag.

use ferro_core::Diagnostic;
use ferro_core::math::{Quat, Vec3};
use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::character::CharacterMove;
use crate::error::{InvalidValue, diagnostics};

/// Movement tuning, loadable from RON; every field is optional. Defaults and their origin are in
/// ADR-0041 (Valorant speeds, CS2 acceleration constants). As a component it belongs to one
/// character; a character without it moves with the defaults (ADR-0042).
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MovementParams {
    /// Top ground speed when running, m/s (default 6.75, Valorant with the knife).
    pub run_speed: f32,
    /// Top ground speed when walking, m/s (default 3.51, 52% of the run like CS2).
    pub walk_speed: f32,
    /// Ground acceleration: per tick the speed grows by `ground_acceleration * wish_speed * dt`
    /// (default 5.5, CS2 `sv_accelerate`).
    pub ground_acceleration: f32,
    /// Ground friction in 1/s (default 5.2, CS2 `sv_friction`).
    pub friction: f32,
    /// Below this speed friction acts as if moving at it, so stops are not asymptotic, m/s
    /// (default 2.16, CS2 `sv_stopspeed` scaled to the run speed).
    pub stop_speed: f32,
    /// Air acceleration, same form as on the ground (default 12, CS2 `sv_airaccelerate`).
    pub air_acceleration: f32,
    /// In the air, input can only push the speed along the wish direction up to this value,
    /// m/s (default 0.81, CS2's 30 units/s scaled to the run speed).
    pub air_speed_cap: f32,
    /// Vertical speed at take-off, m/s (default 5.75, CS2 `sv_jump_impulse`).
    pub jump_velocity: f32,
    /// Downward acceleration of characters, m/s² (default 15.24, CS2 `sv_gravity`).
    pub gravity: f32,
    /// On the ground, an input opposite to the velocity stops exactly at zero instead of
    /// overshooting within the tick (default true).
    pub counter_strafe_stop: bool,
}

impl Default for MovementParams {
    fn default() -> Self {
        Self {
            run_speed: 6.75,
            walk_speed: 3.51,
            ground_acceleration: 5.5,
            friction: 5.2,
            stop_speed: 2.16,
            air_acceleration: 12.0,
            air_speed_cap: 0.81,
            jump_velocity: 5.75,
            gravity: 15.24,
            counter_strafe_stop: true,
        }
    }
}

impl MovementParams {
    /// Content checks beyond parsing; empty when valid.
    pub fn validate(&self) -> Vec<Diagnostic> {
        let checks = [
            ("run_speed", self.run_speed, true),
            ("walk_speed", self.walk_speed, true),
            ("ground_acceleration", self.ground_acceleration, false),
            ("friction", self.friction, false),
            ("stop_speed", self.stop_speed, false),
            ("air_acceleration", self.air_acceleration, false),
            ("air_speed_cap", self.air_speed_cap, false),
            ("jump_velocity", self.jump_velocity, false),
            ("gravity", self.gravity, false),
        ];
        let problems = checks
            .into_iter()
            .filter_map(|(field, value, strictly_positive)| {
                let ok = value.is_finite() && (value > 0.0 || (!strictly_positive && value == 0.0));
                (!ok).then(|| {
                    let expected = if strictly_positive {
                        "a finite value > 0"
                    } else {
                        "a finite value >= 0"
                    };
                    InvalidValue::new(field, expected, value.to_string())
                })
            })
            .collect();
        diagnostics(problems)
    }
}

/// One tick of movement input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct MoveInput {
    /// Forward axis in [-1, 1] (+1 forward, -1 back).
    pub forward: f32,
    /// Strafe axis in [-1, 1] (+1 right, -1 left).
    pub right: f32,
    /// Walk key held: top speed is [`MovementParams::walk_speed`].
    pub walk: bool,
    /// Jump requested this tick (only acts on the ground).
    pub jump: bool,
}

/// The movement state carried from tick to tick. As a component it is simulated state of a
/// character, written by the character system (and added by it when missing, ADR-0042).
#[derive(Component, Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MoveState {
    /// Velocity in m/s.
    #[schemars(with = "[f32; 3]")]
    pub velocity: Vec3,
    /// Standing on walkable ground.
    pub grounded: bool,
}

/// A velocity pushes into a wall when its component along the normal is below minus this, m/s.
const CLIP_TOLERANCE: f32 = 1.0e-4;
/// Walking, a surface blocks horizontally only if its normal's horizontal part is at least this
/// long: a ceiling flatter than about 0.6° never stops a walk under it.
const MIN_WALL_HORIZONTAL: f32 = 0.01;

/// The unit horizontal direction the input asks for, facing `yaw` radians (0 looks along -Z,
/// positive turns towards -X, as [`ferro_core::Transform::from_yaw_degrees`]); zero if idle.
pub fn wish_direction(input: &MoveInput, yaw: f32) -> Vec3 {
    let rotation = Quat::from_rotation_y(yaw);
    let wish =
        rotation * Vec3::NEG_Z * axis(input.forward) + rotation * Vec3::X * axis(input.right);
    Vec3::new(wish.x, 0.0, wish.z).normalize_or_zero()
}

/// The speed the input asks for: walk or run speed, scaled by how far the axes are pushed
/// (diagonals are not faster).
pub fn wish_speed(input: &MoveInput, params: &MovementParams) -> f32 {
    let (forward, right) = (axis(input.forward), axis(input.right));
    let amount = (forward * forward + right * right).sqrt().min(1.0);
    let top = if input.walk {
        params.walk_speed
    } else {
        params.run_speed
    };
    amount * top
}

fn axis(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Ground friction on the horizontal velocity: exponential above `stop_speed`, linear below,
/// never reversing; the vertical component is untouched.
pub fn apply_friction(velocity: Vec3, params: &MovementParams, dt: f32) -> Vec3 {
    let horizontal = Vec3::new(velocity.x, 0.0, velocity.z);
    let speed = horizontal.length();
    if speed <= 0.0 {
        return velocity;
    }
    let drop = speed.max(params.stop_speed) * params.friction * dt;
    let scale = (speed - drop).max(0.0) / speed;
    Vec3::new(velocity.x * scale, velocity.y, velocity.z * scale)
}

/// Accelerates towards `wish_speed` along the unit `wish_dir` by at most
/// `acceleration * wish_speed * dt`, never past `wish_speed` along that direction.
pub fn accelerate(
    velocity: Vec3,
    wish_dir: Vec3,
    wish_speed: f32,
    acceleration: f32,
    dt: f32,
) -> Vec3 {
    let add = wish_speed - velocity.dot(wish_dir);
    if add <= 0.0 {
        return velocity;
    }
    velocity + wish_dir * (acceleration * wish_speed * dt).min(add)
}

/// Air control: like [`accelerate`] with [`MovementParams::air_acceleration`], but the speed
/// along the wish direction only grows up to [`MovementParams::air_speed_cap`] (air strafing
/// turns the velocity without adding much speed).
pub fn air_accelerate(
    velocity: Vec3,
    wish_dir: Vec3,
    wish_speed: f32,
    params: &MovementParams,
    dt: f32,
) -> Vec3 {
    let add = wish_speed.min(params.air_speed_cap) - velocity.dot(wish_dir);
    if add <= 0.0 {
        return velocity;
    }
    velocity + wish_dir * (params.air_acceleration * wish_speed * dt).min(add)
}

/// Counter-strafe stop: if the horizontal velocity `after` a tick points against the one
/// `before` it (an opposite input braked past zero), the reversed part is removed, so the
/// character stands exactly still for that tick; sideways components are kept.
pub fn counter_strafe_stop(before: Vec3, after: Vec3) -> Vec3 {
    let Some(direction) = Vec3::new(before.x, 0.0, before.z).try_normalize() else {
        return after;
    };
    let along = after.dot(direction);
    if along < 0.0 {
        after - direction * along
    } else {
        after
    }
}

/// Gravity over one tick.
pub fn apply_gravity(velocity: Vec3, params: &MovementParams, dt: f32) -> Vec3 {
    Vec3::new(velocity.x, velocity.y - params.gravity * dt, velocity.z)
}

/// Take-off: the vertical velocity becomes [`MovementParams::jump_velocity`].
pub fn jump(velocity: Vec3, params: &MovementParams) -> Vec3 {
    Vec3::new(velocity.x, params.jump_velocity, velocity.z)
}

/// The velocity for this tick from the current state and input. On the ground: friction, then
/// acceleration (with the counter-strafe stop); a jump leaves the ground at once and moves with
/// air control; in the air: air acceleration and gravity.
pub fn plan_velocity(
    state: MoveState,
    input: &MoveInput,
    yaw: f32,
    params: &MovementParams,
    dt: f32,
) -> Vec3 {
    let wish_dir = wish_direction(input, yaw);
    let speed = wish_speed(input, params);
    let mut velocity = state.velocity;
    if state.grounded && !input.jump {
        velocity.y = 0.0;
        let before = apply_friction(velocity, params, dt);
        let after = accelerate(before, wish_dir, speed, params.ground_acceleration, dt);
        return if params.counter_strafe_stop {
            counter_strafe_stop(before, after)
        } else {
            after
        };
    }
    if state.grounded {
        velocity = jump(velocity, params);
    }
    apply_gravity(
        air_accelerate(velocity, wish_dir, speed, params, dt),
        params,
        dt,
    )
}

/// Removes from `velocity` what pushes into the unit `normals`, like Quake's slide move: it
/// slides along one plane if that frees it from all of them, else along the crease of two,
/// else it stops. Normals it moves away from change nothing.
pub fn clip_velocity(velocity: Vec3, normals: &[Vec3]) -> Vec3 {
    let free = |v: Vec3| normals.iter().all(|n| v.dot(*n) >= -CLIP_TOLERANCE);
    if free(velocity) {
        return velocity;
    }
    for normal in normals {
        let into = velocity.dot(*normal);
        if into < 0.0 {
            let along = velocity - *normal * into;
            if free(along) {
                return along;
            }
        }
    }
    for (index, a) in normals.iter().enumerate() {
        for b in &normals[index + 1..] {
            if let Some(crease) = a.cross(*b).try_normalize() {
                let along = crease * velocity.dot(crease);
                if free(along) {
                    return along;
                }
            }
        }
    }
    Vec3::ZERO
}

/// Folds the controller's answer back into the state, like Source's `ClipVelocity`: the
/// velocity loses what pushes into the walls the move ran into ([`CharacterMove::walls`]);
/// ground, ramps and steps never slow it. Walking, only the horizontal velocity is clipped and
/// every wall counts as vertical (a steep slope cannot be walked up, as in Unreal); in the air
/// the true normals apply, so the character slides along steep slopes and a ceiling stops the
/// rise. Grounded needs a non-rising velocity, so the take-off tick is not swallowed by the
/// ground; on the ground the vertical velocity is zero.
pub fn resolve_move(planned: Vec3, moved: &CharacterMove) -> MoveState {
    let grounded = moved.grounded && planned.y <= 0.0;
    if !grounded {
        return MoveState {
            velocity: clip_velocity(planned, &moved.walls),
            grounded,
        };
    }
    let walls: Vec<Vec3> = moved
        .walls
        .iter()
        .filter_map(|normal| {
            let horizontal = Vec3::new(normal.x, 0.0, normal.z);
            (horizontal.length() >= MIN_WALL_HORIZONTAL).then(|| horizontal.normalize())
        })
        .collect();
    let horizontal = clip_velocity(Vec3::new(planned.x, 0.0, planned.z), &walls);
    MoveState {
        velocity: Vec3::new(horizontal.x, 0.0, horizontal.z),
        grounded,
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use ferro_core::math::Vec3;

    use super::{
        MoveInput, MoveState, MovementParams, accelerate, air_accelerate, apply_friction,
        apply_gravity, clip_velocity, counter_strafe_stop, jump, plan_velocity, resolve_move,
        wish_direction, wish_speed,
    };
    use crate::character::CharacterMove;

    const DT: f32 = 1.0 / 128.0;
    /// Yaw that faces +X (forward = (-sin, 0, -cos)).
    const FACE_X: f32 = -FRAC_PI_2;

    fn forward() -> MoveInput {
        MoveInput {
            forward: 1.0,
            ..MoveInput::default()
        }
    }

    fn grounded(velocity: Vec3) -> MoveState {
        MoveState {
            velocity,
            grounded: true,
        }
    }

    /// Ticks on flat ground with no obstacles until the horizontal speed drops to zero.
    fn ticks_to_stop(params: &MovementParams, input: &MoveInput) -> u32 {
        let mut state = grounded(Vec3::new(params.run_speed, 0.0, 0.0));
        for tick in 1..=1000 {
            state.velocity = plan_velocity(state, input, FACE_X, params, DT);
            if state.velocity.x <= 0.0 {
                return tick;
            }
        }
        u32::MAX
    }

    #[test]
    fn wish_direction_follows_yaw_and_input() {
        assert!(wish_direction(&forward(), 0.0).abs_diff_eq(Vec3::NEG_Z, 1e-6));
        assert!(wish_direction(&forward(), FACE_X).abs_diff_eq(Vec3::X, 1e-6));
        let right = MoveInput {
            right: 1.0,
            ..MoveInput::default()
        };
        assert!(wish_direction(&right, 0.0).abs_diff_eq(Vec3::X, 1e-6));
        let diagonal = MoveInput {
            forward: 1.0,
            right: 1.0,
            ..MoveInput::default()
        };
        assert!((wish_direction(&diagonal, 0.0).length() - 1.0).abs() < 1e-6);
        assert_eq!(wish_direction(&MoveInput::default(), 0.3), Vec3::ZERO);
    }

    #[test]
    fn walk_and_run_speeds() {
        let params = MovementParams::default();
        assert_eq!(wish_speed(&forward(), &params), params.run_speed);
        let walking = MoveInput {
            walk: true,
            ..forward()
        };
        assert_eq!(wish_speed(&walking, &params), params.walk_speed);
        let diagonal = MoveInput {
            forward: 1.0,
            right: -1.0,
            ..MoveInput::default()
        };
        assert_eq!(
            wish_speed(&diagonal, &params),
            params.run_speed,
            "no diagonal bonus"
        );
        let half = MoveInput {
            forward: 0.5,
            ..MoveInput::default()
        };
        assert!((wish_speed(&half, &params) - params.run_speed * 0.5).abs() < 1e-6);
        // Holding forward converges to exactly the top speed, walking or running.
        for (input, top) in [(forward(), params.run_speed), (walking, params.walk_speed)] {
            let mut state = grounded(Vec3::ZERO);
            for _ in 0..256 {
                state.velocity = plan_velocity(state, &input, FACE_X, &params, DT);
            }
            assert!(
                (state.velocity.x - top).abs() < 1e-3,
                "{} vs {top}",
                state.velocity.x
            );
        }
    }

    #[test]
    fn ground_acceleration_reaches_top_speed_like_cs2() {
        let params = MovementParams::default();
        let mut state = grounded(Vec3::ZERO);
        let mut ticks_to_95 = 0;
        for tick in 1..=256 {
            state.velocity = plan_velocity(state, &forward(), FACE_X, &params, DT);
            if state.velocity.x >= 0.95 * params.run_speed {
                ticks_to_95 = tick;
                break;
            }
        }
        // 57 ticks, about 0.45 s at 128 Hz (ADR-0041).
        assert!((52..=62).contains(&ticks_to_95), "{ticks_to_95} ticks");
        // Acceleration never overshoots the wish speed along the wish direction.
        let fast = accelerate(Vec3::new(9.0, 0.0, 0.0), Vec3::X, 6.75, 5.5, DT);
        assert_eq!(fast, Vec3::new(9.0, 0.0, 0.0));
        let near = accelerate(Vec3::new(6.7, 0.0, 0.0), Vec3::X, 6.75, 5.5, DT);
        assert!((near.x - 6.75).abs() < 1e-6);
    }

    #[test]
    fn friction_is_exponential_then_linear_and_never_reverses() {
        let params = MovementParams::default();
        let fast = apply_friction(Vec3::new(6.0, -1.0, 0.0), &params, DT);
        assert!((fast.x - 6.0 * (1.0 - params.friction * DT)).abs() < 1e-6);
        assert_eq!(fast.y, -1.0, "vertical velocity untouched");
        let slow = apply_friction(Vec3::new(0.5, 0.0, 0.0), &params, DT);
        let linear_drop = params.stop_speed * params.friction * DT;
        assert!((slow.x - (0.5 - linear_drop)).abs() < 1e-6);
        let crawl = apply_friction(Vec3::new(0.01, 0.0, 0.0), &params, DT);
        assert_eq!(crawl.x, 0.0);
        assert_eq!(apply_friction(Vec3::ZERO, &params, DT), Vec3::ZERO);
    }

    #[test]
    fn counter_strafe_stops_much_faster_than_releasing() {
        let params = MovementParams::default();
        let back = MoveInput {
            forward: -1.0,
            ..MoveInput::default()
        };
        let counter = ticks_to_stop(&params, &back);
        let release = ticks_to_stop(&params, &MoveInput::default());
        // 16 ticks (0.125 s) against 53 ticks (0.41 s) at 128 Hz (ADR-0041).
        assert!(
            (14..=18).contains(&counter),
            "counter-strafe: {counter} ticks"
        );
        assert!((48..=58).contains(&release), "release: {release} ticks");
        assert!(release > 3 * counter);
    }

    #[test]
    fn counter_strafe_lands_exactly_on_zero_then_reverses() {
        let back = MoveInput {
            forward: -1.0,
            ..MoveInput::default()
        };
        let params = MovementParams::default();
        let mut state = grounded(Vec3::new(params.run_speed, 0.0, 0.0));
        let mut xs = Vec::new();
        for _ in 0..20 {
            state.velocity = plan_velocity(state, &back, FACE_X, &params, DT);
            xs.push(state.velocity.x);
        }
        let stop = xs.iter().position(|&x| x <= 0.0).expect("stops");
        assert_eq!(xs[stop], 0.0, "exactly still on the stop tick");
        assert!(xs[stop + 1] < 0.0, "then accelerates the other way");
        // Pure Source overshoots: the sign flips within one tick.
        let source = MovementParams {
            counter_strafe_stop: false,
            ..params
        };
        let mut state = grounded(Vec3::new(params.run_speed, 0.0, 0.0));
        let mut first_non_positive = 0.0;
        for _ in 0..20 {
            state.velocity = plan_velocity(state, &back, FACE_X, &source, DT);
            if state.velocity.x <= 0.0 {
                first_non_positive = state.velocity.x;
                break;
            }
        }
        assert!(first_non_positive < 0.0, "overshoot without the stop rule");
        // Sideways components survive the stop.
        let kept = counter_strafe_stop(Vec3::new(1.0, 0.0, 0.0), Vec3::new(-0.2, 0.0, 0.5));
        assert_eq!(kept, Vec3::new(0.0, 0.0, 0.5));
        assert_eq!(counter_strafe_stop(Vec3::ZERO, Vec3::X), Vec3::X);
    }

    #[test]
    fn air_control_is_capped() {
        let params = MovementParams::default();
        // From rest, air input never builds more than the cap along the wish direction.
        let mut velocity = Vec3::ZERO;
        for _ in 0..128 {
            velocity = air_accelerate(velocity, Vec3::X, params.run_speed, &params, DT);
        }
        assert!((velocity.x - params.air_speed_cap).abs() < 1e-5);
        // Strafing sideways at speed turns the velocity without slowing it.
        let turned = air_accelerate(
            Vec3::new(6.0, 0.0, 0.0),
            Vec3::Z,
            params.run_speed,
            &params,
            DT,
        );
        assert_eq!(turned.x, 6.0);
        assert!(turned.z > 0.0 && turned.z <= params.air_speed_cap);
    }

    #[test]
    fn jump_and_gravity_give_a_cs2_like_arc() {
        let params = MovementParams::default();
        assert_eq!(
            jump(Vec3::new(1.0, -3.0, 2.0), &params),
            Vec3::new(1.0, params.jump_velocity, 2.0)
        );
        assert_eq!(apply_gravity(Vec3::ZERO, &params, 1.0).y, -params.gravity);
        // Integrate a standing jump with semi-implicit Euler, as the game loop does.
        let mut state = grounded(Vec3::ZERO);
        let jump_input = MoveInput {
            jump: true,
            ..MoveInput::default()
        };
        let mut height = 0.0_f32;
        let mut apex = 0.0_f32;
        let mut ticks = 0;
        loop {
            let input = if ticks == 0 {
                jump_input
            } else {
                MoveInput::default()
            };
            let velocity = plan_velocity(state, &input, 0.0, &params, DT);
            height += velocity.y * DT;
            apex = apex.max(height);
            ticks += 1;
            state = MoveState {
                velocity,
                grounded: false,
            };
            if height <= 0.0 || ticks > 1000 {
                break;
            }
        }
        let ideal = params.jump_velocity.powi(2) / (2.0 * params.gravity);
        assert!((apex - ideal).abs() < 0.03, "apex {apex} vs {ideal}");
        assert!((1.02..1.1).contains(&apex), "about one meter: {apex}");
        let airtime = ticks as f32 * DT;
        assert!(
            (airtime - 2.0 * params.jump_velocity / params.gravity).abs() < 0.02,
            "{airtime}"
        );
    }

    fn moved(translation: Vec3, grounded: bool, walls: &[Vec3]) -> CharacterMove {
        CharacterMove {
            translation,
            grounded,
            walls: walls.to_vec(),
        }
    }

    #[test]
    fn clip_velocity_slides_along_planes_and_stops_in_corners() {
        let v = Vec3::new(3.0, 0.0, 4.0);
        assert_eq!(clip_velocity(v, &[]), v);
        // Moving away from a plane changes nothing.
        assert_eq!(clip_velocity(v, &[Vec3::X]), v);
        // Head-on into a wall: stops; at an angle: keeps the tangential part.
        assert_eq!(
            clip_velocity(Vec3::new(3.0, 0.0, 0.0), &[Vec3::NEG_X]),
            Vec3::ZERO
        );
        assert_eq!(clip_velocity(v, &[Vec3::NEG_X]), Vec3::new(0.0, 0.0, 4.0));
        // Into a right-angle corner: nothing is left.
        assert_eq!(clip_velocity(v, &[Vec3::NEG_X, Vec3::NEG_Z]), Vec3::ZERO);
        // An obtuse corner (walls 135° apart) still lets it slide along the second wall.
        let diagonal = Vec3::new(-1.0, 0.0, -1.0).normalize();
        let slid = clip_velocity(Vec3::new(1.0, 0.0, 0.2), &[Vec3::NEG_X, diagonal]);
        assert!(
            slid.dot(Vec3::NEG_X) >= -1e-4 && slid.dot(diagonal) >= -1e-4,
            "{slid}"
        );
        // Two planes in 3D: along their crease (a V-shaped gutter).
        let left = Vec3::new(1.0, 1.0, 0.0).normalize();
        let right = Vec3::new(-1.0, 1.0, 0.0).normalize();
        let falling = Vec3::new(0.5, -3.0, 2.0);
        assert!(clip_velocity(falling, &[left, right]).abs_diff_eq(Vec3::new(0.0, 0.0, 2.0), 1e-5));
    }

    #[test]
    fn resolve_clips_against_walls_only() {
        let planned = Vec3::new(6.0, 0.0, 0.0);
        let desired = planned * DT;
        // Free move: velocity kept bit for bit.
        let free = moved(desired, true, &[]);
        assert_eq!(resolve_move(planned, &free).velocity, planned);
        // Climbing a ramp or a step shortens or lifts the move but never slows the velocity.
        let ramp = moved(Vec3::new(0.035, 0.02, 0.0), true, &[]);
        assert_eq!(resolve_move(planned, &ramp).velocity, planned);
        // Head-on against a wall: stopped, even if the wall was reached mid-tick.
        let wall = moved(Vec3::new(0.01, 0.0, 0.0), true, &[Vec3::NEG_X]);
        let state = resolve_move(planned, &wall);
        assert_eq!(state.velocity, Vec3::ZERO);
        assert!(state.grounded);
        // At an angle: the tangential speed is kept, not what the tick achieved.
        let diagonal = Vec3::new(4.0, 0.0, 3.0);
        let along = resolve_move(diagonal, &moved(Vec3::ZERO, true, &[Vec3::NEG_X]));
        assert_eq!(along.velocity, Vec3::new(0.0, 0.0, 3.0));
        // Walking, a steep slope counts as a vertical wall.
        let steep = Vec3::new(-0.866, 0.5, 0.0);
        let blocked = resolve_move(planned, &moved(Vec3::ZERO, true, &[steep]));
        assert!(
            blocked.velocity.abs_diff_eq(Vec3::ZERO, 1e-6),
            "{blocked:?}"
        );
        // Landing: the fall stops and the horizontal speed survives.
        let falling = Vec3::new(2.0, -5.0, 0.0);
        let landed = moved(Vec3::new(0.016, -0.01, 0.0), true, &[]);
        let state = resolve_move(falling, &landed);
        assert!(state.grounded);
        assert_eq!(state.velocity, Vec3::new(2.0, 0.0, 0.0));
        // Take-off tick: still touching the ground, but rising, so not grounded.
        let rising = Vec3::new(0.0, 5.6, 0.0);
        let state = resolve_move(rising, &moved(rising * DT, true, &[]));
        assert!(!state.grounded);
        assert_eq!(state.velocity.y, 5.6);
        // Head against a ceiling: the rise stops, the horizontal speed stays.
        let jump = Vec3::new(3.0, 5.6, 0.0);
        let ceiling = moved(Vec3::new(0.02, 0.0, 0.0), false, &[Vec3::NEG_Y]);
        assert_eq!(
            resolve_move(jump, &ceiling).velocity,
            Vec3::new(3.0, 0.0, 0.0)
        );
        // In the air a steep slope deflects the velocity along it instead of stopping it.
        let slid = resolve_move(
            Vec3::new(0.0, -4.0, 0.0),
            &moved(Vec3::ZERO, false, &[steep]),
        );
        assert!(slid.velocity.x < -1.0 && slid.velocity.y < 0.0, "{slid:?}");
        assert!(slid.velocity.dot(steep).abs() < 1e-4);
        // Walking under a ceiling sloping down ahead stops; a flat one never does.
        let sloped_ceiling = Vec3::new(-0.2, -0.98, 0.0).normalize();
        let under = resolve_move(planned, &moved(Vec3::ZERO, true, &[sloped_ceiling]));
        assert_eq!(under.velocity, Vec3::ZERO);
        let flat = resolve_move(planned, &moved(desired, true, &[Vec3::NEG_Y]));
        assert_eq!(flat.velocity, planned);
    }

    #[test]
    fn params_are_ron_loadable_and_validated() {
        assert!(MovementParams::default().validate().is_empty());
        let params: MovementParams = ferro_core::from_ron(
            "MovementParams(run_speed: 5.4, counter_strafe_stop: false)",
            "input/movement.ron",
        )
        .expect("ron");
        assert_eq!(params.run_speed, 5.4);
        assert!(!params.counter_strafe_stop);
        assert_eq!(params.friction, MovementParams::default().friction);
        let err =
            ferro_core::from_ron::<MovementParams>("(run_sped: 5.0)", "m.ron").expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("MovementParams.run_sped"));
        let bad = MovementParams {
            run_speed: 0.0,
            gravity: f32::NAN,
            ..MovementParams::default()
        };
        let fields: Vec<_> = bad.validate().into_iter().filter_map(|d| d.field).collect();
        assert_eq!(fields, ["run_speed", "gravity"]);
    }
}
