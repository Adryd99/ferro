//! Restore from a snapshot (ADR-0042): a world rebuilt from the JSON of its snapshot, through the
//! registry's by-name APIs, gets its `PhysicsWorld` from `ecs::rebuild` before the next tick and
//! goes on with the same state hash at every tick as the original, for scenes with static,
//! kinematic and character bodies, restored at any tick (right after spawns and despawns, mid
//! jump, on a moving platform). Dynamic bodies keep pose and velocity and continue plausibly
//! (identically while nothing touches them, kind changes included).
//!
//! World restore itself belongs to M2; `restore` here is a test helper made of public APIs.

mod common;

use common::ecs::{FACE_X_DEGREES, Sim, bot_hitboxes, character, floor, static_box};
use ferro_core::math::Vec3;
use ferro_core::{SimTime, Transform};
use ferro_ecs::{Entity, Name, Snapshot, World};
use ferro_physics::ecs;
use ferro_physics::{
    BodyKind, BodyVelocity, Collider, ColliderShape, CollisionLayers, MoveIntent, MoveState,
    PhysicsWorld, RigidBody,
};

/// What a slot of the snapshot's allocator must hold.
#[derive(Debug, Clone, Copy)]
enum Slot {
    /// A live entity of this generation.
    Live(u32),
    /// A free slot whose next entity gets this generation.
    Free(u32),
}

/// A world rebuilt from `snapshot` with public APIs only: the same entity handles (generations
/// and free list, ADR-0010), components and resources set by name, the same event counter;
/// then the physics rebuilds its derived world, as the app does after a restore.
fn restore(snapshot: &Snapshot) -> World {
    let mut world = World::new();
    world
        .register_resource::<SimTime>()
        .expect("register SimTime");
    ecs::register(&mut world).expect("register the physics");

    let slots = usize::try_from(snapshot.allocator.slots).expect("slot count");
    let mut wanted: Vec<Option<Slot>> = vec![None; slots];
    for entity in &snapshot.entities {
        wanted[entity.id.index() as usize] = Some(Slot::Live(entity.id.generation()));
    }
    for free in &snapshot.allocator.free {
        wanted[free.index() as usize] = Some(Slot::Free(free.generation()));
    }
    // Every slot alive, then each one raised to its generation (the free list holds only the
    // slot being cycled, so it is the one reused).
    let mut handles: Vec<Entity> = (0..slots).map(|_| world.spawn_empty()).collect();
    for (index, slot) in wanted.iter().enumerate() {
        let generation = match slot.expect("retired slots are not needed by these scenes") {
            Slot::Live(generation) => generation,
            Slot::Free(next) => next - 1,
        };
        while handles[index].generation() < generation {
            assert!(world.despawn(handles[index]));
            handles[index] = world.spawn_empty();
            assert_eq!(handles[index].index() as usize, index);
        }
    }
    // The free list in the snapshot's order.
    for free in &snapshot.allocator.free {
        assert!(world.despawn(handles[free.index() as usize]));
    }
    for entity in &snapshot.entities {
        if let Some(name) = &entity.name {
            world.insert(entity.id, Name::new(name)).expect("name");
        }
        for (component, value) in &entity.components {
            world
                .insert_json(entity.id, component, value.clone())
                .expect("component by name");
        }
    }
    for (resource, value) in &snapshot.resources {
        world
            .insert_resource_json(resource, value.clone())
            .expect("resource by name");
    }
    assert_eq!(
        world.event_seq(),
        snapshot.next_event_seq,
        "these scenes send no events"
    );
    // The derived state is not in the snapshot: built from the components before the next tick
    // (the empty `PhysicsWorld` of `register` knows none of them).
    ecs::rebuild(&mut world);
    world
}

