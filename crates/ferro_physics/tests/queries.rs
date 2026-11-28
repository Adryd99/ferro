//! Scene queries: closest hits, ordering, tie-breaking by id, layer filters, exclusion and when
//! changes become visible (ADR-0040).

mod common;

use common::{DT, static_box};
use ferro_core::math::Vec3;
use ferro_physics::{
    Collider, ColliderShape, CollisionLayers, Layer, LayerMask, PhysicsWorld, Pose, PrimitiveShape,
    QueryFilter, Ray, RigidBody,
};

const UNIT: Vec3 = Vec3::splat(0.5);

/// Boxes along +X: id 4 at x = 3, ids 2 and 9 overlapping at x = 5, id 1 at x = 8 (all World),
/// inserted in `order`.
fn lane(order: &[u64]) -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    for &id in order {
        let x = match id {
            4 => 3.0,
            2 | 9 => 5.0,
            _ => 8.0,
        };
        static_box(
            &mut world,
            id,
            Vec3::new(x, 0.0, 0.0),
            UNIT,
            CollisionLayers::world(),
        );
    }
    world.refresh();
    world
}

fn along_x() -> Ray {
    Ray::new(Vec3::ZERO, Vec3::X)
}

#[test]
fn raycast_returns_the_closest_hit_with_geometry() {
    let world = lane(&[1, 2, 4, 9]);
    let hit = world
        .raycast(along_x(), 100.0, &QueryFilter::default())
        .expect("hit");
    assert_eq!((hit.id, hit.collider), (4, 0));
    assert!((hit.distance - 2.5).abs() < 1e-5);
    assert!(hit.point.abs_diff_eq(Vec3::new(2.5, 0.0, 0.0), 1e-5));
    assert!(hit.normal.abs_diff_eq(Vec3::NEG_X, 1e-5));
    // Out of range, and a longer direction vector changes nothing (distances are meters).
    assert!(
        world
            .raycast(along_x(), 2.0, &QueryFilter::default())
            .is_none()
    );
    let long = Ray::new(Vec3::ZERO, Vec3::X * 10.0);
    assert_eq!(
        world.raycast(long, 100.0, &QueryFilter::default()),
        Some(hit)
    );
}

#[test]
fn ties_go_to_the_smaller_id_whatever_the_insertion_order() {
    for order in [[1, 2, 4, 9], [9, 4, 2, 1], [4, 9, 1, 2]] {
        let world = lane(&order);
        let past_the_first = QueryFilter::default().excluding(4);
        let hit = world
            .raycast(along_x(), 100.0, &past_the_first)
            .expect("hit");
        assert_eq!(hit.id, 2, "insertion order {order:?}");
        let swept = world
            .shapecast(
                &PrimitiveShape::Sphere { radius: 0.2 },
                Pose::IDENTITY,
                Vec3::X,
                100.0,
                &past_the_first,
            )
            .expect("shape hit");
        assert_eq!(swept.id, 2, "insertion order {order:?}");
        assert!((swept.distance - 4.3).abs() < 1e-3, "{}", swept.distance);
        assert!(swept.normal.abs_diff_eq(Vec3::NEG_X, 1e-3));
    }
}

