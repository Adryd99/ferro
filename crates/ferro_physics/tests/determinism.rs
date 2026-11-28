//! Determinism (design §4, CLAUDE.md): the same setup stepped N times twice gives bitwise
//! identical poses at every tick, hashed with xxh3; queries never change the simulation.
//!
//! The test prints the final hashes (`cargo test -p ferro_physics --test determinism --
//! --nocapture`) so runs on different platforms can be compared; cross-platform equality is
//! not required by the design (§1 non-goals).

mod common;

use common::{DT, FACE_X, Player, floor_world, static_box};
use ferro_core::math::{Quat, Vec3};
use ferro_physics::{
    Collider, ColliderShape, CollisionLayers, Hitbox, Hitboxes, HitscanTarget, Layer, LayerMask,
    MoveInput, PhysicsWorld, Pose, PrimitiveShape, QueryFilter, Ray, RigidBody,
};
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

const TICKS: u32 = 1200;
const PLAYER: u64 = 100;
const PLATFORM: u64 = 50;

/// A small arena: floor, two walls, a stack of boxes, thrown balls, a moving kinematic
/// platform and a player running a scripted route through the boxes.
fn build() -> (PhysicsWorld, Player) {
    let mut world = floor_world();
    static_box(
        &mut world,
        2,
        Vec3::new(8.5, 1.5, 0.0),
        Vec3::new(0.5, 1.5, 8.0),
        CollisionLayers::world(),
    );
    static_box(
        &mut world,
        3,
        Vec3::new(0.0, 1.5, -8.5),
        Vec3::new(8.0, 1.5, 0.5),
        CollisionLayers::world(),
    );
    let crate_box = Collider::new(ColliderShape::Box {
        half_extents: Vec3::splat(0.25),
    });
    for level in 0..4_u32 {
        for column in 0..(4 - level) {
            let id = 10 + u64::from(level * 4 + column);
            let x = 3.0 + column as f32 * 0.52 + level as f32 * 0.26;
            let pose = Pose::new(
                Vec3::new(x, 0.25 + level as f32 * 0.5, -1.0),
                Quat::from_rotation_y(0.01 * column as f32),
            );
            world
                .add_body(
                    id,
                    pose,
                    &RigidBody::dynamic(),
                    std::slice::from_ref(&crate_box),
                    CollisionLayers::debris(),
                )
                .expect("crate");
        }
    }
    let ball = Collider {
        restitution: 0.4,
        ..Collider::new(ColliderShape::Sphere { radius: 0.2 })
    };
    for index in 0..4_u32 {
        let id = 30 + u64::from(index);
        let pose = Pose::from_translation(Vec3::new(
            -4.0 + index as f32,
            2.0 + index as f32 * 0.5,
            2.0,
        ));
        world
            .add_body(
                id,
                pose,
                &RigidBody::dynamic(),
                std::slice::from_ref(&ball),
                CollisionLayers::debris(),
            )
            .expect("ball");
        world
            .set_linear_velocity(id, Vec3::new(3.0, 1.0, -2.0 + index as f32))
            .expect("throw");
    }
    world
        .add_body(
            PLATFORM,
            Pose::from_translation(Vec3::new(-3.0, 0.1, -4.0)),
            &RigidBody::kinematic(),
            &[Collider::new(ColliderShape::Box {
                half_extents: Vec3::new(1.0, 0.1, 1.0),
            })],
            CollisionLayers::world(),
        )
        .expect("platform");
    let player = Player::spawn(&mut world, PLAYER, Vec3::new(-6.0, 0.0, 0.0));
    (world, player)
}

/// The scripted input of `tick`: run through the crates, strafe and jump, counter-strafe,
/// then walk while sweeping the view. Only arithmetic: no transcendental functions here.
fn input(tick: u32) -> (MoveInput, f32) {
    let forward = MoveInput {
        forward: 1.0,
        ..MoveInput::default()
    };
    match tick {
        // Straight at the crate stack (slightly towards -Z).
        0..256 => (forward, FACE_X + 0.1),
        256..512 => (
            MoveInput {
                right: 0.7,
                jump: tick == 300 || tick == 420,
                ..forward
            },
            FACE_X + 1.2,
        ),
        512..640 => (
            MoveInput {
                forward: -1.0,
                ..MoveInput::default()
            },
            FACE_X + 1.2,
        ),
        _ => (
            MoveInput {
                walk: true,
                ..forward
            },
            FACE_X + 0.004 * (tick % 600) as f32 - 1.2,
        ),
    }
}

/// Triangle wave in [-1, 1] with a period of 256 ticks.
fn triangle(tick: u32) -> f32 {
    let t = (tick % 256) as f32 / 64.0;
    if t < 2.0 { t - 1.0 } else { 3.0 - t }
}

fn hash_world(world: &PhysicsWorld, extra: &[f32]) -> u64 {
    let mut hasher = Xxh3::new();
    for (id, pose) in world.poses() {
        hasher.update(&id.to_le_bytes());
        for value in pose
            .translation
            .to_array()
            .into_iter()
            .chain(pose.rotation.to_array())
        {
            hasher.update(&value.to_bits().to_le_bytes());
        }
    }
    for value in extra {
        hasher.update(&value.to_bits().to_le_bytes());
    }
    hasher.digest()
}

