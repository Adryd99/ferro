//! Apps built from scene files, and their snapshot round trip (ADR-0097, DoD of M2): a scene
//! file loads, its state dumps to JSON and reloads identical, and the reloaded app continues
//! with the same hash at every tick.

use ferro_app::{
    AppBuilder, Game, PROPAGATE_TRANSFORMS, Phase, RestoreError, SceneAppError, SceneId,
};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{AssetPath, ContentRoot, Hash64, Transform, WorldRng};
use ferro_ecs::{Component, Resource, Snapshot, World};
use ferro_scene::Attachment;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Turns an entity around +Y every tick.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Spin {
    deg_per_s: f32,
}

/// Moves an entity by a random step every tick (uses the world RNG).
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Wander {
    step: f32,
}

fn spin(world: &mut World) {
    let dt = world.resource::<ferro_core::SimTime>().dt();
    for (_, (spin, transform)) in &mut world.query::<(&Spin, &mut Transform)>() {
        let turn = Quat::from_rotation_y((spin.deg_per_s * dt).to_radians());
        transform.rotation = (turn * transform.rotation).normalize();
    }
}

fn wander(world: &mut World) {
    let mut rng = world.resource_mut::<WorldRng>();
    let stream = rng.stream("wander");
    for (_, (wander, transform)) in &mut world.query::<(&Wander, &mut Transform)>() {
        let dx = stream.range(-wander.step..wander.step);
        let dz = stream.range(-wander.step..wander.step);
        transform.translation += Vec3::new(dx, 0.0, dz);
    }
}

fn setup(builder: &mut AppBuilder) {
    builder
        .register::<Spin>()
        .register::<Wander>()
        .add_system(Phase::Gameplay, "spin", spin)
        .add_system(Phase::Gameplay, "wander", wander)
        .seed(1);
}

const GAME: Game = Game {
    name: "test_game",
    description: "a spinning tower and a wanderer",
    content_dir: "unused: the tests pass their own content root",
    setup,
};

const SCENE: &str = r#"Scene(
    seed: 42,
    entities: [
        (name: "tower", transform: (pos: (0, 0, 0)), components: { "Spin": (deg_per_s: 90) },
         children: [
            (name: "arm", transform: (pos: (2, 1, 0)),
             children: [(name: "tip", transform: (pos: (0, 0, -1), scale: 0.5))]),
         ]),
        (name: "wanderer", transform: (pos: (5, 0, 5)), components: { "Wander": (step: 0.1) }),
    ],
)
"#;

fn content() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir_all(dir.path().join("scenes")).expect("folder");
    std::fs::write(dir.path().join("scenes/tower.ron"), SCENE).expect("write");
    std::fs::write(
        dir.path().join("scenes/broken.ron"),
        "Scene(entities: [(name: \"x\", components: { \"Spni\": () })])",
    )
    .expect("write");
    dir
}

fn scene() -> AssetPath {
    AssetPath::parse("scenes/tower.ron").expect("valid path")
}

/// Runs `ticks` ticks and returns the state hash after each.
fn hashes(app: &mut ferro_app::App, ticks: u64) -> Vec<Hash64> {
    (0..ticks)
        .map(|_| {
            app.tick();
            app.world().state_hash().expect("hash")
        })
        .collect()
}