#[test]
fn raycast_all_is_sorted_by_distance_then_id() {
    for order in [[1, 2, 4, 9], [9, 1, 4, 2]] {
        let world = lane(&order);
        let hits = world.raycast_all(along_x(), 100.0, &QueryFilter::default());
        let ids: Vec<_> = hits.iter().map(|h| h.id).collect();
        assert_eq!(ids, [4, 2, 9, 1], "insertion order {order:?}");
        let distances: Vec<_> = hits.iter().map(|h| h.distance).collect();
        assert!(distances.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(hits[1].distance, hits[2].distance);
    }
}

#[test]
fn overlap_lists_each_body_once_in_id_order() {
    let mut world = lane(&[9, 4, 1, 2]);
    // Body 3 has two colliders inside the probe.
    world
        .add_body(
            3,
            Pose::from_translation(Vec3::new(5.0, 2.0, 0.0)),
            &RigidBody::fixed(),
            &[
                Collider::new(ColliderShape::Sphere { radius: 0.3 }),
                Collider::new(ColliderShape::Sphere { radius: 0.3 })
                    .with_offset(Pose::from_translation(Vec3::new(0.0, -0.5, 0.0))),
            ],
            CollisionLayers::world(),
        )
        .expect("compound");
    world.refresh();
    let probe = PrimitiveShape::Box {
        half_extents: Vec3::new(2.5, 3.0, 1.0),
    };
    let ids = world.overlap(
        &probe,
        Pose::from_translation(Vec3::new(4.5, 0.0, 0.0)),
        &QueryFilter::default(),
    );
    assert_eq!(ids, [2, 3, 4, 9]);
    let nothing = world.overlap(
        &probe,
        Pose::from_translation(Vec3::new(0.0, 50.0, 0.0)),
        &QueryFilter::default(),
    );
    assert!(nothing.is_empty());
}

#[test]
fn layers_and_exclusion_filter_every_query() {
    let mut world = PhysicsWorld::default();
    static_box(
        &mut world,
        1,
        Vec3::new(2.0, 0.0, 0.0),
        UNIT,
        CollisionLayers::debris(),
    );
    static_box(
        &mut world,
        2,
        Vec3::new(4.0, 0.0, 0.0),
        UNIT,
        CollisionLayers::trigger(),
    );
    static_box(
        &mut world,
        3,
        Vec3::new(6.0, 0.0, 0.0),
        UNIT,
        CollisionLayers::world(),
    );
    world.refresh();
    let ray = along_x();
    let hit = |filter: QueryFilter| world.raycast(ray, 100.0, &filter).map(|h| h.id);
    assert_eq!(hit(QueryFilter::default()), Some(1));
    assert_eq!(hit(QueryFilter::from(Layer::World)), Some(3), "walls only");
    assert_eq!(hit(QueryFilter::from(Layer::Trigger)), Some(2));
    assert_eq!(hit(QueryFilter::default().excluding(1)), Some(2));
    assert_eq!(hit(QueryFilter::new(LayerMask::NONE)), None);
    let all: Vec<_> = world
        .raycast_all(
            ray,
            100.0,
            &QueryFilter::new(LayerMask::from_layers(&[Layer::World, Layer::Debris])),
        )
        .iter()
        .map(|h| h.id)
        .collect();
    assert_eq!(all, [1, 3]);
    let sphere = PrimitiveShape::Sphere { radius: 10.0 };
    assert_eq!(
        world.overlap(&sphere, Pose::IDENTITY, &QueryFilter::from(Layer::Trigger)),
        [2]
    );
    let swept = world.shapecast(
        &PrimitiveShape::Sphere { radius: 0.1 },
        Pose::IDENTITY,
        Vec3::X,
        100.0,
        &QueryFilter::from(Layer::World),
    );
    assert_eq!(swept.map(|h| h.id), Some(3));
}

#[test]
fn changes_become_visible_at_refresh_or_step() {
    let mut world = PhysicsWorld::default();
    let filter = QueryFilter::default();
    static_box(
        &mut world,
        1,
        Vec3::new(3.0, 0.0, 0.0),
        UNIT,
        CollisionLayers::world(),
    );
    assert!(world.has_pending_changes());
    assert!(
        world.raycast(along_x(), 10.0, &filter).is_none(),
        "not yet visible"
    );
    world.refresh();
    assert_eq!(
        world.raycast(along_x(), 10.0, &filter).map(|h| h.id),
        Some(1)
    );
    // A teleport shows up at the next step.
    world
        .set_pose(1, Pose::from_translation(Vec3::new(0.0, 5.0, 0.0)))
        .expect("teleport");
    assert!(
        world.raycast(along_x(), 10.0, &filter).is_some(),
        "old pose until the step"
    );
    world.step(DT).expect("step");
    assert!(world.raycast(along_x(), 10.0, &filter).is_none());
    let up = Ray::new(Vec3::ZERO, Vec3::Y);
    assert_eq!(world.raycast(up, 10.0, &filter).map(|h| h.id), Some(1));
    // A removal too.
    world.remove_body(1).expect("remove");
    world.refresh();
    assert!(world.raycast(up, 10.0, &filter).is_none());
    assert!(!world.has_pending_changes());
}

#[test]
fn degenerate_input_never_hits() {
    let world = lane(&[1, 2, 4, 9]);
    let filter = QueryFilter::default();
    let zero = Ray::new(Vec3::ZERO, Vec3::ZERO);
    let nan = Ray::new(Vec3::new(f32::NAN, 0.0, 0.0), Vec3::X);
    assert!(world.raycast(zero, 100.0, &filter).is_none());
    assert!(world.raycast(nan, 100.0, &filter).is_none());
    assert!(world.raycast_all(along_x(), -1.0, &filter).is_empty());
    assert!(world.raycast_all(along_x(), f32::NAN, &filter).is_empty());
    let bad_shape = PrimitiveShape::Sphere { radius: -1.0 };
    assert!(
        world
            .shapecast(&bad_shape, Pose::IDENTITY, Vec3::X, 10.0, &filter)
            .is_none()
    );
    assert!(
        world
            .shapecast(
                &PrimitiveShape::Sphere { radius: 0.1 },
                Pose::IDENTITY,
                Vec3::ZERO,
                10.0,
                &filter
            )
            .is_none()
    );
    assert!(
        world
            .overlap(&bad_shape, Pose::IDENTITY, &filter)
            .is_empty()
    );
}

#[test]
fn a_ray_starting_inside_a_solid_hits_at_zero() {
    let world = lane(&[4]);
    let inside = Ray::new(Vec3::new(3.0, 0.0, 0.0), Vec3::X);
    let hit = world
        .raycast(inside, 10.0, &QueryFilter::default())
        .expect("solid");
    assert_eq!((hit.id, hit.distance), (4, 0.0));
}

#[test]
fn an_infinite_distance_means_no_limit() {
    let world = lane(&[1, 2, 4, 9]);
    let filter = QueryFilter::default();
    let unlimited = world
        .raycast(along_x(), f32::INFINITY, &filter)
        .expect("hit");
    assert_eq!(Some(unlimited), world.raycast(along_x(), 100.0, &filter));
    assert_eq!(
        world.raycast_all(along_x(), f32::INFINITY, &filter),
        world.raycast_all(along_x(), 100.0, &filter)
    );
    let sphere = PrimitiveShape::Sphere { radius: 0.2 };
    let swept = world
        .shapecast(&sphere, Pose::IDENTITY, Vec3::X, f32::INFINITY, &filter)
        .expect("shape hit");
    assert_eq!(swept.id, 4);
    assert!((swept.distance - 2.3).abs() < 1e-3, "{}", swept.distance);
    assert!(
        world
            .shapecast(&sphere, Pose::IDENTITY, Vec3::NEG_X, f32::INFINITY, &filter)
            .is_none(),
        "nothing behind"
    );
    for bad in [f32::NAN, -1.0, f32::NEG_INFINITY] {
        assert!(world.raycast(along_x(), bad, &filter).is_none(), "{bad}");
        assert!(
            world
                .shapecast(&sphere, Pose::IDENTITY, Vec3::X, bad, &filter)
                .is_none(),
            "{bad}"
        );
    }
}

#[test]
fn sensors_are_seen_only_when_asked_for() {
    let mut world = PhysicsWorld::default();
    // A trigger volume built with the default layers (World) in front of a solid box.
    world
        .add_body(
            1,
            Pose::from_translation(Vec3::new(2.0, 0.0, 0.0)),
            &RigidBody::fixed(),
            &[Collider::new(ColliderShape::Box { half_extents: UNIT }).as_sensor()],
            CollisionLayers::default(),
        )
        .expect("sensor");
    static_box(
        &mut world,
        2,
        Vec3::new(6.0, 0.0, 0.0),
        UNIT,
        CollisionLayers::world(),
    );
    world.refresh();
    let solid = QueryFilter::from(Layer::World);
    let all = solid.with_sensors();
    let hit = |filter: &QueryFilter| world.raycast(along_x(), 100.0, filter).map(|h| h.id);
    assert_eq!(hit(&solid), Some(2), "rays pass through sensors");
    assert_eq!(hit(&all), Some(1));
    let ids = |filter: &QueryFilter| {
        world
            .raycast_all(along_x(), 100.0, filter)
            .iter()
            .map(|h| h.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&solid), [2]);
    assert_eq!(ids(&all), [1, 2]);
    let sphere = PrimitiveShape::Sphere { radius: 0.2 };
    let swept = |filter: &QueryFilter| {
        world
            .shapecast(&sphere, Pose::IDENTITY, Vec3::X, 100.0, filter)
            .map(|h| h.id)
    };
    assert_eq!(swept(&solid), Some(2));
    assert_eq!(swept(&all), Some(1));
    let around = PrimitiveShape::Sphere { radius: 10.0 };
    assert_eq!(world.overlap(&around, Pose::IDENTITY, &solid), [2]);
    assert_eq!(world.overlap(&around, Pose::IDENTITY, &all), [1, 2]);
}

#[test]
fn a_shapecast_starting_inside_reports_its_start() {
    let mut world = PhysicsWorld::default();
    world
        .add_body(
            4,
            Pose::from_translation(Vec3::new(0.0, 5.0, 0.0)),
            &RigidBody::fixed(),
            &[Collider::new(ColliderShape::Sphere { radius: 1.0 })],
            CollisionLayers::world(),
        )
        .expect("sphere");
    world.refresh();
    let probe = PrimitiveShape::Sphere { radius: 0.5 };
    let filter = QueryFilter::default();
    // Parry's ball-ball penetration geometry would give normal (0, 0.333, 0) and a point inside.
    let start = Pose::from_translation(Vec3::new(0.0, 5.5, 0.0));
    let inside = world
        .shapecast(&probe, start, Vec3::X, 10.0, &filter)
        .expect("overlapping");
    assert_eq!(inside.distance, 0.0);
    assert_eq!(inside.normal, Vec3::ZERO);
    assert_eq!(inside.point, start.translation);
    // From outside: a unit normal and the contact on the struck sphere.
    let outside = Pose::from_translation(Vec3::new(-5.0, 5.0, 0.0));
    let hit = world
        .shapecast(&probe, outside, Vec3::X, 10.0, &filter)
        .expect("hit");
    assert!((hit.distance - 3.5).abs() < 1e-4, "{}", hit.distance);
    assert!(hit.normal.abs_diff_eq(Vec3::NEG_X, 1e-4), "{}", hit.normal);
    assert!(
        hit.point.abs_diff_eq(Vec3::new(-1.0, 5.0, 0.0), 1e-4),
        "{}",
        hit.point
    );
}
