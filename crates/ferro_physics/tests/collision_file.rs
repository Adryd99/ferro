//! Collision files in the ECS (ADR-0130): a scene whose prefab has a `CollisionFile` gets one
//! collider per shape of the file, in file order, read through the content folder; rays hit
//! them with the collider index of the shape; the `Transform` scale scales them; problems name
//! the file and the shape; the bodies are the same in every run and after a restore.

mod common;

use std::path::Path;

use common::ecs::Sim;
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, CollisionAsset, CollisionShape, ContentRoot, SimTime, Transform};
use ferro_ecs::{Entity, World};
use ferro_physics::ecs::{self, body_id};
use ferro_physics::{
    Collider, ColliderShape, CollisionFile, CollisionFiles, CollisionShapes, PhysicsError,
    PhysicsWorld, QueryFilter, Ray, RayHit,
};

const COLLISION: &str = "processed/props/crate.collision.ron";

const PREFAB: &str = r#"// A crate imported with `ferro import --profile prop`.
Prefab(
    components: {
        "CollisionFile": (collision: "processed/props/crate.collision.ron"),
    },
)
"#;

const SCENE: &str = r#"Scene(
    seed: 3,
    entities: [
        (name: "crate_a", prefab: "prefabs/crate.ron", transform: (pos: (0, 0, 0))),
        (name: "crate_b", prefab: "prefabs/crate.ron",
         transform: (pos: (5, 0, 0), yaw_deg: 90, scale: 2)),
    ],
)
"#;

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

/// The crate's collision: shape 0 a 1 m cube hull with its base at y = 0, shape 1 a 2 x 2 m
/// shelf (two triangles) at y = 2.
fn crate_collision() -> CollisionAsset {
    let mut cube = Vec::new();
    for x in [-0.5, 0.5] {
        for y in [0.0, 1.0] {
            for z in [-0.5, 0.5] {
                cube.push([x, y, z]);
            }
        }
    }
    CollisionAsset {
        shapes: vec![
            CollisionShape::ConvexHull { points: cube },
            CollisionShape::TriMesh {
                vertices: vec![
                    [-1.0, 2.0, -1.0],
                    [1.0, 2.0, -1.0],
                    [1.0, 2.0, 1.0],
                    [-1.0, 2.0, 1.0],
                ],
                indices: vec![[0, 2, 1], [0, 3, 2]],
            },
        ],
    }
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
    std::fs::write(path, text).expect("write");
}

/// A content folder with the crate's collision file, prefab and a scene of two crates.
fn content(collision: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    write(dir.path(), COLLISION, collision);
    write(dir.path(), "prefabs/crate.ron", PREFAB);
    write(dir.path(), "scenes/props.ron", SCENE);
    dir
}

fn crate_text() -> String {
    crate_collision().to_ron().expect("ron")
}

/// A world with the scene and the physics types and the scene of `root` spawned, before any
/// physics system ran; `files` are its collision files (without them, the resource that
/// `ecs::register` inserts, which has no content folder).
fn spawned(root: &Path, files: Option<CollisionFiles>) -> World {
    let mut world = World::new();
    world
        .register_resource::<SimTime>()
        .expect("register SimTime");
    world.insert_resource(SimTime::default());
    ferro_scene::register(&mut world).expect("scene types");
    ecs::register(&mut world).expect("physics types");
    if let Some(files) = files {
        world.insert_resource(files);
    }
    let scene = ferro_scene::load_scene(
        &ContentRoot::new(root),
        world.registry(),
        &asset("scenes/props.ron"),
    )
    .unwrap_or_else(|error| panic!("the scene loads: {error}"));
    scene.spawn(&mut world).expect("spawn");
    world
}

/// A world with the scene and the physics, collision files read from `root`, spawned and synced
/// by one tick.
fn scene_world(root: &Path) -> Sim {
    let files = CollisionFiles::new(ContentRoot::new(root));
    let mut sim = Sim::from_world(spawned(root, Some(files)));
    sim.tick(|_| {});
    sim
}

fn cast(world: &World, origin: Vec3, direction: Vec3) -> Option<(Entity, RayHit)> {
    ecs::raycast(
        world,
        Ray::new(origin, direction),
        100.0,
        &QueryFilter::default(),
    )
}

