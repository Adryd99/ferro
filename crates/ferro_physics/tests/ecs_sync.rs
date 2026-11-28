//! The sync between components and the `PhysicsWorld` resource (ADR-0042): spawns, despawns,
//! changed components, teleports, kinematic targets, dynamic write-back, invalid components and
//! gameplay queries that return entities.

mod common;

use common::ecs::{Sim, character, floor, set_intent, static_box};
use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use ferro_ecs::{Entity, Name};
use ferro_physics::ecs::{self, body_id};
use ferro_physics::{
    BodyKind, BodyVelocity, CharacterController, Collider, ColliderShape, CollisionLayers, Layer,
    LayerMask, MoveIntent, MoveState, PhysicsConfig, PhysicsWorld, Pose, PrimitiveShape,
    QueryFilter, Ray, RigidBody,
};

fn has_body(sim: &Sim, entity: Entity) -> bool {
    sim.world
        .resource::<PhysicsWorld>()
        .contains(body_id(entity))
}

fn ball(radius: f32) -> Collider {
    Collider::new(ColliderShape::Sphere { radius })
}

#[test]
fn bodies_follow_spawns_despawns_and_components() {
    let mut sim = Sim::new();
    let wall = static_box(&mut sim.world, "wall", Vec3::ZERO, Vec3::ONE);
    let marker = sim
        .world
        .spawn((Name::new("marker"), RigidBody::dynamic()))
        .expect("body settings alone");
    let floating = sim.world.spawn(ball(1.0)).expect("collider alone");
    sim.tick(|_| {});
    let physics = sim.world.resource::<PhysicsWorld>();
    assert_eq!(physics.ids().collect::<Vec<_>>(), [body_id(wall)]);
    assert_eq!(physics.kind(body_id(wall)), Some(BodyKind::Static));
    assert_eq!(
        physics.layers(body_id(wall)),
        Some(CollisionLayers::world())
    );
    drop(physics);
    assert!(!has_body(&sim, marker), "RigidBody alone makes no body");
    assert!(!has_body(&sim, floating), "no Transform, no body");

    // Components added later count from the next sync.
    sim.world
        .insert(floating, Transform::from_translation(Vec3::X * 5.0))
        .expect("transform");
    sim.tick(|_| {});
    assert!(has_body(&sim, floating));
    // A removed collider and a despawned entity lose their bodies.
    sim.world.remove::<Collider>(floating);
    sim.tick(|world| world.commands().despawn(wall));
    assert!(!has_body(&sim, floating));
    assert!(
        has_body(&sim, wall),
        "the despawn applies after the physics"
    );
    sim.tick(|_| {});
    assert!(sim.world.resource::<PhysicsWorld>().is_empty());

    // The slot is reused with a new generation: a different body.
    let again = static_box(&mut sim.world, "again", Vec3::ZERO, Vec3::ONE);
    assert_eq!(again.index(), wall.index());
    sim.tick(|_| {});
    assert!(has_body(&sim, again) && !has_body(&sim, wall));
}

#[test]
fn changed_components_reach_the_body() {
    let mut sim = Sim::new();
    let target = static_box(
        &mut sim.world,
        "target",
        Vec3::new(0.0, 0.0, -10.0),
        Vec3::ONE,
    );
    sim.tick(|_| {});
    let shot = |sim: &Sim| {
        ecs::raycast(
            &sim.world,
            Ray::new(Vec3::ZERO, Vec3::NEG_Z),
            100.0,
            &QueryFilter::from(Layer::World),
        )
    };
    let (entity, hit) = shot(&sim).expect("hit");
    assert_eq!(entity, target);
    assert!((hit.distance - 9.0).abs() < 1e-4);

    // A bigger box: the face comes closer.
    *sim.world.get_mut::<Collider>(target).expect("collider") = Collider::new(ColliderShape::Box {
        half_extents: Vec3::splat(2.0),
    });
    sim.tick(|_| {});
    assert!((shot(&sim).expect("hit").1.distance - 8.0).abs() < 1e-4);

    // New layers: the world filter no longer sees it.
    sim.world
        .insert(target, CollisionLayers::trigger())
        .expect("layers");
    sim.tick(|_| {});
    assert_eq!(
        sim.world.resource::<PhysicsWorld>().layers(body_id(target)),
        Some(CollisionLayers::trigger())
    );
    assert!(shot(&sim).is_none());

    // A teleport of a static body.
    sim.world.remove::<CollisionLayers>(target);
    sim.world
        .get_mut::<Transform>(target)
        .expect("transform")
        .translation = Vec3::new(0.0, 0.0, -20.0);
    sim.tick(|_| {});
    assert!((shot(&sim).expect("hit").1.distance - 18.0).abs() < 1e-4);

    // Now dynamic, without gravity: it falls nowhere, but writes back its pose and velocity.
    sim.world
        .insert(
            target,
            RigidBody {
                gravity_scale: 0.0,
                ..RigidBody::dynamic()
            },
        )
        .expect("dynamic");
    sim.tick(|_| {});
    assert_eq!(
        sim.world.resource::<PhysicsWorld>().kind(body_id(target)),
        Some(BodyKind::Dynamic)
    );
    assert_eq!(
        sim.world.get::<BodyVelocity>(target).map(|v| *v),
        Some(BodyVelocity::default()),
        "added on the first write-back"
    );
    // Gameplay launches it sideways.
    sim.world
        .get_mut::<BodyVelocity>(target)
        .expect("velocity")
        .linear = Vec3::new(2.0, 0.0, 0.0);
    for _ in 0..64 {
        sim.tick(|_| {});
    }
    let moved = sim.position("target");
    assert!(
        (moved.x - 1.0).abs() < 0.02,
        "half a second at 2 m/s: {moved}"
    );
    let velocity = sim.world.get::<BodyVelocity>(target).map(|v| v.linear);
    assert!(velocity.is_some_and(|v| (v.x - 2.0).abs() < 1e-4));
}

