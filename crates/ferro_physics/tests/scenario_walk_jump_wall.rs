//! M5 definition of done (design §11): "the player walks, jumps, stops against a wall", with the
//! character controller and the movement model together, at the 128 Hz tick.

mod common;

use common::{DT, FACE_X, Player, floor_world, static_box};
use ferro_core::math::Vec3;
use ferro_physics::{CharacterController, CollisionLayers, MoveInput};

/// One tick of the recorded trace.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    feet: Vec3,
    velocity: Vec3,
    grounded: bool,
}

const JUMP_TICK: usize = 96;
const TICKS: usize = 5 * 128;
/// The wall's face (towards the player) is at this x.
const WALL_FACE: f32 = 14.0;

fn run() -> Vec<Sample> {
    let mut world = floor_world();
    static_box(
        &mut world,
        2,
        Vec3::new(WALL_FACE + 0.5, 2.0, 0.0),
        Vec3::new(0.5, 2.0, 5.0),
        CollisionLayers::world(),
    );
    let mut player = Player::spawn(&mut world, 10, Vec3::ZERO);
    let mut trace = Vec::with_capacity(TICKS);
    for tick in 0..TICKS {
        let input = MoveInput {
            forward: 1.0,
            jump: tick == JUMP_TICK,
            ..MoveInput::default()
        };
        player.tick(&mut world, &input, FACE_X);
        world.step(DT).expect("step");
        trace.push(Sample {
            feet: world.pose(player.id).expect("player pose").translation,
            velocity: player.state.velocity,
            grounded: player.state.grounded,
        });
    }
    trace
}

#[test]
fn the_player_walks_jumps_and_stops_against_a_wall() {
    let trace = run();
    let params = ferro_physics::MovementParams::default();
    let radius = CharacterController::default().radius;

    // Walks: grounded on the floor, up to the run speed, straight along +X.
    let walking = &trace[..JUMP_TICK];
    assert!(walking.iter().all(|s| s.grounded && s.feet.y.abs() < 1e-3));
    let before_jump = trace[JUMP_TICK - 1];
    assert!(
        (before_jump.velocity.x - params.run_speed).abs() < 0.05,
        "running at {}",
        before_jump.velocity.x
    );
    assert!(
        trace.iter().all(|s| s.feet.z.abs() < 0.01),
        "no sideways drift"
    );

    // Jumps: leaves the ground, rises about a meter, lands back on the floor at full speed.
    let airborne: Vec<_> = trace[JUMP_TICK..]
        .iter()
        .take_while(|s| !s.grounded)
        .collect();
    let airtime = airborne.len() as f32 * DT;
    assert!((0.65..0.85).contains(&airtime), "airtime {airtime} s");
    let apex = airborne.iter().map(|s| s.feet.y).fold(0.0, f32::max);
    assert!((0.95..1.15).contains(&apex), "apex {apex} m");
    // Grounded within the ground tolerance, then snapped onto the floor on the next tick.
    let landing = trace[JUMP_TICK + airborne.len()];
    assert!(
        landing.grounded && landing.feet.y < 0.06,
        "landed: {landing:?}"
    );
    let settled_on_floor = trace[JUMP_TICK + airborne.len() + 1];
    assert!(settled_on_floor.feet.y.abs() < 1e-3, "{settled_on_floor:?}");
    assert!(
        landing.feet.x < WALL_FACE - radius - 1.0,
        "landed before the wall"
    );
    assert!(
        (landing.velocity.x - params.run_speed).abs() < 0.1,
        "air control keeps the speed: {}",
        landing.velocity.x
    );

    // Stops against the wall: never inside it, then still, grounded, with no speed into it.
    let limit = WALL_FACE - radius;
    assert!(
        trace.iter().all(|s| s.feet.x <= limit),
        "never inside the wall"
    );
    let last = trace[TICKS - 1];
    assert!(
        limit - last.feet.x < 0.02,
        "against the wall: {}",
        last.feet.x
    );
    assert!(last.grounded && last.feet.y.abs() < 1e-3);
    assert!(last.velocity.x.abs() < 0.1, "stopped: {}", last.velocity.x);
    let settled = &trace[TICKS - 128..];
    let spread = settled.iter().map(|s| s.feet.x).fold(f32::MIN, f32::max)
        - settled.iter().map(|s| s.feet.x).fold(f32::MAX, f32::min);
    assert!(spread < 1e-3, "no jitter against the wall: {spread} m");
}

#[test]
fn the_scenario_replays_bit_for_bit() {
    assert_eq!(run(), run());
}
