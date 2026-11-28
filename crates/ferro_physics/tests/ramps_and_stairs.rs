//! Steps and slopes with the whole movement pipeline of a tick (`plan_velocity` ->
//! `move_character` -> `resolve_move`, as `common::Player` drives it): walking and running keep
//! their horizontal speed up and down walkable ramps and ordinary stairs, also hugging a wall,
//! stay on the ground, and stop at slopes steeper than the limit.

mod common;

use common::{DT, FACE_X, Player, floor_world, static_box};
use ferro_core::math::{Quat, Vec3};
use ferro_physics::{
    Collider, ColliderShape, CollisionLayers, MoveInput, MovementParams, PhysicsWorld, Pose,
    RigidBody,
};

/// The climb starts here: the player has run up to full speed on the floor before it.
const CLIMB_START: f32 = 6.0;
/// Horizontal length of every climb, in meters.
const CLIMB_LENGTH: f32 = 2.4;
/// Where the landing at the top of a climb ends.
const LANDING_END: f32 = CLIMB_START + CLIMB_LENGTH + 4.0;
/// The player's body id.
const PLAYER: u64 = 100;

/// Builds a scene: the world and the height of the landing at the top of its climb.
type Scene = fn() -> (PhysicsWorld, f32);

/// A ramp of `degrees` rising along +X from `CLIMB_START` over `CLIMB_LENGTH`, then a flat
/// landing; returns the world and the height of the landing.
fn ramp_world(degrees: f32) -> (PhysicsWorld, f32) {
    let mut world = floor_world();
    let angle = degrees.to_radians();
    let rotation = Quat::from_rotation_z(angle);
    let half = Vec3::new(0.5 * CLIMB_LENGTH / angle.cos(), 0.1, 2.0);
    // The top face starts on the floor at CLIMB_START.
    let center = Vec3::new(CLIMB_START, 0.0, 0.0) + rotation * Vec3::new(half.x, -half.y, 0.0);
    world
        .add_body(
            2,
            Pose::new(center, rotation),
            &RigidBody::fixed(),
            &[Collider::new(ColliderShape::Box { half_extents: half })],
            CollisionLayers::world(),
        )
        .expect("ramp");
    let top = CLIMB_LENGTH * angle.tan();
    landing(&mut world, top);
    (world, top)
}

/// Eight 0.2 m steps with 0.3 m treads (separate boxes, as level geometry is usually built)
/// from `CLIMB_START`, then a landing; returns the world and the height of the landing.
fn stairs_world() -> (PhysicsWorld, f32) {
    let mut world = floor_world();
    let (rise, tread) = (0.2_f32, 0.3_f32);
    for step in 0..8_u16 {
        let height = rise * f32::from(step + 1);
        let x = CLIMB_START + tread * f32::from(step);
        static_box(
            &mut world,
            10 + u64::from(step),
            Vec3::new(x + 0.5 * tread, 0.5 * height, 0.0),
            Vec3::new(0.5 * tread, 0.5 * height, 2.0),
            CollisionLayers::world(),
        );
    }
    let top = 8.0 * rise;
    landing(&mut world, top);
    (world, top)
}

/// The stairs with a wall along their side: its face is at z = -1.5.
fn walled_stairs_world() -> (PhysicsWorld, f32) {
    let (mut world, top) = stairs_world();
    static_box(
        &mut world,
        4,
        Vec3::new(CLIMB_START, 2.0, -1.75),
        Vec3::new(CLIMB_START + 1.0, 2.0, 0.25),
        CollisionLayers::world(),
    );
    (world, top)
}

/// A flat block 4 m long whose top, at `top`, starts where the climb ends.
fn landing(world: &mut PhysicsWorld, top: f32) {
    static_box(
        world,
        3,
        Vec3::new(CLIMB_START + CLIMB_LENGTH + 2.0, 0.5 * top, 0.0),
        Vec3::new(2.0, 0.5 * top, 2.0),
        CollisionLayers::world(),
    );
}

/// How a run went.
#[derive(Debug)]
struct Run {
    /// Seconds to cross the climb horizontally (from `CLIMB_START` to its end, either way).
    seconds: f32,
    /// Ticks spent off the ground.
    airborne_ticks: u32,
    /// Feet at the end of the run.
    end: Vec3,
    /// Horizontal speed at the end of the run, m/s.
    end_speed: f32,
}

/// Holds forward (walking or running) from `feet` facing `yaw` until `done(x)`.
fn run(
    mut world: PhysicsWorld,
    walk: bool,
    feet: Vec3,
    yaw: f32,
    done: impl Fn(f32) -> bool,
) -> Run {
    let mut player = Player::spawn(&mut world, PLAYER, feet);
    let input = MoveInput {
        forward: 1.0,
        walk,
        ..MoveInput::default()
    };
    let mut crossed = [None, None];
    let mut airborne_ticks = 0;
    let mut previous = feet.x;
    for tick in 0..1280_u16 {
        player.tick(&mut world, &input, yaw);
        world.step(DT).expect("step");
        if !player.state.grounded {
            airborne_ticks += 1;
        }
        let x = world.pose(PLAYER).expect("pose").translation.x;
        for (edge, at) in [CLIMB_START, CLIMB_START + CLIMB_LENGTH]
            .into_iter()
            .zip(&mut crossed)
        {
            if at.is_none() && (previous < edge) != (x < edge) {
                *at = Some(tick);
            }
        }
        previous = x;
        if done(x) {
            break;
        }
    }
    let seconds = match crossed {
        [Some(a), Some(b)] => f32::from(a.abs_diff(b)) * DT,
        _ => f32::INFINITY,
    };
    let velocity = player.state.velocity;
    Run {
        seconds,
        airborne_ticks,
        end: world.pose(PLAYER).expect("pose").translation,
        end_speed: Vec3::new(velocity.x, 0.0, velocity.z).length(),
    }
}