/// Runs `original` one tick at a time with `gameplay` until `snapshot_tick`, restores a fresh
/// world from the JSON of its snapshot, then runs both for `ticks` more ticks and asserts the
/// same state hash after each one. Returns both.
fn restore_and_compare(
    mut original: Sim,
    snapshot_tick: u64,
    ticks: u64,
    gameplay: impl Fn(&mut World, u64),
) -> (Sim, Sim) {
    while original.tick_index() < snapshot_tick {
        let tick = original.tick_index();
        original.tick(|world| gameplay(world, tick));
    }
    let json = original
        .world
        .snapshot()
        .expect("snapshot")
        .canonical_json();
    let parsed: Snapshot = serde_json::from_str(&json).expect("snapshot JSON");
    let mut restored = Sim::from_world(restore(&parsed));
    assert_eq!(
        restored
            .world
            .snapshot()
            .expect("snapshot")
            .canonical_json(),
        json,
        "the restored world is the same state"
    );
    for _ in 0..ticks {
        let tick = original.tick_index();
        assert_eq!(restored.tick_index(), tick);
        original.tick(|world| gameplay(world, tick));
        restored.tick(|world| gameplay(world, tick));
        assert_eq!(
            original.hash(),
            restored.hash(),
            "restored at tick {snapshot_tick}, the world diverges at tick {tick}"
        );
    }
    (original, restored)
}

/// Floor, walls, a step, a kinematic door that gameplay slides open and shut, the player and a
/// bot with hitboxes.
fn build() -> Sim {
    let mut sim = Sim::new();
    let world = &mut sim.world;
    floor(world);
    static_box(
        world,
        "wall",
        Vec3::new(10.5, 1.5, 0.0),
        Vec3::new(0.5, 1.5, 6.0),
    );
    static_box(
        world,
        "step",
        Vec3::new(4.0, 0.1, 0.0),
        Vec3::new(0.5, 0.1, 2.0),
    );
    static_box(
        world,
        "pillar",
        Vec3::new(-3.0, 1.0, -3.0),
        Vec3::new(0.3, 1.0, 0.3),
    );
    world
        .spawn((
            Name::new("door"),
            Transform::from_translation(Vec3::new(-12.0, 1.0, -12.0)),
            RigidBody::kinematic(),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::new(1.0, 1.0, 0.1),
            }),
        ))
        .expect("door");
    character(world, "player", Vec3::ZERO, CollisionLayers::player());
    let bot = character(
        world,
        "bot",
        Vec3::new(6.0, 0.0, -4.0),
        CollisionLayers::bot(),
    );
    world.insert(bot, bot_hitboxes()).expect("hitboxes");
    sim
}

/// The `Input` and `Gameplay` systems: the player runs over the step into the wall, jumps,
/// strafes; the bot jiggles; the door slides; the pillar is removed and a crate appears, before
/// and after the snapshot. Everything depends only on the tick and the world.
fn gameplay(world: &mut World, tick: u64) {
    let player = world.find_by_name("player").expect("player");
    let intent = match tick {
        0..200 => MoveIntent {
            forward: 1.0,
            jump: tick == 150,
            yaw_degrees: FACE_X_DEGREES,
            ..MoveIntent::default()
        },
        200..400 => MoveIntent {
            right: -1.0,
            jump: tick == 330,
            yaw_degrees: FACE_X_DEGREES,
            ..MoveIntent::default()
        },
        _ => MoveIntent {
            forward: -1.0,
            walk: true,
            yaw_degrees: FACE_X_DEGREES + 0.1 * (tick % 300) as f32,
            ..MoveIntent::default()
        },
    };
    *world.get_mut::<MoveIntent>(player).expect("intent") = intent;
    if let Some(bot) = world.find_by_name("bot") {
        let right = if (tick / 40).is_multiple_of(2) {
            1.0
        } else {
            -1.0
        };
        *world.get_mut::<MoveIntent>(bot).expect("bot intent") = MoveIntent {
            right,
            ..MoveIntent::default()
        };
    }
    let door = world.find_by_name("door").expect("door");
    let open = (tick % 128) as f32 / 128.0;
    world
        .get_mut::<Transform>(door)
        .expect("door")
        .translation
        .x = -12.0 + 2.0 * open;
    match tick {
        // Structural changes before the snapshot: the pillar's slot is reused by a crate, which
        // goes too, leaving a free slot two generations later.
        60 => {
            let pillar = world.find_by_name("pillar").expect("pillar");
            world.commands().despawn(pillar);
        }
        90 => world.commands().spawn((
            Name::new("crate_a"),
            Transform::from_translation(Vec3::new(-3.0, 0.25, 3.0)),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::splat(0.25),
            }),
        )),
        200 => {
            let crate_a = world.find_by_name("crate_a").expect("crate");
            world.commands().despawn(crate_a);
        }
        // And after it, so that the restored allocator is used too.
        360 => world.commands().spawn((
            Name::new("crate_b"),
            Transform::from_translation(Vec3::new(2.0, 0.25, 4.0)),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::splat(0.25),
            }),
        )),
        _ => {}
    }
}