#[test]
fn scene_apps_spawn_the_scene_with_its_seed_unless_one_is_given() {
    let dir = content();
    let root = ContentRoot::new(dir.path());
    let built = GAME.scene_app(&root, &scene(), None).expect("valid scene");
    let app = &built.app;
    assert_eq!(app.seed(), 42, "the scene's seed replaces the game's");
    let world = app.world();
    let names: Vec<&str> = world.entities().filter_map(|e| world.name_of(e)).collect();
    assert_eq!(names, ["tower", "tower/arm", "tower/arm/tip", "wanderer"]);
    let tip = world.find_by_name("tower/arm/tip").expect("tip");
    let arm = world.find_by_name("tower/arm").expect("arm");
    assert_eq!(world.get::<Attachment>(tip).map(|a| a.parent), Some(arm));
    assert_eq!(
        world.get::<Transform>(tip).map(|t| t.translation),
        Some(Vec3::new(2.0, 1.0, -1.0))
    );
    let systems: Vec<String> = app.systems().into_iter().map(|s| s.name).collect();
    assert_eq!(
        systems,
        [
            "gameplay_record_poses",
            "input_read",
            "input_record",
            "input_look",
            "input_bridge",
            "audio_begin_tick",
            "gameplay_eye_pitch",
            "gameplay_fire_hitscan",
            "spin",
            "wander",
            "physics_sync",
            "physics_characters",
            "physics_step",
            "physics_write_back",
            PROPAGATE_TRANSFORMS,
            "gameplay_shot_effects",
            "audio_listener",
            "audio_requests",
            "audio_emitters",
            "audio_log",
            "apply_commands",
            "physics_debug_draw"
        ],
        "propagation is the first PostUpdate system, the engine's subsystems around the game's \
         systems (ADR-0140), the gameplay first in its phases (ADR-0121)"
    );
    assert_eq!(built.scene.path, scene());
    assert!(world.registry().resource_names().contains(&"Environment"));

    let seeded = GAME
        .scene_app(&root, &scene(), Some(9))
        .expect("valid scene");
    assert_eq!(seeded.app.seed(), 9, "--seed wins");
    assert_eq!(seeded.app.world().resource::<WorldRng>().seed(), 9);

    match GAME.scene_app(
        &root,
        &AssetPath::parse("scenes/broken.ron").expect("path"),
        None,
    ) {
        Err(SceneAppError::Load(error)) => {
            assert_eq!(error.diagnostics.len(), 1);
            assert!(
                error.diagnostics[0]
                    .message
                    .contains("did you mean `Spin`?"),
                "{}",
                error.diagnostics[0].message
            );
        }
        other => panic!("expected load errors, got {other:?}"),
    }
}

#[test]
fn children_follow_a_moving_parent_every_tick() {
    let dir = content();
    let mut app = GAME
        .scene_app(&ContentRoot::new(dir.path()), &scene(), None)
        .expect("valid scene")
        .app;
    // One second at 90 degrees per second: the tower turns a quarter.
    for _ in 0..128 {
        app.tick();
    }
    let world = app.world();
    let tip = world.find_by_name("tower/arm/tip").expect("tip");
    let position = world.get::<Transform>(tip).expect("transform").translation;
    // (2, 1, -1) turned 90 degrees to the left around +Y is (-1, 1, -2).
    assert!(
        position.abs_diff_eq(Vec3::new(-1.0, 1.0, -2.0), 1e-3),
        "{position}"
    );
}

#[test]
fn a_restored_snapshot_continues_with_the_same_hash_at_every_tick() {
    let dir = content();
    let root = ContentRoot::new(dir.path());
    for warmup in [0, 37] {
        let mut original = GAME.scene_app(&root, &scene(), None).expect("valid").app;
        hashes(&mut original, warmup);
        // `ferro inspect` writes this file; `ferro sim --from` reads it back.
        let file = original
            .world()
            .snapshot()
            .expect("snapshot")
            .to_pretty_json();
        let snapshot = Snapshot::from_json(&file).expect("parse");
        assert_eq!(snapshot, original.world().snapshot().expect("snapshot"));

        let mut restored = GAME.scene_app(&root, &scene(), Some(5)).expect("valid").app;
        hashes(&mut restored, 3);
        restored.restore(&snapshot).expect("restore");
        let again = restored.world().snapshot().expect("snapshot");
        assert_eq!(
            again.canonical_json(),
            snapshot.canonical_json(),
            "byte for byte"
        );
        assert_eq!(again.hash(), snapshot.hash());
        assert_eq!(restored.current_tick(), original.current_tick());
        assert_eq!(restored.seed(), 42, "the seed comes from the snapshot");

        let expected = hashes(&mut original, 200);
        let actual = hashes(&mut restored, 200);
        assert_eq!(actual, expected, "after {warmup} ticks");
    }
}

/// Backend state the snapshot does not hold, like the physics world of ADR-0042: the sum of
/// every `Charge`, built on first use and then kept up to date incrementally.
#[derive(Resource, Debug)]
struct ChargeTotal(u64);

/// A level that grows by a step the backend decides.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Charge {
    level: u64,
}

/// Builds the backend from the components alone (the restore hook).
fn rebuild_total(world: &mut World) {
    let total = world
        .query::<&Charge>()
        .iter()
        .map(|(_, charge)| charge.level)
        .sum();
    world.insert_resource(ChargeTotal(total));
}