fn issue_of(sim: &Sim, entity: Entity) -> ferro_physics::ecs::PhysicsIssue {
    let issues = sim.world.resource::<PhysicsWorld>().issues();
    issues
        .into_iter()
        .find(|issue| issue.entity == Some(entity))
        .unwrap_or_else(|| panic!("an issue for {entity}"))
}

#[test]
fn a_scene_with_collision_files_is_hit_by_rays() {
    let dir = content(&crate_text());
    let sim = scene_world(dir.path());
    let (crate_a, crate_b) = (sim.entity("crate_a"), sim.entity("crate_b"));
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());

    // Shape 0, the cube, from the side: collider 0 of the body.
    let (hit, ray) = cast(&sim.world, Vec3::new(-5.0, 0.5, 0.0), Vec3::X).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_a, 0));
    assert!((ray.point.x + 0.5).abs() < 1e-4, "{ray:?}");
    assert_eq!(ray.id, body_id(crate_a));
    // Shape 1, the shelf, from above: collider 1.
    let (hit, ray) = cast(&sim.world, Vec3::new(0.8, 5.0, 0.8), -Vec3::Y).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_a, 1));
    assert!((ray.distance - 3.0).abs() < 1e-4, "{ray:?}");

    // The second crate is scaled 2x: its cube spans 2 m, from x = 4 to 6, up to y = 2.
    let (hit, ray) = cast(&sim.world, Vec3::new(10.0, 1.5, 0.0), -Vec3::X).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_b, 0));
    assert!((ray.point.x - 6.0).abs() < 1e-4, "{ray:?}");
    // Its shelf is at y = 4, rotated by the yaw but still 4 x 4 m.
    let (hit, ray) = cast(&sim.world, Vec3::new(6.7, 9.0, 1.7), -Vec3::Y).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_b, 1));
    assert!((ray.point.y - 4.0).abs() < 1e-4, "{ray:?}");
    assert!(
        cast(&sim.world, Vec3::new(5.0, 2.5, -5.0), Vec3::Z).is_none(),
        "between the cube and the shelf there is nothing"
    );
    // The file was read once for both crates.
    let files = sim.world.resource::<CollisionFiles>();
    assert_eq!(files.paths().collect::<Vec<_>>(), [&asset(COLLISION)]);
}

#[test]
fn the_same_file_gives_the_same_bodies_in_every_run() {
    let dir = content(&crate_text());
    let mut first = scene_world(dir.path());
    let mut second = scene_world(dir.path());
    let rays = [
        Ray::new(Vec3::new(-5.0, 0.5, 0.1), Vec3::X),
        Ray::new(Vec3::new(20.0, 3.0, 0.3), Vec3::new(-1.0, -0.2, 0.0)),
        Ray::new(Vec3::new(5.5, 9.0, 0.5), -Vec3::Y),
    ];
    for _ in 0..16 {
        for ray in rays {
            let a = ecs::raycast_all(&first.world, ray, 100.0, &QueryFilter::default());
            let b = ecs::raycast_all(&second.world, ray, 100.0, &QueryFilter::default());
            assert!(!a.is_empty());
            assert_eq!(a, b, "same entities, colliders, points and normals");
        }
        assert_eq!(first.hash(), second.hash());
        first.tick(|_| {});
        second.tick(|_| {});
    }
}