/// Walking and running from `feet` facing `yaw` up the climb built by `scene`: it takes at
/// most 10% longer than covering its length on flat ground, the player never leaves the
/// ground, and it ends on the landing at full speed.
fn assert_climbs(scene: Scene, feet: Vec3, yaw: f32, what: &str) {
    let params = MovementParams::default();
    for (walk, speed) in [(true, params.walk_speed), (false, params.run_speed)] {
        let (world, top) = scene();
        let climb = run(world, walk, feet, yaw, |x| {
            x >= CLIMB_START + CLIMB_LENGTH + 1.0
        });
        let ideal = CLIMB_LENGTH / speed;
        println!("{what} at {speed} m/s: {climb:?}, flat ground {ideal:.3} s");
        assert!(
            climb.seconds <= 1.1 * ideal,
            "{what} at {speed} m/s took {:.3} s, flat ground {ideal:.3} s",
            climb.seconds
        );
        assert_eq!(
            climb.airborne_ticks, 0,
            "{what} at {speed} m/s left the ground"
        );
        assert!(
            (climb.end.y - top).abs() < 0.01,
            "{what} at {speed} m/s ends on the landing: {}",
            climb.end
        );
        assert!(
            climb.end_speed >= speed - 0.01,
            "{what} at {speed} m/s: full speed after the climb: {}",
            climb.end_speed
        );
    }
}

#[test]
fn walking_and_running_up_a_20_degree_ramp_keep_their_speed() {
    assert_climbs(|| ramp_world(20.0), Vec3::ZERO, FACE_X, "20° ramp");
}

#[test]
fn walking_and_running_up_a_40_degree_ramp_keep_their_speed() {
    assert_climbs(|| ramp_world(40.0), Vec3::ZERO, FACE_X, "40° ramp");
}

#[test]
fn walking_and_running_up_stairs_keep_their_speed() {
    assert_climbs(stairs_world, Vec3::ZERO, FACE_X, "8 steps of 0.2 x 0.3 m");
}

#[test]
fn hugging_a_side_wall_climbs_stairs_just_as_fast() {
    // Against the wall (capsule radius 0.3 + skin), steering 8.6° into it: the vertical casts
    // of the step pass graze the wall all the way up.
    let against_the_wall = Vec3::new(0.0, 0.0, -1.5 + 0.31);
    assert_climbs(
        walled_stairs_world,
        against_the_wall,
        FACE_X + 0.15,
        "stairs along a wall",
    );
}

#[test]
fn walking_and_running_down_stairs_and_ramps_stay_on_the_ground() {
    let params = MovementParams::default();
    let scenes: [(&str, Scene); 2] = [
        ("40° ramp", || ramp_world(40.0)),
        ("8 steps of 0.2 x 0.3 m", stairs_world),
    ];
    for (what, scene) in scenes {
        for (walk, speed) in [(true, params.walk_speed), (false, params.run_speed)] {
            let (world, top) = scene();
            // From the far end of the landing, facing -X.
            let feet = Vec3::new(LANDING_END - 0.5, top, 0.0);
            let descent = run(world, walk, feet, FACE_X + std::f32::consts::PI, |x| {
                x <= CLIMB_START - 1.0
            });
            println!("down the {what} at {speed} m/s: {descent:?}");
            assert_eq!(descent.airborne_ticks, 0, "{what} at {speed} m/s");
            assert!(descent.end.y.abs() < 1e-3, "{what}: on the floor");
            assert!(
                (descent.end_speed - speed).abs() < 0.01,
                "{what} at {speed} m/s: full speed at the bottom: {}",
                descent.end_speed
            );
            assert!(
                descent.seconds <= 1.1 * CLIMB_LENGTH / speed,
                "{what} at {speed} m/s took {:.3} s",
                descent.seconds
            );
        }
    }
}

#[test]
fn ramps_steeper_than_the_limit_stop_the_player() {
    for degrees in [46.0_f32, 60.0] {
        for walk in [true, false] {
            let (world, _) = ramp_world(degrees);
            let blocked = run(world, walk, Vec3::ZERO, FACE_X, |_| false);
            assert!(
                blocked.end.x < CLIMB_START && blocked.end.y < 0.05,
                "{degrees}° ramp, walk {walk}: stopped at its foot, {}",
                blocked.end
            );
            assert!(
                blocked.end_speed < 0.01,
                "{degrees}° ramp, walk {walk}: no speed left into it: {}",
                blocked.end_speed
            );
            assert_eq!(blocked.airborne_ticks, 0, "{degrees}° ramp, walk {walk}");
        }
    }
}