/// The restored world runs until this tick.
const END_TICK: u64 = 650;

/// Runs the scene to `snapshot_tick`, restores a fresh world from the snapshot's JSON and runs
/// both to [`END_TICK`], comparing the state hash after every tick.
fn continue_from(snapshot_tick: u64) -> Sim {
    let (original, restored) =
        restore_and_compare(build(), snapshot_tick, END_TICK - snapshot_tick, gameplay);
    // Every body was rebuilt and the crate spawned after the restore got the same handle.
    assert_eq!(
        restored.world.resource::<PhysicsWorld>().len(),
        original.world.resource::<PhysicsWorld>().len()
    );
    assert_eq!(
        restored.world.find_by_name("crate_b"),
        original.world.find_by_name("crate_b")
    );
    original
}

#[test]
fn a_restored_world_continues_with_the_same_hashes() {
    // Restored on the ground, with a free slot in the allocator.
    let end = continue_from(250);
    let moved = end.position("player");
    assert!(
        moved.distance(Vec3::ZERO) > 2.0,
        "the player moved: {moved}"
    );
    let crate_b = end.entity("crate_b");
    assert!(crate_b.generation() > 0, "crate_b reused a freed slot");
}

#[test]
fn restores_right_after_spawns_and_despawns_continue_the_same() {
    // Taken after the ticks whose commands despawned the pillar (60), spawned crate_a (90) and
    // despawned it (200): the original world changes its bodies at the next sync (a refresh
    // while the characters move), the restored one already has them right.
    for snapshot_tick in [61, 91, 201] {
        continue_from(snapshot_tick);
    }
}

#[test]
fn a_world_restored_mid_jump_lands_the_same() {
    // Tick 160 is ten ticks after the jump: the player is in the air.
    let mut probe = build();
    for _ in 0..160 {
        let tick = probe.tick_index();
        probe.tick(|world| gameplay(world, tick));
    }
    let player = probe.entity("player");
    let state = *probe
        .world
        .get::<ferro_physics::MoveState>(player)
        .expect("state");
    assert!(!state.grounded && state.velocity.y > 0.0, "{state:?}");
    continue_from(160);
}

#[test]
fn dynamic_bodies_keep_pose_and_velocity() {
    let mut original = Sim::new();
    floor(&mut original.world);
    let resting = original
        .world
        .spawn((
            Name::new("resting"),
            Transform::from_translation(Vec3::new(0.0, 0.25, 0.0)),
            RigidBody::dynamic(),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::splat(0.25),
            }),
            CollisionLayers::debris(),
        ))
        .expect("crate");
    let flying = original
        .world
        .spawn((
            Name::new("flying"),
            Transform::from_translation(Vec3::new(5.0, 30.0, 0.0)),
            RigidBody::dynamic(),
            Collider::new(ColliderShape::Sphere { radius: 0.2 }),
            CollisionLayers::debris(),
            BodyVelocity {
                linear: Vec3::new(1.0, 8.0, 0.0),
                angular: Vec3::new(0.0, 3.0, 0.0),
            },
        ))
        .expect("ball");
    for _ in 0..128 {
        original.tick(|_| {});
    }
    let snapshot = original.world.snapshot().expect("snapshot");
    let mut restored = Sim::from_world(restore(&snapshot));
    let mut resting_gap: f32 = 0.0;
    for _ in 0..128 {
        original.tick(|_| {});
        restored.tick(|_| {});
        // Nothing touches the ball in flight: the same pose and velocity, bit for bit.
        assert_eq!(
            original.world.get::<Transform>(flying).map(|t| *t),
            restored.world.get::<Transform>(flying).map(|t| *t)
        );
        assert_eq!(
            original.world.get::<BodyVelocity>(flying).map(|v| *v),
            restored.world.get::<BodyVelocity>(flying).map(|v| *v)
        );
        // The crate on the floor lost its contact warm start: close, not necessarily equal.
        let (a, b) = (original.position("resting"), restored.position("resting"));
        resting_gap = resting_gap.max(a.distance(b));
    }
    assert!(
        resting_gap < 5e-3,
        "the resting crate drifts {resting_gap} m"
    );
    assert!(original.world.get::<BodyVelocity>(resting).is_some());
    assert!(original.position("flying").y > 20.0, "still in flight");
}

