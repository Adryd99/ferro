//! Prefab composition, children and spawn order (ADR-0094, ADR-0095).

mod common;

use common::{BotBrain, Content, Peek, asset, world};
use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_scene::{
    Attachment, Dependency, MeshRenderer, Primitive, load_scene, propagate_transforms,
};
use serde_json::json;

const BOT: &str = r#"Prefab(
    components: {
        "BotBrain": (reaction_ms: 250, peek: Jiggle),
        "Health": (max: 150),
    },
    children: [
        (name: "head", transform: (pos: (0, 1.62, 0), scale: 0.28),
         components: { "MeshRenderer": (primitive: Sphere, material: "materials/red.ron") }),
        (name: "weapon", prefab: "prefabs/rifle.ron", transform: (pos: (0.25, 1.3, -0.3))),
    ],
)
"#;

const RANGE: &str = r#"Scene(
    seed: 7,
    entities: [
        (name: "bot_1", prefab: "prefabs/bot.ron", transform: (pos: (8, 0, 4), yaw_deg: 180),
         components: { "SpawnPoint": () },
         overrides: { "BotBrain": (peek: Wide), "Health": (current: 20) },
         children: [(name: "marker", transform: (pos: (0, 2, 0)))]),
        (name: "bot_2", prefab: "prefabs/bot.ron"),
        (name: "lamp", components: { "MeshRenderer": (primitive: Cube, material: "materials/red.ron") },
         overrides: { "MeshRenderer": (primitive: Sphere) }),
    ],
)
"#;

fn content() -> Content {
    let content = Content::new();
    content
        .file("prefabs/bot.ron", BOT)
        .file(
            "prefabs/rifle.ron",
            r#"Prefab(components: { "MeshRenderer": (primitive: Cube, material: "materials/black.ron") })"#,
        )
        .file("materials/red.ron", "Material(albedo_tint: (1, 0, 0))")
        .file("materials/black.ron", "Material(albedo_tint: (0, 0, 0), metallic_scale: 0.8)")
        .file("scenes/range.ron", RANGE);
    content
}

#[test]
fn prefab_components_then_components_then_overrides() {
    let content = content();
    let world = world();
    let scene = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/range.ron"),
    )
    .unwrap_or_else(|error| panic!("{}", common::listing(&error.diagnostics)));
    let names: Vec<&str> = scene.entities.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "bot_1",
            "bot_1/head",
            "bot_1/weapon",
            "bot_1/marker",
            "bot_2",
            "bot_2/head",
            "bot_2/weapon",
            "lamp"
        ],
        "file order, depth-first; prefab children before the entity's own"
    );
    let parents: Vec<Option<usize>> = scene.entities.iter().map(|e| e.parent).collect();
    assert_eq!(
        parents,
        [
            None,
            Some(0),
            Some(0),
            Some(0),
            None,
            Some(4),
            Some(4),
            None
        ]
    );
    let bot_1 = &scene.entities[0];
    assert_eq!(
        bot_1.components["BotBrain"],
        json!({"reaction_ms": 250, "peek": "Wide"})
    );
    assert_eq!(
        bot_1.components["Health"],
        json!({"max": 150, "current": 20})
    );
    assert_eq!(bot_1.components["SpawnPoint"], json!(null));
    let bot_2 = &scene.entities[4];
    assert_eq!(
        bot_2.components["BotBrain"],
        json!({"reaction_ms": 250, "peek": "Jiggle"}),
        "an instance's overrides do not leak into the prefab"
    );
    assert!(!bot_2.components.contains_key("SpawnPoint"));
    let lamp = &scene.entities[7];
    assert_eq!(
        lamp.components["MeshRenderer"]["primitive"],
        json!("Sphere")
    );

    // World transforms: the parent's composed with the local one.
    let marker = &scene.entities[3];
    assert!(
        marker
            .world
            .translation
            .abs_diff_eq(Vec3::new(8.0, 2.0, 4.0), 1e-5)
    );
    let head = &scene.entities[1];
    assert_eq!(head.world.scale, Vec3::splat(0.28));
    let weapon = &scene.entities[2];
    assert!(
        weapon
            .world
            .translation
            .abs_diff_eq(Vec3::new(7.75, 1.3, 4.3), 1e-5),
        "yaw 180 mirrors x and z of the local offset: {}",
        weapon.world.translation
    );
    assert_eq!(scene.materials.len(), 2);
    assert_eq!(
        scene.dependencies.get(&asset("prefabs/rifle.ron")),
        Some(&Dependency::Prefab)
    );
}

#[test]
fn spawned_scenes_are_consistent_and_load_identically() {
    let content = content();
    let mut first = world();
    let scene = load_scene(
        &content.root(),
        first.registry(),
        &asset("scenes/range.ron"),
    )
    .expect("valid");
    let entities = scene.spawn(&mut first).expect("spawn");
    let weapon = entities[2];
    assert_eq!(first.name_of(weapon), Some("bot_1/weapon"));
    let attachment = *first.get::<Attachment>(weapon).expect("attached");
    assert_eq!(attachment.parent, entities[0]);
    assert_eq!(attachment.local.translation, Vec3::new(0.25, 1.3, -0.3));
    assert_eq!(
        first.get::<MeshRenderer>(weapon).and_then(|m| m.primitive),
        Some(Primitive::Cube)
    );
    assert_eq!(
        first.get::<BotBrain>(entities[0]).map(|b| b.peek),
        Some(Peek::Wide)
    );
    assert!(
        first.get::<Attachment>(entities[0]).is_none(),
        "roots have no attachment"
    );

    // The loader wrote the world transforms the propagation computes.
    let loaded = first.state_hash().expect("hash");
    propagate_transforms(&mut first);
    assert_eq!(first.state_hash().expect("hash"), loaded);

    // Loading and spawning again gives the same state.
    let mut second = world();
    let again = load_scene(
        &content.root(),
        second.registry(),
        &asset("scenes/range.ron"),
    )
    .expect("valid");
    assert_eq!(again, scene);
    again.spawn(&mut second).expect("spawn");
    assert_eq!(second.state_hash().expect("hash"), loaded);
    assert_eq!(
        second.snapshot().expect("snapshot").canonical_json(),
        first.snapshot().expect("snapshot").canonical_json()
    );

    // Moving a parent moves its children at the next propagation.
    first
        .get_mut::<Transform>(entities[0])
        .expect("bot")
        .translation = Vec3::ZERO;
    propagate_transforms(&mut first);
    let marker = first
        .get::<Transform>(entities[3])
        .expect("marker")
        .translation;
    assert!(
        marker.abs_diff_eq(Vec3::new(0.0, 2.0, 0.0), 1e-5),
        "{marker}"
    );
}
