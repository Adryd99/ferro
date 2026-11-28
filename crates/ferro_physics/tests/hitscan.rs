//! Hitscan against hitboxes at explicit poses (ADR-0007, ADR-0009): damage multipliers, walls
//! blocking shots, interpolated poses, and hitboxes that never touch movement.

mod common;

use common::{DT, FACE_X, Player, floor_world, static_box};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{DebugLines, Transform};
use ferro_physics::{
    CharacterController, Collider, ColliderShape, CollisionLayers, Hitbox, Hitboxes, HitscanTarget,
    Layer, LayerMask, MoveInput, PhysicsWorld, Pose, PrimitiveShape, QueryFilter, Ray, RigidBody,
    ShotHit, draw_hitboxes, hitscan,
};

const SHOOTER: u64 = 1_000;
const BOT: u64 = 2_000;

/// A bot's hitboxes, feet at the entity origin: head 4x, body 1x, legs 0.75x (CS2-like).
fn bot_hitboxes() -> Hitboxes {
    let part = |name: &str, shape, y: f32, damage_multiplier| Hitbox {
        name: name.to_owned(),
        shape,
        offset: Pose::from_translation(Vec3::new(0.0, y, 0.0)),
        damage_multiplier,
    };
    Hitboxes {
        parts: vec![
            part("head", PrimitiveShape::Sphere { radius: 0.12 }, 1.62, 4.0),
            part(
                "body",
                PrimitiveShape::Box {
                    half_extents: Vec3::new(0.22, 0.3, 0.14),
                },
                1.2,
                1.0,
            ),
            part(
                "legs",
                PrimitiveShape::Capsule {
                    half_height: 0.3,
                    radius: 0.14,
                },
                0.5,
                0.75,
            ),
        ],
    }
}

fn shot_filter() -> QueryFilter {
    QueryFilter::new(LayerMask::from_layers(&[Layer::World, Layer::Hitbox])).excluding(SHOOTER)
}

/// A shooter at the origin and a bot 10 m ahead along -Z, both characters.
fn range() -> PhysicsWorld {
    let mut world = floor_world();
    let controller = CharacterController::default();
    world
        .add_character(SHOOTER, Vec3::ZERO, &controller, CollisionLayers::player())
        .expect("shooter");
    world
        .add_character(
            BOT,
            Vec3::new(0.0, 0.0, -10.0),
            &controller,
            CollisionLayers::bot(),
        )
        .expect("bot");
    world.refresh();
    world
}

fn aim_at(height: f32) -> Ray {
    let eye = Vec3::new(0.0, 1.6, 0.0);
    Ray::new(eye, Vec3::new(0.0, height, -10.0) - eye)
}

#[test]
fn head_body_and_legs_carry_their_multipliers() {
    let world = range();
    let hitboxes = bot_hitboxes();
    let target = HitscanTarget {
        id: BOT,
        pose: world.pose(BOT).expect("bot pose"),
        hitboxes: &hitboxes,
    };
    for (height, name, multiplier) in [(1.62, "head", 4.0), (1.2, "body", 1.0), (0.5, "legs", 0.75)]
    {
        match world.hitscan(aim_at(height), 100.0, &shot_filter(), &[target]) {
            Some(ShotHit::Hitbox(hit)) => {
                assert_eq!((hit.id, hit.hitbox.as_str()), (BOT, name));
                assert_eq!(hit.damage_multiplier, multiplier);
                assert!(
                    hit.distance > 9.5 && hit.distance < 10.0,
                    "{}",
                    hit.distance
                );
                assert!(hit.normal.z > 0.5, "faces the shooter: {}", hit.normal);
            }
            other => panic!("aiming at the {name}: {other:?}"),
        }
    }
    // Over the head the shot misses.
    assert_eq!(
        world.hitscan(aim_at(3.0), 100.0, &shot_filter(), &[target]),
        None
    );
    // Without the Hitbox layer, hitboxes are ignored: asking for the Bot layer hits the bot's
    // movement capsule instead.
    let capsules =
        QueryFilter::new(LayerMask::from_layers(&[Layer::World, Layer::Bot])).excluding(SHOOTER);
    let shot = world.hitscan(aim_at(1.2), 100.0, &capsules, &[target]);
    assert!(
        matches!(shot, Some(ShotHit::World(ref h)) if h.id == BOT),
        "{shot:?}"
    );
}

