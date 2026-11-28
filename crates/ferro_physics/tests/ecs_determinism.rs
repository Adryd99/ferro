//! Determinism of the physics in the ECS (design §4, ADR-0042): the same scene run twice through
//! the tick protocol gives the same state hash (ADR-0011) at every tick, with structural changes
//! in the middle of the run made the way gameplay makes them: despawns and spawns through
//! commands, teleports, new layers, colliders and controllers. Gameplay queries never change the
//! simulation.
//!
//! The test prints the final and chained hashes (`cargo test -p ferro_physics --test
//! ecs_determinism -- --nocapture`) to compare platforms: the simulated path uses only glam and
//! libm math (rapier's `enhanced-determinism`), so Windows and Linux give the same hashes.

mod common;

use common::ecs::{FACE_X_DEGREES, Sim, bot_hitboxes, character, floor, static_box};
use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use ferro_ecs::{Entity, Name, World};
use ferro_physics::ecs::{self};
use ferro_physics::{
    BodyVelocity, CharacterController, Collider, ColliderShape, CollisionLayers, Layer, LayerMask,
    MoveIntent, MoveState, Pose, PrimitiveShape, QueryFilter, Ray, RigidBody,
};
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

const TICKS: u64 = 1200;
const DESPAWN_CRATE: u64 = 150;
const SPAWN_BALL: u64 = 200;
const TELEPORT_BALL: u64 = 300;
const NEW_LAYERS: u64 = 350;
const NEW_COLLIDER: u64 = 400;
const SPAWN_BOT: u64 = 450;
const DESPAWN_WALL: u64 = 600;
const NEW_CONTROLLER: u64 = 800;
const DESPAWN_BOT: u64 = 1000;
const RESPAWN_PLAYER: u64 = 1100;

fn ball() -> Collider {
    Collider {
        restitution: 0.4,
        ..Collider::new(ColliderShape::Sphere { radius: 0.2 })
    }
}

fn dynamic(name: String, pose: Pose, collider: Collider, velocity: Vec3) -> impl ferro_ecs::Bundle {
    (
        Name::new(name),
        Transform {
            translation: pose.translation,
            rotation: pose.rotation,
            scale: Vec3::ONE,
        },
        RigidBody::dynamic(),
        collider,
        CollisionLayers::debris(),
        BodyVelocity {
            linear: velocity,
            angular: Vec3::ZERO,
        },
    )
}

/// A small arena: floor, two walls, a stack of crates, thrown balls, a kinematic platform the
/// gameplay moves, and the player.
fn build() -> Sim {
    let mut sim = Sim::new();
    let world = &mut sim.world;
    floor(world);
    static_box(
        world,
        "wall_east",
        Vec3::new(8.5, 1.5, 0.0),
        Vec3::new(0.5, 1.5, 8.0),
    );
    static_box(
        world,
        "wall_north",
        Vec3::new(0.0, 1.5, -8.5),
        Vec3::new(8.0, 1.5, 0.5),
    );
    let crate_box = Collider::new(ColliderShape::Box {
        half_extents: Vec3::splat(0.25),
    });
    for level in 0..4_u32 {
        for column in 0..(4 - level) {
            let index = level * 4 + column;
            let x = 3.0 + column as f32 * 0.52 + level as f32 * 0.26;
            let pose = Pose::new(
                Vec3::new(x, 0.25 + level as f32 * 0.5, -1.0),
                Quat::from_rotation_y(0.01 * column as f32),
            );
            world
                .spawn(dynamic(
                    format!("crate_{index}"),
                    pose,
                    crate_box.clone(),
                    Vec3::ZERO,
                ))
                .expect("crate");
        }
    }
    for index in 0..4_u32 {
        let start = Vec3::new(-4.0 + index as f32, 2.0 + index as f32 * 0.5, 2.0);
        let throw = Vec3::new(3.0, 1.0, -2.0 + index as f32);
        world
            .spawn(dynamic(
                format!("ball_{index}"),
                Pose::from_translation(start),
                ball(),
                throw,
            ))
            .expect("ball");
    }
    world
        .spawn((
            Name::new("platform"),
            Transform::from_translation(Vec3::new(-3.0, 0.1, -4.0)),
            RigidBody::kinematic(),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::new(1.0, 0.1, 1.0),
            }),
        ))
        .expect("platform");
    character(
        world,
        "player",
        Vec3::new(-6.0, 0.0, 0.0),
        CollisionLayers::player(),
    );
    sim
}

