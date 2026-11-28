//! M5 definition of done (design §11) on the ECS (ADR-0042): "the player walks, jumps, stops
//! against a wall", with components, the physics systems and the tick protocol of ADR-0013. The
//! same scene on the id-based API (ADR-0040) gives a bitwise identical trace.

mod common;

use common::DT;
use common::ecs::{FACE_X_DEGREES, Sim, character, floor, set_intent, static_box};
use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_ecs::{Name, World};
use ferro_physics::{
    CharacterController, Collider, ColliderShape, CollisionLayers, MoveIntent, MoveState,
    MovementParams, PhysicsWorld, movement,
};

/// One tick of the recorded trace.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    feet: Vec3,
    velocity: Vec3,
    grounded: bool,
}

const JUMP_TICK: u64 = 96;
const TICKS: u64 = 5 * 128;
/// The wall's face (towards the player) is at this x.
const WALL_FACE: f32 = 14.0;
const WALL_CENTER: Vec3 = Vec3::new(WALL_FACE + 0.5, 2.0, 0.0);
const WALL_HALF: Vec3 = Vec3::new(0.5, 2.0, 5.0);

/// The intent of `tick`: run towards +X, jump once.
fn intent(tick: u64) -> MoveIntent {
    MoveIntent {
        forward: 1.0,
        jump: tick == JUMP_TICK,
        yaw_degrees: FACE_X_DEGREES,
        ..MoveIntent::default()
    }
}

/// The scene as entities, run through the physics systems.
fn run_ecs() -> Vec<Sample> {
    run_ecs_with(|_, _| {})
}

/// [`run_ecs`] with more gameplay at every tick.
fn run_ecs_with(more: impl Fn(&mut World, u64)) -> Vec<Sample> {
    let mut sim = Sim::new();
    floor(&mut sim.world);
    static_box(&mut sim.world, "wall", WALL_CENTER, WALL_HALF);
    let player = character(
        &mut sim.world,
        "player",
        Vec3::ZERO,
        CollisionLayers::player(),
    );
    let mut trace = Vec::new();
    for _ in 0..TICKS {
        let tick = sim.tick_index();
        // The `Input` phase: the input bridge writes the intent of the tick.
        sim.tick(|world| {
            set_intent(world, player, intent(tick));
            more(world, tick);
        });
        let state = *sim.world.get::<MoveState>(player).expect("move state");
        trace.push(Sample {
            feet: sim.position("player"),
            velocity: state.velocity,
            grounded: state.grounded,
        });
    }
    trace
}

/// The same scene on the id-based API, with the same calls in the same order.
fn run_direct() -> Vec<Sample> {
    let mut world = PhysicsWorld::default();
    common::static_box(
        &mut world,
        1,
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(20.0, 0.5, 20.0),
        CollisionLayers::world(),
    );
    common::static_box(
        &mut world,
        2,
        WALL_CENTER,
        WALL_HALF,
        CollisionLayers::world(),
    );
    world
        .add_character(
            3,
            Vec3::ZERO,
            &CharacterController::default(),
            CollisionLayers::player(),
        )
        .expect("player");
    let params = MovementParams::default();
    let mut state = MoveState::default();
    let mut trace = Vec::new();
    for tick in 0..TICKS {
        let intent = intent(tick);
        let planned = movement::plan_velocity(state, &intent.input(), intent.yaw(), &params, DT);
        let moved = world.move_character(3, planned * DT, DT).expect("move");
        state = movement::resolve_move(planned, &moved);
        world.step(DT).expect("step");
        trace.push(Sample {
            feet: world.pose(3).expect("pose").translation,
            velocity: state.velocity,
            grounded: state.grounded,
        });
    }
    trace
}

#[test]
fn the_player_walks_jumps_and_stops_against_a_wall() {
    let trace = run_ecs();
    let params = MovementParams::default();
    let radius = CharacterController::default().radius;
    let jump = JUMP_TICK as usize;

    // Walks: grounded on the floor, up to the run speed, straight along +X.
    let walking = &trace[..jump];
    assert!(walking.iter().all(|s| s.grounded && s.feet.y.abs() < 1e-3));
    let before_jump = trace[jump - 1];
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
    let airborne: Vec<_> = trace[jump..].iter().take_while(|s| !s.grounded).collect();
    let airtime = airborne.len() as f32 * DT;
    assert!((0.65..0.85).contains(&airtime), "airtime {airtime} s");
    let apex = airborne.iter().map(|s| s.feet.y).fold(0.0, f32::max);
    assert!((0.95..1.15).contains(&apex), "apex {apex} m");
    let landing = trace[jump + airborne.len()];
    assert!(
        landing.grounded && landing.feet.y < 0.06,
        "landed: {landing:?}"
    );
    let settled_on_floor = trace[jump + airborne.len() + 1];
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
    let reached = trace
        .iter()
        .position(|s| limit - s.feet.x < 0.02)
        .expect("the player reaches the wall");
    let last = trace[trace.len() - 1];
    assert!(
        reached < trace.len() - 128,
        "at the wall before the last second"
    );
    assert!(last.grounded && last.feet.y.abs() < 1e-3);
    assert!(last.velocity.x.abs() < 0.1, "stopped: {}", last.velocity.x);
    let settled = &trace[reached..];
    let spread = settled.iter().map(|s| s.feet.x).fold(f32::MIN, f32::max)
        - settled.iter().map(|s| s.feet.x).fold(f32::MAX, f32::min);
    assert!(spread < 1e-3, "no jitter against the wall: {spread} m");
}

#[test]
fn spawns_and_despawns_elsewhere_never_change_the_run() {
    // Each one is a structural change, applied by a refresh at the first character move of the
    // next tick: the player's run, ground contact included, must not notice (ADR-0042). Spawns
    // and despawns go on different ticks: a tick that only adds bodies is the one rapier 0.36.1
    // could leave without a query tree.
    let plain = run_ecs();
    for period in [7, 13, 29] {
        let busy = run_ecs_with(|world, tick| {
            let wave = tick / period;
            if tick.is_multiple_of(period) {
                world.commands().spawn((
                    Name::new(format!("far_{wave}")),
                    Transform::from_translation(Vec3::new(-15.0, 0.5, 15.0 - wave as f32 * 0.1)),
                    Collider::new(ColliderShape::Box {
                        half_extents: Vec3::splat(0.5),
                    }),
                ));
            } else if tick % period == period / 2
                && let Some(old) = wave
                    .checked_sub(2)
                    .and_then(|old| world.find_by_name(&format!("far_{old}")))
            {
                world.commands().despawn(old);
            }
        });
        if let Some(tick) = plain.iter().zip(&busy).position(|(a, b)| a != b) {
            panic!(
                "a spawn every {period} ticks changes tick {tick}: {:?} vs {:?}",
                plain[tick], busy[tick]
            );
        }
    }
}

#[test]
fn the_ecs_adds_nothing_to_the_id_based_scenario() {
    let ecs = run_ecs();
    let direct = run_direct();
    if let Some(tick) = ecs.iter().zip(&direct).position(|(a, b)| a != b) {
        panic!(
            "the ECS run differs at tick {tick}: {:?} vs {:?}",
            ecs[tick], direct[tick]
        );
    }
    assert_eq!(ecs.len(), direct.len());
}