/// Grows every charge by a step read from the backend, then updates the backend.
fn charge(world: &mut World) {
    if world.get_resource::<ChargeTotal>().is_none() {
        rebuild_total(world);
    }
    let step = 1 + world.resource::<ChargeTotal>().0 % 7;
    let mut added = 0;
    for (_, charge) in &mut world.query::<&mut Charge>() {
        charge.level += step;
        added += step;
    }
    world.resource_mut::<ChargeTotal>().0 += added;
}

fn charge_setup(builder: &mut AppBuilder) {
    builder
        .register::<Charge>()
        .add_system(Phase::Gameplay, "charge", charge);
}

fn charge_setup_with_rebuild(builder: &mut AppBuilder) {
    charge_setup(builder);
    builder.add_restore("charge_total", rebuild_total);
}

const CHARGE_GAME: Game = Game {
    name: "charge_game",
    description: "charges grown by a backend outside the snapshot",
    content_dir: "unused: the tests pass their own content root",
    setup: charge_setup_with_rebuild,
};

const CHARGE_GAME_WITHOUT_REBUILD: Game = Game {
    name: "charge_game_without_rebuild",
    setup: charge_setup,
    ..CHARGE_GAME
};

const CHARGE_SCENE: &str = r#"Scene(entities: [
    (name: "a", components: { "Charge": (level: 1) }),
    (name: "b", components: { "Charge": (level: 2) }),
])
"#;

#[test]
fn restore_hooks_rebuild_backend_state_so_every_tick_hash_matches() {
    let dir = content();
    std::fs::write(dir.path().join("scenes/charge.ron"), CHARGE_SCENE).expect("write");
    let root = ContentRoot::new(dir.path());
    let scene = AssetPath::parse("scenes/charge.ron").expect("valid path");
    let mut original = CHARGE_GAME
        .scene_app(&root, &scene, None)
        .expect("valid")
        .app;
    // The engine's hooks run first (the gameplay's, then the physics rebuild): the game's own
    // hooks may read the physics world.
    assert_eq!(
        original.restore_hooks(),
        [
            ferro_app::gameplay::SHOT_EFFECTS_RESET,
            ferro_app::engine::PHYSICS_REBUILD,
            "charge_total"
        ]
    );
    hashes(&mut original, 20);
    let snapshot = original.world().snapshot().expect("snapshot");
    let expected = hashes(&mut original, 100);
    for (game, matches) in [(CHARGE_GAME, true), (CHARGE_GAME_WITHOUT_REBUILD, false)] {
        let mut restored = game.scene_app(&root, &scene, None).expect("valid").app;
        // Its backend now describes this app's own state at tick 3, not the snapshot's.
        hashes(&mut restored, 3);
        restored.restore(&snapshot).expect("restore");
        assert_eq!(
            restored.world().snapshot().expect("snapshot"),
            snapshot,
            "{}: the hook leaves the simulated state as restored",
            game.name
        );
        let actual = hashes(&mut restored, 100);
        assert_eq!(actual == expected, matches, "{}", game.name);
    }
}

#[test]
fn restore_rejects_foreign_snapshots_and_changes_nothing() {
    let dir = content();
    let root = ContentRoot::new(dir.path());
    let mut app = GAME.scene_app(&root, &scene(), None).expect("valid").app;
    let before = app.world().state_hash().expect("hash");
    let mut snapshot = app.world().snapshot().expect("snapshot");

    let mut other_rate = snapshot.clone();
    other_rate.resources.insert(
        "SimTime".to_owned(),
        serde_json::json!({"tick": 0, "rate": 64}),
    );
    let error = app.restore(&other_rate).expect_err("64 Hz");
    assert_eq!(
        error,
        RestoreError::TickRate {
            snapshot: 64,
            app: 128
        }
    );
    assert_eq!(
        error.to_diagnostic("snap.json").field.as_deref(),
        Some("resources.SimTime.rate")
    );

    snapshot.resources.remove("WorldRng");
    assert_eq!(
        app.restore(&snapshot),
        Err(RestoreError::MissingResource {
            resource: "WorldRng"
        })
    );

    let mut bad = app.world().snapshot().expect("snapshot");
    bad.entities[0]
        .components
        .insert("Spin".to_owned(), serde_json::json!({"deg_per_s": "fast"}));
    let error = app.restore(&bad).expect_err("invalid value");
    assert!(matches!(error, RestoreError::Snapshot(_)), "{error}");
    assert_eq!(
        error.to_diagnostic("snap.json").field.as_deref(),
        Some("entities[0].components.Spin.deg_per_s")
    );
    assert_eq!(
        app.world().state_hash().expect("hash"),
        before,
        "nothing changed"
    );
}