#[test]
fn walls_block_shots_unless_the_filter_ignores_them() {
    let mut world = range();
    // Cover 1.45 m high, 2 m in front of the bot: hides the body, not the head.
    static_box(
        &mut world,
        5,
        Vec3::new(0.0, 0.725, -8.0),
        Vec3::new(2.0, 0.725, 0.1),
        CollisionLayers::world(),
    );
    world.refresh();
    let hitboxes = bot_hitboxes();
    let target = HitscanTarget {
        id: BOT,
        pose: world.pose(BOT).expect("bot pose"),
        hitboxes: &hitboxes,
    };
    let body_shot = aim_at(1.2);
    match world.hitscan(body_shot, 100.0, &shot_filter(), &[target]) {
        Some(ShotHit::World(hit)) => assert_eq!(hit.id, 5, "the wall takes the bullet"),
        other => panic!("expected the wall: {other:?}"),
    }
    // Over the wall, the head is exposed.
    let head = world.hitscan(aim_at(1.62), 100.0, &shot_filter(), &[target]);
    assert!(
        matches!(head, Some(ShotHit::Hitbox(ref h)) if h.hitbox == "head"),
        "{head:?}"
    );
    // Hitboxes only: the wall is ignored.
    let through = world.hitscan(
        body_shot,
        100.0,
        &QueryFilter::from(Layer::Hitbox),
        &[target],
    );
    assert!(matches!(through, Some(ShotHit::Hitbox(ref h)) if h.hitbox == "body"));
}

#[test]
fn walls_block_shots_of_unlimited_range() {
    let mut world = range();
    // A wall 4.9 m from the shooter's eye, the bot's head behind it.
    static_box(
        &mut world,
        5,
        Vec3::new(0.0, 1.5, -5.0),
        Vec3::new(2.0, 1.5, 0.1),
        CollisionLayers::world(),
    );
    world.refresh();
    let hitboxes = bot_hitboxes();
    let target = HitscanTarget {
        id: BOT,
        pose: world.pose(BOT).expect("bot pose"),
        hitboxes: &hitboxes,
    };
    for reach in [100.0, f32::MAX, f32::INFINITY] {
        match world.hitscan(aim_at(1.62), reach, &shot_filter(), &[target]) {
            Some(ShotHit::World(hit)) => {
                assert_eq!(hit.id, 5, "range {reach}");
                assert!((hit.distance - 4.9).abs() < 1e-3, "{}", hit.distance);
            }
            other => panic!("range {reach}: the wall takes the bullet, got {other:?}"),
        }
    }
    // Without walls in the filter the head is hit at any range; nonsense ranges hit nothing.
    let heads_only = QueryFilter::from(Layer::Hitbox);
    let through = world.hitscan(aim_at(1.62), f32::INFINITY, &heads_only, &[target]);
    assert!(matches!(through, Some(ShotHit::Hitbox(ref h)) if h.hitbox == "head"));
    assert!(hitscan(aim_at(1.62), f32::INFINITY, &[target], None).is_some());
    for bad in [f32::NAN, -1.0] {
        assert_eq!(
            world.hitscan(aim_at(1.62), bad, &shot_filter(), &[target]),
            None
        );
        assert_eq!(hitscan(aim_at(1.62), bad, &[target], None), None);
    }
}

#[test]
fn sensors_never_stop_shots() {
    let mut world = range();
    // A trigger volume with the default layers (World) between the shooter and the bot.
    world
        .add_body(
            6,
            Pose::from_translation(Vec3::new(0.0, 1.5, -5.0)),
            &RigidBody::fixed(),
            &[Collider::new(ColliderShape::Box {
                half_extents: Vec3::new(2.0, 1.5, 1.0),
            })
            .as_sensor()],
            CollisionLayers::default(),
        )
        .expect("trigger");
    world.refresh();
    let hitboxes = bot_hitboxes();
    let target = HitscanTarget {
        id: BOT,
        pose: world.pose(BOT).expect("bot pose"),
        hitboxes: &hitboxes,
    };
    for filter in [shot_filter(), shot_filter().with_sensors()] {
        let shot = world.hitscan(aim_at(1.62), 100.0, &filter, &[target]);
        assert!(
            matches!(shot, Some(ShotHit::Hitbox(ref h)) if h.hitbox == "head"),
            "{shot:?}"
        );
    }
}