#[test]
fn dynamic_bodies_fall_onto_static_ones() {
    let mut sim = Sim::new();
    floor(&mut sim.world);
    let crate_box = sim
        .world
        .spawn((
            Name::new("crate"),
            Transform::from_translation(Vec3::new(0.0, 3.0, 0.0)).with_scale(Vec3::splat(2.0)),
            RigidBody::dynamic(),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::splat(0.25),
            }),
            CollisionLayers::debris(),
        ))
        .expect("crate");
    for _ in 0..384 {
        sim.tick(|_| {});
    }
    let transform = *sim.world.get::<Transform>(crate_box).expect("transform");
    assert!(
        (transform.translation.y - 0.25).abs() < 0.02,
        "resting on the floor: {}",
        transform.translation
    );
    assert_eq!(transform.scale, Vec3::splat(2.0), "physics has no scale");
    let velocity = sim.world.get::<BodyVelocity>(crate_box).map(|v| v.linear);
    assert!(velocity.is_some_and(|v| v.length() < 0.05), "{velocity:?}");
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());
}

#[test]
fn kinematic_bodies_follow_their_transform() {
    let mut sim = Sim::new();
    let platform = sim
        .world
        .spawn((
            Name::new("platform"),
            Transform::default(),
            RigidBody::kinematic(),
            Collider::new(ColliderShape::Box {
                half_extents: Vec3::new(1.0, 0.1, 1.0),
            }),
        ))
        .expect("platform");
    sim.tick(|_| {});
    let id = body_id(platform);
    // Gameplay moves it 1 cm per tick: the body follows through targets, with a velocity.
    for tick in 1..=10 {
        sim.tick(|world| {
            world
                .get_mut::<Transform>(platform)
                .expect("transform")
                .translation
                .x = tick as f32 * 0.01;
        });
    }
    let physics = sim.world.resource::<PhysicsWorld>();
    let pose = physics.pose(id).expect("pose");
    assert!((pose.translation.x - 0.1).abs() < 1e-6);
    let speed = physics.linear_velocity(id).expect("velocity").x;
    assert!(
        (speed - 1.28).abs() < 1e-3,
        "1 cm per tick at 128 Hz: {speed}"
    );
    drop(physics);
    assert!(
        !sim.world.contains::<BodyVelocity>(platform),
        "dynamic only"
    );
    assert!((sim.position("platform").x - 0.1).abs() < 1e-6);
}

#[test]
fn characters_keep_their_facing_and_can_be_teleported() {
    let mut sim = Sim::new();
    floor(&mut sim.world);
    let player = character(
        &mut sim.world,
        "player",
        Vec3::ZERO,
        CollisionLayers::player(),
    );
    let facing = Quat::from_rotation_y(0.7);
    sim.world
        .get_mut::<Transform>(player)
        .expect("transform")
        .rotation = facing;
    set_intent(
        &mut sim.world,
        player,
        MoveIntent {
            forward: 1.0,
            yaw_degrees: -90.0,
            ..MoveIntent::default()
        },
    );
    for _ in 0..64 {
        sim.tick(|_| {});
    }
    let transform = *sim.world.get::<Transform>(player).expect("transform");
    assert_eq!(
        transform.rotation, facing,
        "the write-back keeps the facing"
    );
    assert!(
        transform.translation.x > 1.0,
        "walked along +X: {transform:?}"
    );
    let state = *sim.world.get::<MoveState>(player).expect("added state");
    assert!(state.grounded && state.velocity.x > 3.0, "{state:?}");
    // Respawn: gameplay moves the transform, the body jumps there (the speed is kept).
    sim.tick(|world| {
        world
            .get_mut::<Transform>(player)
            .expect("transform")
            .translation = Vec3::new(-10.0, 0.0, 5.0);
    });
    let feet = sim.position("player");
    assert!(feet.x < -9.9 && feet.x > -10.0 && (feet.z - 5.0).abs() < 1e-5);
    assert_eq!(
        sim.world
            .resource::<PhysicsWorld>()
            .pose(body_id(player))
            .map(|p| p.rotation),
        Some(Quat::IDENTITY),
        "the body never rotates"
    );
}

