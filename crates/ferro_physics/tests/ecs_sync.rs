//! The sync between components and the `PhysicsWorld` resource (ADR-0042): spawns, despawns,
//! changed components, teleports, kinematic targets, dynamic write-back and velocities, invalid
//! components and settings, and gameplay queries that return live entities.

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
    assert_eq!(issues[0].entity, Some(broken));
    assert_eq!(issues[0].system, "physics_sync");
    let field = issues[0].field.clone().expect("a field");
    assert_eq!(field, "Collider.shape.Sphere.radius");
    // Retried every tick, still one issue.
    sim.tick(|_| {});
    assert_eq!(sim.world.resource::<PhysicsWorld>().issues().len(), 1);
    // Fixed through the reflection API at the path of the issue, as the CLI would do it.
    sim.world
        .set_field(broken, &field, serde_json::json!(0.5))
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
    drop(physics);
    assert_eq!(issues.len(), 1);
    let field = issues[0].field.clone().expect("a field");
    assert_eq!(field, "Transform.rotation");
    assert!(
        issues[0]
            .to_string()
            .starts_with("physics_sync: entity 0v0: `Transform.rotation`"),
        "{}",
        issues[0]
    );
    sim.world
        .set_field(broken, &field, serde_json::json!([0.0, 0.0, 0.0, 1.0]))
        .expect("fix");
    sim.tick(|_| {});
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());

    // A broken character: its field is a path too.
    let statue = sim
        .world
        .spawn((
            Name::new("statue"),
            Transform::default(),
            CharacterController {
                skin: 0.0,
                ..CharacterController::default()
            },
        ))
        .expect("statue");
    sim.tick(|_| {});
    let field = sim.world.resource::<PhysicsWorld>().issues()[0]
        .field
        .clone()
        .expect("a field");
    assert_eq!(field, "CharacterController.skin");
    sim.world
        .set_field(statue, &field, serde_json::json!(0.01))
        .expect("fix");
    sim.tick(|_| {});
    assert!(has_body(&sim, statue));
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());
}

#[test]
fn a_gravity_that_is_not_finite_is_an_issue_and_ignored() {
    let mut sim = Sim::new();
    let nan = Vec3::new(0.0, f32::NAN, 0.0);
    // Already at registration (a fresh world) and in the sync of every tick.
    let mut fresh = ferro_ecs::World::new();
    fresh.insert_resource(PhysicsConfig { gravity: nan });
    ecs::register(&mut fresh).expect("register");
    assert_eq!(
        fresh.resource::<PhysicsWorld>().gravity(),
        PhysicsConfig::default().gravity
    );
    sim.world.resource_mut::<PhysicsConfig>().gravity = nan;
    let ball = sim
        .world
        .spawn((
            Name::new("ball"),
            Transform::from_translation(Vec3::new(0.0, 10.0, 0.0)),
            RigidBody::dynamic(),
            Collider::new(ColliderShape::Sphere { radius: 0.2 }),
        ))
        .expect("ball");
    for _ in 0..64 {
        sim.tick(|_| {});
    }
    assert!(sim.position("ball").y < 9.0, "falls with the old gravity");
    let issues = sim.world.resource::<PhysicsWorld>().issues();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].entity, None);
    let field = issues[0].field.clone().expect("a field");
    assert_eq!(field, "PhysicsConfig.gravity");
    assert!(issues[0].to_string().contains("three finite values"));
    sim.world
        .set_resource_field(&field, serde_json::json!([0.0, 0.0, 0.0]))
        .expect("fix");
    sim.tick(|_| {});
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());
    assert_eq!(sim.world.resource::<PhysicsWorld>().gravity(), Vec3::ZERO);
    assert!(sim.world.contains::<BodyVelocity>(ball));
}

