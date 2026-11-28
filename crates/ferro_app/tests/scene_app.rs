//! Apps built from scene files, and their snapshot round trip (ADR-0097, DoD of M2): a scene
//! file loads, its state dumps to JSON and reloads identical, and the reloaded app continues
//! with the same hash at every tick.

use ferro_app::{
    AppBuilder, Game, PROPAGATE_TRANSFORMS, Phase, RestoreError, SceneAppError, SceneId,
};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{AssetPath, ContentRoot, Hash64, Transform, WorldRng};
use ferro_ecs::{Component, Snapshot, World};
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
            "input_read",
            "input_record",
            "input_look",
            "input_bridge",
            "audio_begin_tick",
            "spin",
            "wander",
            "physics_sync",
            "physics_characters",
            "physics_step",
            "physics_write_back",
            PROPAGATE_TRANSFORMS,
            "audio_listener",
            "audio_requests",
            "audio_emitters",
            "audio_log",
            "apply_commands",
            "physics_debug_draw"
        ],
        "propagation is the first PostUpdate system, the engine's subsystems around the game's \
         systems (ADR-0140)"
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
        "InputControlled",
        "MeshRenderer",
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
        ["Despawned", "PlaySound", "Spawned", "StopSound"]
    );
    assert_eq!(
        SceneId::parse("scenes/tower.ron").map(|id| id.to_string()),
        Ok("scenes/tower.ron".to_owned())
    );
}