#[test]
fn crouch_is_carried_but_has_no_effect_yet() {
    // The v1 movement model has no crouch (ADR-0042): the same run with and without it.
    let run = |crouch: bool| {
        let mut sim = Sim::new();
        floor(&mut sim.world);
        let player = character(
            &mut sim.world,
            "player",
            Vec3::ZERO,
            CollisionLayers::player(),
        );
        let intent = MoveIntent {
            forward: 1.0,
            crouch,
            ..MoveIntent::default()
        };
        (0..64)
            .map(|_| {
                sim.tick(|world| set_intent(world, player, intent));
                sim.position("player")
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn characters_need_an_intent_to_move() {
    let mut sim = Sim::new();
    let statue = sim
        .world
        .spawn((
            Name::new("statue"),
            Transform::from_translation(Vec3::new(0.0, 5.0, 0.0)),
            CharacterController::default(),
        ))
        .expect("statue");
    for _ in 0..32 {
        sim.tick(|_| {});
    }
    assert_eq!(sim.position("statue"), Vec3::new(0.0, 5.0, 0.0));
    assert!(!sim.world.contains::<MoveState>(statue));
    // Its layers default to the player's.
    assert_eq!(
        sim.world.resource::<PhysicsWorld>().layers(body_id(statue)),
        Some(CollisionLayers::player())
    );
    // An idle intent is enough to fall.
    sim.world
        .insert(statue, MoveIntent::default())
        .expect("intent");
    for _ in 0..16 {
        sim.tick(|_| {});
    }
    assert!(sim.position("statue").y < 4.9);
    assert!(
        sim.world
            .get::<MoveState>(statue)
            .is_some_and(|s| !s.grounded)
    );
}

#[test]
fn entities_switch_between_body_and_character() {
    let mut sim = Sim::new();
    floor(&mut sim.world);
    let shifter = sim
        .world
        .spawn((
            Name::new("shifter"),
            Transform::from_translation(Vec3::new(3.0, 1.0, 0.0)),
            ball(0.5),
        ))
        .expect("shifter");
    sim.tick(|_| {});
    let id = body_id(shifter);
    assert!(
        sim.world
            .resource::<PhysicsWorld>()
            .character_controller(id)
            .is_none()
    );
    // A controller wins over the collider: the body becomes a character.
    sim.world
        .insert(shifter, CharacterController::default())
        .expect("controller");
    sim.tick(|_| {});
    let physics = sim.world.resource::<PhysicsWorld>();
    assert!(physics.character_controller(id).is_some());
    assert_eq!(physics.kind(id), Some(BodyKind::Kinematic));
    assert_eq!(physics.layers(id), Some(CollisionLayers::player()));
    drop(physics);
    // A new controller rebuilds the capsule.
    sim.world
        .get_mut::<CharacterController>(shifter)
        .expect("controller")
        .radius = 0.25;
    sim.tick(|_| {});
    assert_eq!(
        sim.world
            .resource::<PhysicsWorld>()
            .character_controller(id)
            .map(|c| c.radius),
        Some(0.25)
    );
    sim.world.remove::<CharacterController>(shifter);
    sim.tick(|_| {});
    let physics = sim.world.resource::<PhysicsWorld>();
    assert!(physics.character_controller(id).is_none());
    assert_eq!(physics.kind(id), Some(BodyKind::Static));
}

#[test]
fn invalid_components_are_issues_until_fixed() {
    let mut sim = Sim::new();
    let broken = sim
        .world
        .spawn((Name::new("broken"), Transform::default(), ball(-1.0)))
        .expect("spawn");
    sim.tick(|_| {});
    assert!(!has_body(&sim, broken));
    let issues = sim.world.resource::<PhysicsWorld>().issues();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].entity, broken);
    assert_eq!(issues[0].system, "physics_sync");
    assert_eq!(issues[0].field().as_deref(), Some("Collider.shape.radius"));
    // Retried every tick, still one issue.
    sim.tick(|_| {});
    assert_eq!(sim.world.resource::<PhysicsWorld>().issues().len(), 1);
    // Fixed through the reflection API, as the CLI would do it.
    sim.world
        .set_field(
            broken,
            "Collider.shape.Sphere.radius",
            serde_json::json!(0.5),
        )
        .expect("fix");
    sim.tick(|_| {});
    assert!(has_body(&sim, broken));
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());

    // A rejected change keeps the previous body: here a rotation that is not a unit quaternion.
    sim.world
        .get_mut::<Transform>(broken)
        .expect("transform")
        .rotation = Quat::from_xyzw(0.0, 0.0, 0.0, 2.0);
    sim.tick(|_| {});
    let physics = sim.world.resource::<PhysicsWorld>();
    assert_eq!(
        physics.pose(body_id(broken)).map(|p| p.rotation),
        Some(Quat::IDENTITY)
    );
    let issues = physics.issues();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field().as_deref(), Some("Transform.rotation"));
    assert!(
        issues[0]
            .to_string()
            .starts_with("physics_sync: entity 0v0: `Transform.rotation`"),
        "{}",
        issues[0]
    );
}