/// Triangle wave in [-1, 1] with a period of 256 ticks.
fn triangle(tick: u64) -> f32 {
    let t = (tick % 256) as f32 / 64.0;
    if t < 2.0 { t - 1.0 } else { 3.0 - t }
}

/// The scripted intent of the player: run through the crates, strafe and jump, back off, then
/// walk while sweeping the view. Only arithmetic here.
fn player_intent(tick: u64) -> MoveIntent {
    let run = MoveIntent {
        forward: 1.0,
        yaw_degrees: FACE_X_DEGREES + 5.0,
        ..MoveIntent::default()
    };
    match tick {
        0..256 => run,
        256..512 => MoveIntent {
            right: 0.7,
            jump: tick == 300 || tick == 420,
            yaw_degrees: FACE_X_DEGREES + 70.0,
            ..run
        },
        512..640 => MoveIntent {
            forward: -1.0,
            yaw_degrees: FACE_X_DEGREES + 70.0,
            ..MoveIntent::default()
        },
        _ => MoveIntent {
            walk: true,
            yaw_degrees: FACE_X_DEGREES + 0.25 * (tick % 600) as f32 - 70.0,
            ..run
        },
    }
}

fn find(world: &World, name: &str) -> Entity {
    world
        .find_by_name(name)
        .unwrap_or_else(|| panic!("no entity called {name}"))
}

/// The `Input` and `Gameplay` systems of the scene for `tick`: intents, the platform's path and
/// the structural changes, made as gameplay makes them.
fn gameplay(world: &mut World, tick: u64) {
    let player = find(world, "player");
    *world.get_mut::<MoveIntent>(player).expect("intent") = player_intent(tick);
    // While it exists, the bot jiggle-peeks: strafing left and right.
    if let Some(bot) = world.find_by_name("bot") {
        let right = if (tick / 48).is_multiple_of(2) {
            1.0
        } else {
            -1.0
        };
        *world.get_mut::<MoveIntent>(bot).expect("bot intent") = MoveIntent {
            right,
            ..MoveIntent::default()
        };
    }
    let platform = find(world, "platform");
    world
        .get_mut::<Transform>(platform)
        .expect("platform")
        .translation = Vec3::new(-3.0 + 2.0 * triangle(tick), 0.1, -4.0);
    match tick {
        DESPAWN_CRATE => world.commands().despawn(find(world, "crate_3")),
        SPAWN_BALL => world.commands().spawn(dynamic(
            "ball_new".to_owned(),
            Pose::from_translation(Vec3::new(2.0, 3.0, 3.0)),
            ball(),
            Vec3::new(-1.0, 0.0, 0.5),
        )),
        TELEPORT_BALL => {
            let ball = find(world, "ball_1");
            let transform = &mut *world.get_mut::<Transform>(ball).expect("ball");
            transform.translation = Vec3::new(0.0, 2.5, -3.0);
            transform.rotation = Quat::from_rotation_z(0.3);
        }
        // The ball becomes level geometry: the characters now walk into it.
        NEW_LAYERS => {
            let ball = find(world, "ball_2");
            world.commands().insert(ball, CollisionLayers::world());
        }
        NEW_COLLIDER => {
            let ball = find(world, "ball_3");
            *world.get_mut::<Collider>(ball).expect("collider") =
                Collider::new(ColliderShape::Box {
                    half_extents: Vec3::splat(0.2),
                });
        }
        SPAWN_BOT => world.commands().spawn((
            Name::new("bot"),
            Transform::from_translation(Vec3::new(4.0, 0.0, 3.0)),
            CharacterController::default(),
            CollisionLayers::bot(),
            MoveIntent {
                right: -1.0,
                yaw_degrees: 0.0,
                ..MoveIntent::default()
            },
            bot_hitboxes(),
        )),
        DESPAWN_WALL => world.commands().despawn(find(world, "wall_north")),
        NEW_CONTROLLER => {
            world
                .get_mut::<CharacterController>(player)
                .expect("controller")
                .radius = 0.28;
        }
        DESPAWN_BOT => world.commands().despawn(find(world, "bot")),
        RESPAWN_PLAYER => {
            world
                .get_mut::<Transform>(player)
                .expect("player")
                .translation = Vec3::new(-6.0, 0.0, 6.0);
        }
        _ => {}
    }
}