#[test]
fn the_registry_lists_engine_and_game_types() {
    let registry = GAME.registry();
    for component in [
        "Attachment",
        "AudioEmitter",
        "CharacterController",
        "Collider",
        "Eye",
        "Hitscan",
        "InputControlled",
        "MeshRenderer",
        "PoseHistory",
        "Spin",
        "Transform",
        "ViewAngles",
        "Wander",
    ] {
        assert!(registry.contains(component), "{component}");
    }
    assert_eq!(
        registry.resource_names(),
        [
            "Environment",
            "InputFrame",
            "LookSettings",
            "PhysicsConfig",
            "SimTime",
            "Style",
            "WorldRng"
        ]
    );
    assert_eq!(
        registry.event_names(),
        ["Despawned", "PlaySound", "Shot", "Spawned", "StopSound"]
    );
    assert_eq!(
        SceneId::parse("scenes/tower.ron").map(|id| id.to_string()),
        Ok("scenes/tower.ron".to_owned())
    );
}

/// A 1 m cube with its base at the origin, as `ferro import` writes it (ADR-0034).
const CUBE: &str = "CollisionAsset(\n    shapes: [\n        ConvexHull(points: [(-0.5, 0, -0.5), (0.5, 0, -0.5), (-0.5, 1, -0.5), (0.5, 1, -0.5), (-0.5, 0, 0.5), (0.5, 0, 0.5), (-0.5, 1, 0.5), (0.5, 1, 0.5)]),\n    ],\n)\n";

#[test]
fn collision_files_have_their_bodies_before_tick_0_and_rebuild_the_world_when_changed() {
    let dir = tempfile::tempdir().expect("temporary folder");
    for (file, text) in [
        ("processed/props/crate.collision.ron", CUBE),
        (
            "prefabs/crate.ron",
            "Prefab(components: {\"CollisionFile\": (collision: \
             \"processed/props/crate.collision.ron\")})\n",
        ),
        (
            "scenes/props.ron",
            "Scene(entities: [(name: \"crate\", prefab: \"prefabs/crate.ron\", transform: \
             (pos: (2, 0, 0)))])\n",
        ),
    ] {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, text).expect("write");
    }
    let scene = AssetPath::parse("scenes/props.ron").expect("a path");
    let built = GAME
        .scene_app(&ContentRoot::new(dir.path()), &scene, None)
        .expect("the scene loads");
    let world = built.app.world();
    // Read through the content folder given to `scene_app_with` (ADR-0211): no issue, and a
    // query before the first tick (as the gameplay of tick 0 makes) hits the prop.
    let issues = world.resource::<ferro_physics::PhysicsWorld>().issues();
    assert!(issues.is_empty(), "{issues:?}");
    let prop = world.find_by_name("crate").expect("the prop");
    let hit = ferro_physics::ecs::raycast(
        world,
        ferro_physics::Ray::new(Vec3::new(-5.0, 0.5, 0.0), Vec3::X),
        100.0,
        &ferro_physics::QueryFilter::default(),
    );
    assert_eq!(
        hit.map(|(entity, ray)| (entity, ray.collider)),
        Some((prop, 0))
    );
    // The file is a dependency of the scene, and a change of it rebuilds the world.
    let collision = AssetPath::parse("processed/props/crate.collision.ron").expect("a path");
    assert!(built.scene.dependencies.contains_key(&collision));
    let plan =
        ferro_app::ReloadPlan::new(std::slice::from_ref(&collision), &built.scene.dependencies);
    assert_eq!(plan.world, [collision]);
}

#[test]
fn builtin_scenes_keep_their_own_systems_without_the_gameplay() {
    // The demo arena has its own private `Shot` event: the engine's gameplay (ADR-0121) is only
    // in the apps of a `Game`.
    let app = ferro_app::demo::arena::SCENE
        .build(None)
        .expect("the arena builds");
    let systems: Vec<String> = app.systems().into_iter().map(|s| s.name).collect();
    assert!(
        systems.iter().all(|name| !name.starts_with("gameplay_")),
        "{systems:?}"
    );
    let registry = app.world().registry();
    assert!(!registry.contains("PoseHistory") && !registry.contains("Hitscan"));
    assert!(registry.event_names().contains(&"Shot"), "the arena's own");
}