#[test]
fn a_new_physics_world_rebuilds_every_body_and_follows_the_config() {
    let mut sim = Sim::new();
    floor(&mut sim.world);
    character(
        &mut sim.world,
        "player",
        Vec3::ZERO,
        CollisionLayers::player(),
    );
    sim.tick(|_| {});
    let before: Vec<u64> = sim.world.resource::<PhysicsWorld>().ids().collect();
    sim.world.remove_resource::<PhysicsWorld>();
    sim.world.insert_resource(PhysicsConfig {
        gravity: Vec3::new(0.0, -3.0, 0.0),
    });
    sim.tick(|_| {});
    let physics = sim.world.resource::<PhysicsWorld>();
    assert_eq!(physics.ids().collect::<Vec<_>>(), before);
    assert_eq!(physics.gravity(), Vec3::new(0.0, -3.0, 0.0));
    drop(physics);
    sim.world.resource_mut::<PhysicsConfig>().gravity = Vec3::new(0.0, -1.0, 0.0);
    sim.tick(|_| {});
    assert_eq!(
        sim.world.resource::<PhysicsWorld>().gravity(),
        Vec3::new(0.0, -1.0, 0.0)
    );
}

#[test]
fn gameplay_queries_return_entities() {
    let mut sim = Sim::new();
    let near = static_box(
        &mut sim.world,
        "near",
        Vec3::new(0.0, 0.0, -5.0),
        Vec3::splat(0.5),
    );
    let far = static_box(
        &mut sim.world,
        "far",
        Vec3::new(0.0, 0.0, -10.0),
        Vec3::splat(0.5),
    );
    // A capsule around the origin, in the World layer so that rays see it, standing still.
    let shooter = character(
        &mut sim.world,
        "shooter",
        Vec3::new(0.0, -0.9, 0.0),
        CollisionLayers::world(),
    );
    sim.world.remove::<MoveIntent>(shooter);
    sim.tick(|_| {});
    let ray = Ray::new(Vec3::ZERO, Vec3::NEG_Z);
    let all = QueryFilter::default().excluding_entity(shooter);
    let hits: Vec<Entity> = ecs::raycast_all(&sim.world, ray, 100.0, &all)
        .into_iter()
        .map(|(entity, _)| entity)
        .collect();
    assert_eq!(hits, [near, far], "the shooter's own capsule is excluded");
    assert_eq!(
        ecs::raycast(&sim.world, ray, 100.0, &QueryFilter::default()).map(|(e, _)| e),
        Some(shooter),
        "without the exclusion the ray starts inside the shooter"
    );
    let probe = PrimitiveShape::Sphere { radius: 6.0 };
    let around = ecs::overlap(
        &sim.world,
        &probe,
        Pose::IDENTITY,
        &QueryFilter::new(LayerMask::from_layer(Layer::World)),
    );
    assert_eq!(around, [near, shooter], "entity order");
    let swept = ecs::shapecast(
        &sim.world,
        &PrimitiveShape::Sphere { radius: 0.25 },
        Pose::IDENTITY,
        Vec3::NEG_Z,
        100.0,
        &all,
    );
    assert_eq!(swept.map(|(e, _)| e), Some(near));
    // No resource, no hits.
    sim.world.remove_resource::<PhysicsWorld>();
    assert!(ecs::raycast(&sim.world, ray, 100.0, &all).is_none());
}