/// Gameplay queries of one tick, hashed: they must never change the simulation.
fn probe(world: &World, hasher: &mut Xxh3) {
    let player = find(world, "player");
    let eye = world
        .get::<Transform>(player)
        .map(|t| t.translation + Vec3::Y * 1.6)
        .expect("player");
    let yaw = world
        .get::<MoveIntent>(player)
        .map(|intent| intent.yaw())
        .expect("intent");
    let ray = Ray::new(eye, Quat::from_rotation_y(yaw) * Vec3::NEG_Z);
    let everything = QueryFilter::default().excluding_entity(player);
    for (entity, hit) in ecs::raycast_all(world, ray, 50.0, &everything) {
        hasher.update(&ecs::body_id(entity).to_le_bytes());
        hasher.update(&hit.distance.to_bits().to_le_bytes());
    }
    let sphere = PrimitiveShape::Sphere { radius: 2.0 };
    for entity in ecs::overlap(world, &sphere, Pose::from_translation(eye), &everything) {
        hasher.update(&ecs::body_id(entity).to_le_bytes());
    }
    if let Some((_, hit)) = ecs::shapecast(
        world,
        &PrimitiveShape::Sphere { radius: 0.3 },
        Pose::from_translation(eye),
        ray.direction,
        20.0,
        &everything,
    ) {
        hasher.update(&hit.distance.to_bits().to_le_bytes());
    }
    let shots = QueryFilter::new(LayerMask::from_layers(&[Layer::World, Layer::Hitbox]))
        .excluding_entity(player);
    let shot = ecs::hitscan_at_transforms(world, ray, 100.0, &shots);
    hasher.update(
        &shot
            .map_or(-1.0, |(_, s)| s.distance())
            .to_bits()
            .to_le_bytes(),
    );
}

/// What a run produced.
struct Run {
    /// The state hash after every tick.
    hashes: Vec<u64>,
    /// Hash of every query result (only with `probing`).
    queries: u64,
    /// The world after the last tick.
    sim: Sim,
}

fn run(probing: bool) -> Run {
    let mut sim = build();
    let mut hashes = Vec::with_capacity(TICKS as usize);
    let mut queries = Xxh3::new();
    for _ in 0..TICKS {
        let tick = sim.tick_index();
        sim.tick(|world| {
            if probing {
                probe(world, &mut queries);
            }
            gameplay(world, tick);
        });
        hashes.push(sim.hash().value());
    }
    Run {
        hashes,
        queries: queries.digest(),
        sim,
    }
}

fn chain(hashes: &[u64]) -> u64 {
    let bytes: Vec<u8> = hashes.iter().flat_map(|h| h.to_le_bytes()).collect();
    xxh3_64(&bytes)
}

#[test]
fn two_runs_give_the_same_state_hash_at_every_tick() {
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
    println!(
        "ecs physics determinism: ticks={TICKS} final={:016x} chain={:016x} queries={:016x}",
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
fn the_scene_moves_and_changes_structure() {
    // Guard against a determinism test that passes because nothing happens.
    let start = build();
    let end = run(false).sim;
    let position = |sim: &Sim, name: &str| sim.world.find_by_name(name).map(|_| sim.position(name));
    for gone in ["crate_3", "wall_north", "bot"] {
        assert!(
            end.world.find_by_name(gone).is_none(),
            "{gone} was despawned"
        );
    }
    assert!(end.world.find_by_name("ball_new").is_some(), "spawned");
    for name in ["ball_0", "ball_1", "ball_2", "ball_3", "platform", "player"] {
        let (from, to) = (position(&start, name), position(&end, name));
        assert!(
            from.zip(to).is_some_and(|(a, b)| a.distance(b) > 0.05),
            "{name} moved: {from:?} -> {to:?}"
        );
    }
    let crates_moved = (0..10).filter(|index| *index != 3).any(|index| {
        let name = format!("crate_{index}");
        position(&start, &name)
            .zip(position(&end, &name))
            .is_some_and(|(a, b)| a.distance(b) > 0.05)
    });
    assert!(crates_moved, "the player knocks crates over");
    assert_eq!(
        end.world
            .get::<CharacterController>(end.entity("player"))
            .map(|c| c.radius),
        Some(0.28)
    );
    let player = end.entity("player");
    assert!(
        end.world
            .get::<MoveState>(player)
            .is_some_and(|s| s.grounded)
    );
    assert!(
        end.world
            .resource::<ferro_physics::PhysicsWorld>()
            .issues()
            .is_empty()
    );
}
