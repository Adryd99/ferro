//! Hitscan on the ECS (ADR-0009, ADR-0042): a shot from the player's eye hits a bot entity's
//! head hitbox, cover blocks it, the shooter never hits itself, and the poses the player saw at
//! the click (interpolated between two ticks) decide the hit, not the end of the tick.

mod common;

use common::ecs::{Sim, bot_hitboxes, character, floor, set_intent, static_box};
use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_ecs::Entity;
use ferro_physics::ecs::{self, body_id};
use ferro_physics::{
    CollisionLayers, Layer, LayerMask, MoveIntent, Pose, QueryFilter, Ray, ShotHit,
};

const EYE: Vec3 = Vec3::new(0.0, 1.6, 0.0);

/// The player at the origin, a bot 10 m ahead along -Z, low cover in between (top at 1 m) and a
/// back wall; both characters have hitboxes.
fn range() -> (Sim, Entity, Entity, Entity) {
    let mut sim = Sim::new();
    floor(&mut sim.world);
    let cover = static_box(
        &mut sim.world,
        "cover",
        Vec3::new(0.0, 0.5, -5.0),
        Vec3::new(2.0, 0.5, 0.2),
    );
    static_box(
        &mut sim.world,
        "back_wall",
        Vec3::new(0.0, 2.0, -20.0),
        Vec3::new(10.0, 2.0, 0.5),
    );
    let player = character(
        &mut sim.world,
        "player",
        Vec3::ZERO,
        CollisionLayers::player(),
    );
    let bot = character(
        &mut sim.world,
        "bot_1",
        Vec3::new(0.0, 0.0, -10.0),
        CollisionLayers::bot(),
    );
    for entity in [player, bot] {
        sim.world.insert(entity, bot_hitboxes()).expect("hitboxes");
    }
    sim.tick(|_| {});
    (sim, player, bot, cover)
}

fn aim_at(target: Vec3) -> Ray {
    Ray::new(EYE, target - EYE)
}

fn shots(shooter: Entity) -> QueryFilter {
    QueryFilter::new(LayerMask::from_layers(&[Layer::World, Layer::Hitbox]))
        .excluding_entity(shooter)
}

#[test]
fn a_shot_hits_the_bot_entity_in_the_head() {
    let (sim, player, bot, _) = range();
    let (entity, hit) = ecs::hitscan_at_transforms(
        &sim.world,
        aim_at(Vec3::new(0.0, 1.62, -10.0)),
        100.0,
        &shots(player),
    )
    .expect("hit");
    assert_eq!(entity, bot);
    assert_eq!(sim.world.name_of(entity), Some("bot_1"));
    match hit {
        ShotHit::Hitbox(hit) => {
            assert_eq!(hit.hitbox, "head");
            assert_eq!(hit.damage_multiplier, 4.0);
            assert_eq!(hit.id, body_id(bot));
            assert!((hit.distance - 9.88).abs() < 0.01, "{}", hit.distance);
        }
        other => panic!("expected the head, got {other:?}"),
    }
}

#[test]
fn cover_blocks_low_shots_and_the_shooter_never_hits_itself() {
    let (sim, player, bot, cover) = range();
    // Aimed low at the bot's feet, the ray meets the cover first (at about 0.98 m high).
    let legs = aim_at(Vec3::new(0.0, 0.3, -10.0));
    let (entity, hit) =
        ecs::hitscan_at_transforms(&sim.world, legs, 100.0, &shots(player)).expect("hit");
    assert_eq!(entity, cover);
    assert!(matches!(hit, ShotHit::World(_)), "{hit:?}");
    // The eye is inside the shooter's own head hitbox: without the exclusion it hits itself.
    let head = aim_at(Vec3::new(0.0, 1.62, -10.0));
    let unfiltered = QueryFilter::new(LayerMask::from_layers(&[Layer::World, Layer::Hitbox]));
    let (selfish, _) =
        ecs::hitscan_at_transforms(&sim.world, head, 100.0, &unfiltered).expect("hit");
    assert_eq!(selfish, player);
    // Without the Hitbox layer the shot goes through the bot to the back wall.
    let walls_only = QueryFilter::from(Layer::World).excluding_entity(player);
    let (wall, _) = ecs::hitscan_at_transforms(&sim.world, head, 100.0, &walls_only).expect("hit");
    assert_eq!(sim.world.name_of(wall), Some("back_wall"));
    assert_ne!(wall, bot);
}

#[test]
fn the_pose_seen_at_the_click_decides_the_hit() {
    let (mut sim, player, bot, _) = range();
    let before = Pose::from(*sim.world.get::<Transform>(bot).expect("bot"));
    // The bot strafes towards +X for a quarter of a second.
    set_intent(
        &mut sim.world,
        bot,
        MoveIntent {
            right: 1.0,
            ..MoveIntent::default()
        },
    );
    for _ in 0..32 {
        sim.tick(|_| {});
    }
    let after = Pose::from(*sim.world.get::<Transform>(bot).expect("bot"));
    let moved = after.translation.x - before.translation.x;
    assert!(moved > 0.3, "the bot strafed {moved} m");
    // The player clicked on the head as drawn at the start of the movement.
    let seen = aim_at(before.translation + Vec3::new(0.0, 1.62, 0.0));
    let at_click = ecs::hitscan(&sim.world, seen, 100.0, &shots(player), &[(bot, before)]);
    assert!(
        matches!(&at_click, Some((entity, ShotHit::Hitbox(hit))) if *entity == bot && hit.hitbox == "head"),
        "{at_click:?}"
    );
    // At the end of the tick the head is elsewhere: the same ray misses the bot.
    let at_end = ecs::hitscan_at_transforms(&sim.world, seen, 100.0, &shots(player));
    assert!(
        at_end.as_ref().is_none_or(|(entity, _)| *entity != bot),
        "{at_end:?}"
    );
    // Entities without hitboxes in the list are ignored; the walls still count.
    let cover_only = ecs::hitscan(
        &sim.world,
        aim_at(Vec3::new(0.0, 0.3, -10.0)),
        100.0,
        &shots(player),
        &[(sim.entity("floor"), Pose::IDENTITY)],
    );
    assert_eq!(cover_only.map(|(e, _)| e), Some(sim.entity("cover")));
}