#[test]
fn problems_name_the_file_and_the_shape() {
    // Shape 1 is a flat hull: the file cannot make a body, and it says where.
    let flat = "CollisionAsset(\n    shapes: [\n        ConvexHull(points: [(0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1)]),\n        ConvexHull(points: [(0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0)]),\n    ],\n)\n";
    let dir = content(flat);
    let sim = scene_world(dir.path());
    let crate_a = sim.entity("crate_a");
    assert!(
        !sim.world
            .resource::<PhysicsWorld>()
            .contains(body_id(crate_a))
    );
    let issue = issue_of(&sim, crate_a);
    assert_eq!(issue.field.as_deref(), Some("CollisionFile.collision"));
    let PhysicsError::CollisionFile { path, problems, .. } = &issue.error else {
        panic!("a collision file error: {issue}");
    };
    assert_eq!(path, COLLISION);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].file.as_deref(), Some(COLLISION));
    assert_eq!(problems[0].field.as_deref(), Some("shapes[1].points"));
    assert_eq!((problems[0].line, problems[0].column), (Some(4), Some(20)));
    let text = issue.to_string();
    assert!(
        text.starts_with(&format!(
            "physics_sync: entity {crate_a}: {COLLISION}:4:20: error: shape 1 (`ConvexHull`)"
        )),
        "{text}"
    );
    // Every entity with the file has the problem.
    assert_eq!(sim.world.resource::<PhysicsWorld>().issues().len(), 2);
}

#[test]
fn missing_files_and_conflicting_components_are_issues() {
    let dir = content(&crate_text());
    let mut sim = scene_world(dir.path());
    let crate_a = sim.entity("crate_a");
    let crate_b = sim.entity("crate_b");
    // Another letter case: an issue, not a body (ADR-0093 holds on every platform).
    let wrong = sim
        .world
        .spawn((
            Transform::from_translation(Vec3::new(0.0, 0.0, 9.0)),
            CollisionFile::new(asset("processed/props/Crate.collision.ron")),
        ))
        .expect("spawn");
    // A Collider and a CollisionFile on one entity: neither wins.
    sim.world
        .insert(
            crate_a,
            Collider::new(ColliderShape::Sphere { radius: 1.0 }),
        )
        .expect("collider");
    // A scale that cannot scale the shapes.
    sim.world
        .get_mut::<Transform>(crate_b)
        .expect("transform")
        .scale = Vec3::new(1.0, 0.0, 1.0);
    sim.tick(|_| {});

    let missing = issue_of(&sim, wrong);
    assert_eq!(missing.field.as_deref(), Some("CollisionFile.collision"));
    assert!(missing.to_string().contains("letter case"), "{missing}");
    assert!(
        !sim.world
            .resource::<PhysicsWorld>()
            .contains(body_id(wrong))
    );
    let both = issue_of(&sim, crate_a);
    assert!(
        matches!(both.error, PhysicsError::TwoColliderSources { .. }),
        "{both}"
    );
    assert!(both.to_string().contains("keep one"), "{both}");
    // The bodies they had stay as they were until the components are fixed (ADR-0042).
    let physics = sim.world.resource::<PhysicsWorld>();
    assert!(physics.contains(body_id(crate_a)) && physics.contains(body_id(crate_b)));
    drop(physics);
    let scale = issue_of(&sim, crate_b);
    assert_eq!(scale.field.as_deref(), Some("Transform.scale"));

    // Fixed components: no issues, and the cube of crate_a is back.
    sim.world.remove::<Collider>(crate_a);
    sim.world
        .get_mut::<Transform>(crate_b)
        .expect("transform")
        .scale = Vec3::ONE;
    assert!(sim.world.despawn(wrong));
    sim.tick(|_| {});
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());
    let (hit, ray) = cast(&sim.world, Vec3::new(-5.0, 0.5, 0.0), Vec3::X).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_a, 0));
}

#[test]
fn a_changed_scale_rebuilds_the_colliders() {
    let dir = content(&crate_text());
    let mut sim = scene_world(dir.path());
    let crate_a = sim.entity("crate_a");
    let side = |sim: &Sim| {
        cast(&sim.world, Vec3::new(-5.0, 0.25, 0.0), Vec3::X)
            .map(|(_, ray)| ray.point.x)
            .expect("a hit")
    };
    assert!((side(&sim) + 0.5).abs() < 1e-4);
    sim.world
        .get_mut::<Transform>(crate_a)
        .expect("transform")
        .scale = Vec3::new(3.0, 1.0, 1.0);
    sim.tick(|_| {});
    assert!((side(&sim) + 1.5).abs() < 1e-4, "{}", side(&sim));
}