#[test]
fn hitboxes_are_tested_at_the_pose_the_caller_passes() {
    let mut world = range();
    // The bot peeks: at the previous tick it was at x = 0, now it is at x = 1.
    let previous = Transform::from_translation(Vec3::new(0.0, 0.0, -10.0));
    world
        .set_kinematic_target(BOT, Pose::from_translation(Vec3::new(1.0, 0.0, -10.0)))
        .expect("peek");
    world.step(DT).expect("step");
    let current = Transform::from_translation(world.pose(BOT).expect("pose").translation);
    // The player saw the frame interpolated at alpha = 0.25 (ADR-0009): x = 0.25.
    let seen = Pose::from(previous.interpolate(&current, 0.25));
    let hitboxes = bot_hitboxes();
    let at = |pose: Pose| HitscanTarget {
        id: BOT,
        pose,
        hitboxes: &hitboxes,
    };
    let eye = Vec3::new(0.25, 1.62, 0.0);
    let ray = Ray::new(eye, Vec3::NEG_Z);
    let on_screen = hitscan(ray, 100.0, &[at(seen)], Some(SHOOTER)).expect("hit as seen");
    assert_eq!(on_screen.hitbox, "head");
    assert!((on_screen.point.x - 0.25).abs() < 1e-5);
    // The same click tested at the end-of-tick pose misses the head (it is 0.75 m away).
    let late = hitscan(ray, 100.0, &[at(Pose::from(current))], Some(SHOOTER));
    assert!(late.as_ref().is_none_or(|h| h.hitbox != "head"), "{late:?}");
}

#[test]
fn hitboxes_never_touch_movement_or_world_queries() {
    let mut world = floor_world();
    let mut player = Player::spawn(&mut world, SHOOTER, Vec3::ZERO);
    // A target's hitboxes stand right in the player's path; they are not colliders.
    let hitboxes = bot_hitboxes();
    let target_pose = Pose::from_translation(Vec3::new(2.0, 0.0, 0.0));
    let forward = MoveInput {
        forward: 1.0,
        ..MoveInput::default()
    };
    for _ in 0..128 {
        player.tick(&mut world, &forward, FACE_X);
        world.step(DT).expect("step");
    }
    let feet = world.pose(SHOOTER).expect("pose").translation;
    assert!(feet.x > 4.0, "walked through the hitbox volume: {feet}");
    let ray = Ray::new(Vec3::new(-1.0, 1.62, 0.0), Vec3::X);
    assert!(
        world
            .raycast_all(ray, 100.0, &QueryFilter::default().excluding(SHOOTER))
            .is_empty(),
        "world queries never see hitboxes"
    );
    let target = HitscanTarget {
        id: BOT,
        pose: target_pose,
        hitboxes: &hitboxes,
    };
    let shot = world.hitscan(ray, 100.0, &shot_filter(), &[target]);
    assert!(matches!(shot, Some(ShotHit::Hitbox(ref h)) if h.hitbox == "head"));
}

#[test]
fn the_shooter_never_hits_itself() {
    let world = range();
    let hitboxes = bot_hitboxes();
    let own = HitscanTarget {
        id: SHOOTER,
        pose: world.pose(SHOOTER).expect("pose"),
        hitboxes: &hitboxes,
    };
    let bot = HitscanTarget {
        id: BOT,
        pose: world.pose(BOT).expect("pose"),
        hitboxes: &hitboxes,
    };
    // The ray starts inside the shooter's own head and capsule.
    let shot = world.hitscan(aim_at(1.62), 100.0, &shot_filter(), &[own, bot]);
    assert!(
        matches!(shot, Some(ShotHit::Hitbox(ref h)) if h.id == BOT),
        "{shot:?}"
    );
}

#[test]
fn hitbox_wireframes_follow_rotated_poses() {
    let hitboxes = bot_hitboxes();
    let pose = Pose::new(Vec3::new(3.0, 0.0, 0.0), Quat::from_rotation_y(0.7));
    let mut lines = DebugLines::default();
    draw_hitboxes(&mut lines, pose, &hitboxes);
    assert!(!lines.is_empty());
    let top = lines
        .lines()
        .iter()
        .map(|l| l.start.y.max(l.end.y))
        .fold(f32::MIN, f32::max);
    assert!((top - 1.74).abs() < 1e-3, "head top at 1.62 + 0.12: {top}");
}
