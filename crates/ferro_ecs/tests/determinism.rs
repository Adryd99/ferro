//! Determinism of the ECS itself (design §4): a small simulation with spawns and despawns
//! through commands, the world RNG, events and several components, run twice with the same
//! seed, must produce the same state hash at every tick; another seed must diverge.

use ferro_core::math::Vec3;
use ferro_core::{Hash64, SimTime, TickRate, Transform, WorldRng};
use ferro_ecs::{Component, Entity, Event, Name, Resource, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Velocity {
    linear: [f32; 3],
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Health {
    current: i32,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Lifetime {
    ticks_left: u32,
}

#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct SpawnCounter {
    spawned: u32,
}

#[derive(Event, Serialize, JsonSchema, Clone, Debug)]
struct Hit {
    #[event(entity)]
    target: Entity,
    amount: i32,
}

#[derive(Event, Serialize, JsonSchema, Clone, Debug)]
struct Died {
    #[event(entity)]
    entity: Entity,
}

const ARENA: f32 = 10.0;

fn setup(seed: u64) -> World {
    let mut world = World::new();
    world.register::<Transform>().expect("register");
    world.register::<Velocity>().expect("register");
    world.register::<Health>().expect("register");
    world.register::<Lifetime>().expect("register");
    world.register_resource::<SimTime>().expect("register");
    world.register_resource::<WorldRng>().expect("register");
    world.register_resource::<SpawnCounter>().expect("register");
    world.register_event::<Hit>().expect("register");
    world.register_event::<Died>().expect("register");
    world.insert_resource(SimTime::new(TickRate::DEFAULT));
    world.insert_resource(WorldRng::new(seed));
    world.insert_resource(SpawnCounter { spawned: 0 });
    world
}

/// Spawns a unit with random position, velocity and lifetime now and then.
fn spawner(world: &mut World) {
    let mut rng = world.resource_mut::<WorldRng>();
    let rng = rng.stream("spawner");
    if !rng.chance(0.3) {
        return;
    }
    let position = Vec3::new(rng.range(-ARENA..ARENA), 0.0, rng.range(-ARENA..ARENA));
    let velocity = [rng.range(-2.0f32..=2.0), 0.0, rng.range(-2.0f32..=2.0)];
    let lifetime = rng.range(50..200u32);
    let mut counter = world.resource_mut::<SpawnCounter>();
    counter.spawned += 1;
    world.commands().spawn((
        Name::new(format!("unit_{}", counter.spawned)),
        Transform::from_translation(position),
        Velocity { linear: velocity },
        Health { current: 100 },
        Lifetime {
            ticks_left: lifetime,
        },
    ));
}

/// Integrates positions and bounces on the arena walls (f32 arithmetic only).
fn movement(world: &mut World) {
    let dt = world.resource::<SimTime>().dt();
    for (_, (transform, velocity)) in &mut world.query::<(&mut Transform, &mut Velocity)>() {
        let step = Vec3::from_array(velocity.linear) * dt;
        transform.translation += step;
        for axis in [0, 2] {
            if transform.translation[axis].abs() > ARENA {
                velocity.linear[axis] = -velocity.linear[axis];
            }
        }
    }
}

/// Random hits on living units.
fn combat(world: &mut World) {
    let mut rng = world.resource_mut::<WorldRng>();
    let rng = rng.stream("combat");
    for (entity, _) in &mut world.query::<&Health>() {
        if rng.chance(0.05) {
            world.send_event(Hit {
                target: entity,
                amount: rng.range(5..=40),
            });
        }
    }
}

/// Applies the hits of this tick; units at zero health die.
fn apply_hits(world: &mut World) {
    let mut healths = world.query::<&mut Health>();
    for hit in world.events::<Hit>().iter() {
        let Some(health) = healths.get(hit.target) else {
            continue;
        };
        let was_alive = health.current > 0;
        health.current -= hit.amount;
        if was_alive && health.current <= 0 {
            world.send_event(Died { entity: hit.target });
            world.commands().despawn(hit.target);
        }
    }
}

/// Units expire at the end of their lifetime (unless they just died).
fn aging(world: &mut World) {
    for (entity, (lifetime, health)) in &mut world.query::<(&mut Lifetime, &Health)>() {
        lifetime.ticks_left = lifetime.ticks_left.saturating_sub(1);
        if lifetime.ticks_left == 0 && health.current > 0 {
            world.commands().despawn(entity);
        }
    }
}

/// Hash of the entities alone (no resources, no counters): what the systems made of the
/// random numbers. The full state hash also contains `WorldRng.seed`, so it differs between
/// two seeds even if the streams ignored the seed; this one does not.
fn entity_hash(world: &World) -> Hash64 {
    let snapshot = world.snapshot().expect("snapshot");
    let entities = serde_json::to_value(&snapshot.entities).expect("entities as JSON");
    Hash64::of(ferro_ecs::canonical_json(&entities).as_bytes())
}

/// What one run produced, tick by tick.
struct Run {
    /// State hash after every tick.
    hashes: Vec<Hash64>,
    /// Hash of the entities after every tick.
    entity_hashes: Vec<Hash64>,
    /// Logged events.
    events: usize,
}

/// Runs `ticks` ticks of the simulation seeded with `seed`.
fn run(seed: u64, ticks: u32) -> Run {
    let mut world = setup(seed);
    let systems: [fn(&mut World); 5] = [spawner, movement, combat, apply_hits, aging];
    let mut run = Run {
        hashes: Vec::with_capacity(ticks as usize),
        entity_hashes: Vec::with_capacity(ticks as usize),
        events: 0,
    };
    for _ in 0..ticks {
        world.clear_events();
        for system in systems {
            system(&mut world);
        }
        let report = world.apply_commands();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        run.events += world.event_records().expect("event log").len();
        run.hashes.push(world.state_hash().expect("state hash"));
        run.entity_hashes.push(entity_hash(&world));
        world.resource_mut::<SimTime>().advance();
    }
    run
}

#[test]
fn same_seed_same_hash_at_every_tick() {
    let first = run(42, 2_000);
    let second = run(42, 2_000);
    assert_eq!(first.hashes.len(), 2_000);
    if let Some(tick) = first
        .hashes
        .iter()
        .zip(&second.hashes)
        .position(|(a, b)| a != b)
    {
        panic!(
            "hashes diverge at tick {tick}: {} vs {}",
            first.hashes[tick], second.hashes[tick]
        );
    }
    assert!(
        first.events > 100,
        "the simulation must exercise events: {}",
        first.events
    );
    // Pinned final hash: equal on Windows and Linux (no transcendental f32 functions are
    // used, so the result does not depend on the platform's libm).
    assert_eq!(first.hashes[1_999].to_string(), "b563a4aa3fd65dfe");
}

#[test]
fn another_seed_diverges() {
    let first = run(42, 200);
    let other = run(43, 200);
    let differing = |a: &[Hash64], b: &[Hash64]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    assert_eq!(differing(&first.hashes, &other.hashes), 200);
    // The entities themselves diverge, not only the serialized seed.
    let entities = differing(&first.entity_hashes, &other.entity_hashes);
    assert!(
        entities > 150,
        "only {entities} of 200 ticks have other entities"
    );
    assert_ne!(first.entity_hashes.last(), other.entity_hashes.last());
}

#[test]
fn the_simulation_spawns_and_despawns() {
    let mut world = setup(7);
    let systems: [fn(&mut World); 5] = [spawner, movement, combat, apply_hits, aging];
    let (mut spawned, mut despawned) = (0, 0);
    for _ in 0..1_000 {
        world.clear_events();
        for system in systems {
            system(&mut world);
        }
        let report = world.apply_commands();
        spawned += report.spawned.len();
        despawned += report.despawned.len();
        world.resource_mut::<SimTime>().advance();
    }
    assert!(spawned > 200 && despawned > 150, "{spawned} / {despawned}");
    assert_eq!(world.entity_count(), spawned - despawned);
    assert_eq!(world.resource::<SpawnCounter>().spawned as usize, spawned);
    let snapshot = world.snapshot().expect("snapshot");
    let first = &snapshot.entities[0];
    assert!(
        first
            .name
            .as_deref()
            .is_some_and(|n| n.starts_with("unit_"))
    );
    assert_eq!(
        first.components.keys().collect::<Vec<_>>(),
        ["Health", "Lifetime", "Transform", "Velocity"]
    );
    assert!(snapshot.resources.contains_key("WorldRng"));
}