#[test]
fn a_restored_world_rebuilds_the_same_bodies_without_reading_again() {
    let dir = content(&crate_text());
    let mut sim = scene_world(dir.path());
    sim.tick(|_| {});
    let snapshot = sim.world.snapshot().expect("snapshot");
    let ray = Ray::new(Vec3::new(10.0, 0.5, 0.2), -Vec3::X);
    let before = ecs::raycast_all(&sim.world, ray, 100.0, &QueryFilter::default());
    assert_eq!(before.len(), 2, "both crates");

    // The world keeps what it read: the file can even be gone.
    std::fs::remove_file(dir.path().join(COLLISION)).expect("remove");
    sim.world.restore(&snapshot).expect("restore");
    ecs::rebuild(&mut sim.world);
    let after = ecs::raycast_all(&sim.world, ray, 100.0, &QueryFilter::default());
    assert_eq!(after, before);
    let hash = sim.hash();
    sim.tick(|_| {});
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());
    assert_eq!(hash, snapshot.hash(), "restored exactly");
}

#[test]
fn worlds_without_a_content_folder_use_the_files_given_in_code() {
    let mut sim = Sim::new();
    let path = asset(COLLISION);
    let crate_a = sim
        .world
        .spawn((Transform::default(), CollisionFile::new(path.clone())))
        .expect("spawn");
    sim.tick(|_| {});
    let issue = issue_of(&sim, crate_a);
    assert!(
        issue
            .to_string()
            .contains("CollisionFiles::new(content_root)"),
        "{issue}"
    );
    // A world made in code gives its files in code (a new resource: the old one keeps what it
    // could not read).
    let mut files = CollisionFiles::default();
    let shapes = CollisionShapes::from_asset(&crate_collision(), COLLISION).expect("valid");
    files.insert(path, shapes);
    sim.world.insert_resource(files);
    sim.tick(|_| {});
    assert!(sim.world.resource::<PhysicsWorld>().issues().is_empty());
    let (hit, ray) = cast(&sim.world, Vec3::new(0.0, 5.0, 0.0), -Vec3::Y).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_a, 1));

    // Shapes given again for the path replace the colliders of the bodies that use it, as in
    // a world rebuilt with them.
    let shelf_at = |height: f32| CollisionAsset {
        shapes: vec![CollisionShape::TriMesh {
            vertices: vec![
                [-1.0, height, -1.0],
                [1.0, height, -1.0],
                [1.0, height, 1.0],
                [-1.0, height, 1.0],
            ],
            indices: vec![[0, 2, 1], [0, 3, 2]],
        }],
    };
    let higher = CollisionShapes::from_asset(&shelf_at(3.0), COLLISION).expect("valid");
    sim.world
        .resource_mut::<CollisionFiles>()
        .insert(asset(COLLISION), higher);
    sim.tick(|_| {});
    let (hit, ray) = cast(&sim.world, Vec3::new(0.0, 5.0, 0.0), -Vec3::Y).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_a, 0), "one shape now: {ray:?}");
    assert!((ray.distance - 2.0).abs() < 1e-4, "{ray:?}");
}

#[test]
fn a_world_given_its_content_folder_after_a_rebuild_has_the_bodies_before_its_first_tick() {
    // An app that builds its world before it knows the content folder (the CLI, ADR-0130): the
    // first rebuild cannot read the file, the one after `CollisionFiles::new` can, and the
    // bodies exist before any tick, so the gameplay of tick 0 already hits them.
    let dir = content(&crate_text());
    let mut world = spawned(dir.path(), None);
    ecs::rebuild(&mut world);
    let issues = world.resource::<PhysicsWorld>().issues();
    assert_eq!(issues.len(), 2, "both crates: {issues:?}");
    assert!(
        issues[0].to_string().contains("no content folder"),
        "{}",
        issues[0]
    );
    world.insert_resource(CollisionFiles::new(ContentRoot::new(dir.path())));
    ecs::rebuild(&mut world);
    assert!(world.resource::<PhysicsWorld>().issues().is_empty());
    let crate_a = world.find_by_name("crate_a").expect("crate_a");
    let (hit, ray) = cast(&world, Vec3::new(-5.0, 0.5, 0.0), Vec3::X).expect("a hit");
    assert_eq!((hit, ray.collider), (crate_a, 0));
}