#[test]
fn a_dynamic_body_frozen_across_the_snapshot_resumes_the_same() {
    // A falling ball is made static (or kinematic) at tick 20, the snapshot is taken at 25 and
    // the ball is released at 30: both worlds give it the velocity of its `BodyVelocity`.
    for frozen in [BodyKind::Static, BodyKind::Kinematic] {
        let mut sim = Sim::new();
        floor(&mut sim.world);
        sim.world
            .spawn((
                Name::new("ball"),
                Transform::from_translation(Vec3::new(0.0, 8.0, 0.0)),
                RigidBody::dynamic(),
                Collider::new(ColliderShape::Sphere { radius: 0.2 }),
                CollisionLayers::debris(),
            ))
            .expect("ball");
        let freeze = move |world: &mut World, tick: u64| {
            let kind = match tick {
                20 => frozen,
                30 => BodyKind::Dynamic,
                _ => return,
            };
            let ball = world.find_by_name("ball").expect("ball");
            world.get_mut::<RigidBody>(ball).expect("body").kind = kind;
        };
        let (original, _) = restore_and_compare(sim, 25, 35, freeze);
        let ball = original.entity("ball");
        let falling = original.world.get::<BodyVelocity>(ball).map(|v| v.linear.y);
        assert!(falling.is_some_and(|y| y < -2.0), "{frozen:?}: {falling:?}");
    }
}

/// A 4 x 4 m kinematic platform (`World` layer) and a character standing on it.
fn platform_scene() -> Sim {
    let mut sim = Sim::new();
    floor(&mut sim.world);
    sim.world
        .spawn((
            Name::new("platform"),
            Transform::from_translation(Vec3::new(0.0, 0.3, 0.0)),
            RigidBody::kinematic(),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::new(2.0, 0.1, 2.0),
            }),
        ))
        .expect("platform");
    character(
        &mut sim.world,
        "rider",
        Vec3::new(0.0, 0.4, 0.0),
        CollisionLayers::player(),
    );
    sim
}

/// Every 200 ticks the platform rises by 8 cm (slower than the ground snap may lift a character)
/// and slides 50 cm sideways, and back; the rider strafes slowly to and fro.
fn ride(world: &mut World, tick: u64) {
    let phase = (tick % 200) as f32 / 100.0;
    let out = if phase < 1.0 { phase } else { 2.0 - phase };
    let platform = world.find_by_name("platform").expect("platform");
    world
        .get_mut::<Transform>(platform)
        .expect("platform")
        .translation = Vec3::new(0.5 * out, 0.3 + 0.08 * out, 0.0);
    let rider = world.find_by_name("rider").expect("rider");
    *world.get_mut::<MoveIntent>(rider).expect("intent") = MoveIntent {
        right: if (tick / 150).is_multiple_of(2) {
            0.2
        } else {
            -0.2
        },
        ..MoveIntent::default()
    };
}

#[test]
fn a_character_on_a_moving_kinematic_platform_continues_the_same() {
    for snapshot_tick in [50, 120, 170] {
        let (original, _) = restore_and_compare(platform_scene(), snapshot_tick, 300, ride);
        // The scene does what it says: the rider stands on the platform, which carried it up.
        let rider = original.entity("rider");
        let state = *original.world.get::<MoveState>(rider).expect("state");
        assert!(state.grounded, "{state:?}");
        assert!(original.position("rider").y > 0.4, "on the platform");
    }
}