#[test]
fn queries_skip_entities_that_are_gone() {
    let mut sim = Sim::new();
    let wall = static_box(
        &mut sim.world,
        "wall",
        Vec3::new(0.0, 0.0, -5.0),
        Vec3::new(2.0, 2.0, 0.2),
    );
    let back = static_box(
        &mut sim.world,
        "back",
        Vec3::new(0.0, 0.0, -10.0),
        Vec3::new(2.0, 2.0, 0.2),
    );
    sim.tick(|_| {});
    let ray = Ray::new(Vec3::ZERO, Vec3::NEG_Z);
    let all = QueryFilter::default();
    let first = |sim: &Sim| ecs::raycast(&sim.world, ray, 100.0, &all).map(|(e, _)| e);
    assert_eq!(first(&sim), Some(wall));
    // Destroyed by a command: it is gone after this tick, its body only at the next sync.
    sim.tick(|world| world.commands().despawn(wall));
    assert!(!sim.world.is_alive(wall));
    assert!(
        sim.world.resource::<PhysicsWorld>().contains(body_id(wall)),
        "the body is still in the resource"
    );
    assert_eq!(first(&sim), Some(back), "the destroyed wall blocks nothing");
    let hits: Vec<Entity> = ecs::raycast_all(&sim.world, ray, 100.0, &all)
        .into_iter()
        .map(|(entity, _)| entity)
        .collect();
    assert_eq!(hits, [back]);
    let big = PrimitiveShape::Sphere { radius: 20.0 };
    assert_eq!(ecs::overlap(&sim.world, &big, Pose::IDENTITY, &all), [back]);
    let swept = ecs::shapecast(
        &sim.world,
        &PrimitiveShape::Sphere { radius: 0.2 },
        Pose::IDENTITY,
        Vec3::NEG_Z,
        100.0,
        &all,
    );
    assert_eq!(swept.map(|(e, _)| e), Some(back));
    let shot = ecs::hitscan_at_transforms(&sim.world, ray, 100.0, &QueryFilter::from(Layer::World));
    assert_eq!(shot.map(|(e, _)| e), Some(back));
    sim.tick(|_| {});
    assert!(!sim.world.resource::<PhysicsWorld>().contains(body_id(wall)));
}

#[test]
fn a_body_that_becomes_dynamic_takes_its_body_velocity() {
    let mut sim = Sim::new();
    let ball = sim
        .world
        .spawn((
            Name::new("ball"),
            Transform::from_translation(Vec3::new(0.0, 10.0, 0.0)),
            RigidBody {
                gravity_scale: 0.0,
                ..RigidBody::dynamic()
            },
            Collider::new(ColliderShape::Sphere { radius: 0.2 }),
            BodyVelocity {
                linear: Vec3::new(1.0, 0.0, 0.0),
                angular: Vec3::ZERO,
            },
        ))
        .expect("ball");
    sim.tick(|_| {});
    let velocity = |sim: &Sim| {
        sim.world
            .resource::<PhysicsWorld>()
            .linear_velocity(body_id(ball))
            .expect("body")
    };
    assert_eq!(velocity(&sim), Vec3::X);
    // Frozen: the body stops, the component keeps the velocity it will take back.
    sim.world.get_mut::<RigidBody>(ball).expect("body").kind = BodyKind::Static;
    for _ in 0..8 {
        sim.tick(|_| {});
    }
    assert_eq!(velocity(&sim), Vec3::ZERO);
    let frozen_at = sim.position("ball");
    assert_eq!(
        sim.world.get::<BodyVelocity>(ball).map(|v| v.linear),
        Some(Vec3::X)
    );
    sim.world.get_mut::<RigidBody>(ball).expect("body").kind = BodyKind::Dynamic;
    sim.tick(|_| {});
    assert_eq!(velocity(&sim), Vec3::X, "released with its velocity");
    assert!(sim.position("ball").x > frozen_at.x);
    // Without the component, a body that becomes dynamic starts at rest, even one that was
    // moving as a kinematic body.
    sim.world.get_mut::<RigidBody>(ball).expect("body").kind = BodyKind::Kinematic;
    for _ in 0..4 {
        sim.tick(|world| {
            world
                .get_mut::<Transform>(ball)
                .expect("ball")
                .translation
                .y += 0.01;
        });
    }
    assert!(velocity(&sim).y > 1.0, "carried up as a kinematic body");
    sim.world.remove::<BodyVelocity>(ball);
    sim.world.get_mut::<RigidBody>(ball).expect("body").kind = BodyKind::Dynamic;
    sim.tick(|_| {});
    assert_eq!(velocity(&sim), Vec3::ZERO);
    assert_eq!(
        sim.world.get::<BodyVelocity>(ball).map(|v| *v),
        Some(BodyVelocity::default())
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