/// What a run produced.
struct Run {
    /// One state hash per tick.
    hashes: Vec<u64>,
    /// Hash of every query result (only with `probe`).
    queries: u64,
    /// Poses after the last tick, in id order.
    end: Vec<(u64, Pose)>,
}

/// Runs the scene and hashes the state at every tick. With `probe`, every tick also runs
/// raycast_all, overlap, shapecast and hitscan, whose results are hashed separately.
fn run(probe: bool) -> Run {
    let (mut world, mut player) = build();
    let hitboxes = Hitboxes {
        parts: vec![Hitbox {
            name: "head".to_owned(),
            shape: PrimitiveShape::Sphere { radius: 0.15 },
            offset: Pose::from_translation(Vec3::new(0.0, 1.6, 0.0)),
            damage_multiplier: 4.0,
        }],
    };
    let mut hashes = Vec::with_capacity(TICKS as usize);
    let mut query_hasher = Xxh3::new();
    for tick in 0..TICKS {
        let (move_input, yaw) = input(tick);
        player.tick(&mut world, &move_input, yaw);
        world
            .set_kinematic_target(
                PLATFORM,
                Pose::from_translation(Vec3::new(-3.0 + 2.0 * triangle(tick), 0.1, -4.0)),
            )
            .expect("platform target");
        if probe {
            let eye = world.pose(PLAYER).expect("player").translation + Vec3::Y * 1.6;
            let ray = Ray::new(eye, Quat::from_rotation_y(yaw) * Vec3::NEG_Z);
            let everything = QueryFilter::default().excluding(PLAYER);
            for hit in world.raycast_all(ray, 50.0, &everything) {
                query_hasher.update(&hit.id.to_le_bytes());
                query_hasher.update(&hit.distance.to_bits().to_le_bytes());
            }
            let around = world.overlap(
                &PrimitiveShape::Sphere { radius: 2.0 },
                Pose::from_translation(eye),
                &everything,
            );
            for id in around {
                query_hasher.update(&id.to_le_bytes());
            }
            if let Some(hit) = world.shapecast(
                &PrimitiveShape::Sphere { radius: 0.3 },
                Pose::from_translation(eye),
                ray.direction,
                20.0,
                &everything,
            ) {
                query_hasher.update(&hit.distance.to_bits().to_le_bytes());
            }
            let target = HitscanTarget {
                id: 999,
                pose: Pose::from_translation(Vec3::new(6.0, 0.0, 0.0)),
                hitboxes: &hitboxes,
            };
            let shot = world.hitscan(
                ray,
                100.0,
                &QueryFilter::new(LayerMask::from_layers(&[Layer::World, Layer::Hitbox]))
                    .excluding(PLAYER),
                &[target],
            );
            query_hasher.update(&shot.map_or(-1.0, |s| s.distance()).to_bits().to_le_bytes());
        }
        world.step(DT).expect("step");
        let velocity = player.state.velocity.to_array();
        hashes.push(hash_world(&world, &velocity));
    }
    Run {
        hashes,
        queries: query_hasher.digest(),
        end: world.poses().collect(),
    }
}

fn chain(hashes: &[u64]) -> u64 {
    let bytes: Vec<u8> = hashes.iter().flat_map(|h| h.to_le_bytes()).collect();
    xxh3_64(&bytes)
}

#[test]
fn same_setup_gives_bitwise_identical_ticks() {
    let first = run(true);
    let second = run(true);
    assert_eq!(first.hashes.len(), TICKS as usize);
    if let Some(tick) = first
        .hashes
        .iter()
        .zip(&second.hashes)
        .position(|(a, b)| a != b)
    {
        panic!("runs diverge at tick {tick}");
    }
    assert_eq!(first.queries, second.queries, "query results differ");
    assert_eq!(first.end, second.end);
    println!(
        "physics determinism: ticks={TICKS} final=0x{:016x} chain=0x{:016x} queries=0x{:016x}",
        first.hashes[first.hashes.len() - 1],
        chain(&first.hashes),
        first.queries
    );
}

#[test]
fn queries_never_change_the_simulation() {
    assert_eq!(chain(&run(true).hashes), chain(&run(false).hashes));
}

#[test]
fn the_scene_actually_moves() {
    // Guard against a determinism test that passes because nothing happens.
    let (world, _) = build();
    let start: Vec<_> = world.poses().collect();
    let end = run(false).end;
    assert_eq!(start.len(), end.len());
    let moved: Vec<u64> = start
        .iter()
        .zip(&end)
        .filter(|((_, a), (_, b))| a.translation.distance(b.translation) > 0.05)
        .map(|((id, _), _)| *id)
        .collect();
    for id in [30, 31, 32, 33, PLAYER, PLATFORM] {
        assert!(moved.contains(&id), "body {id} moved: {moved:?}");
    }
    assert!(
        moved.iter().any(|id| (10..20).contains(id)),
        "the player knocks crates over: {moved:?}"
    );
}
