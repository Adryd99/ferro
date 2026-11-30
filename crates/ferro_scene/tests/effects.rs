//! Particle emitters, decals, shot effects and the decal flag of materials in scene files
//! (ADR-0154, ADR-0155): they load with their defaults, their effect and sound files must exist
//! and are dependencies of the scene, and values outside their limits are reported at the field,
//! in the file where they are written.

mod common;

use common::{Content, asset, at, listing, world};
use ferro_scene::{
    BulletHole, Decal, DecalCell, DecalImage, Dependency, ParticleEmitter, ShotEffects,
    load_material, load_scene,
};

/// A minimal valid particle file (the scene loader checks only that it exists).
const EFFECT: &str = "ParticleEffect(emitters: [(spawn: (bursts: [(time: 0.0, count: 1)]))])\n";

#[test]
fn effects_load_with_their_defaults_and_their_files_are_dependencies() {
    let content = Content::new();
    content
        .file("particles/smoke.ron", EFFECT)
        .file("particles/flash.ron", EFFECT)
        .file("particles/sparks.ron", EFFECT)
        .file(
            "sounds/shot.ron",
            "SoundDef(files: [\"sounds/shot.wav\"])\n",
        )
        .file(
            "prefabs/shooter.ron",
            r#"Prefab(components: {
    "ShotEffects": (
        muzzle: ["particles/flash.ron"],
        impact: ["particles/sparks.ron"],
        hole: (roughness: 0.95),
        sound: "sounds/shot.ron",
    ),
})
"#,
        )
        .file(
            "scenes/fx.ron",
            r#"Scene(
    entities: [
        (name: "smoke", components: {
            "ParticleEmitter": (effect: "particles/smoke.ron", looping: true, start_delay: -3),
        }),
        (name: "arrow", transform: (pos: (0, 0, -1)),
         components: { "Decal": (image: Cell(Arrow), size: (0.45, 0.3, 0.75)) }),
        (name: "player", prefab: "prefabs/shooter.ron"),
    ],
)
"#,
        );
    let mut world = world();
    let scene = load_scene(&content.root(), world.registry(), &asset("scenes/fx.ron"))
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    for file in [
        "particles/smoke.ron",
        "particles/flash.ron",
        "particles/sparks.ron",
        "sounds/shot.ron",
    ] {
        assert_eq!(
            scene.dependencies.get(&asset(file)),
            Some(&Dependency::Asset),
            "{file}"
        );
    }
    scene.spawn(&mut world).expect("spawn");
    let smoke = world.find_by_name("smoke").expect("smoke");
    assert_eq!(
        *world.get::<ParticleEmitter>(smoke).expect("an emitter"),
        ParticleEmitter {
            looping: true,
            start_delay: -3.0,
            ..ParticleEmitter::new(asset("particles/smoke.ron"))
        }
    );
    let arrow = world.find_by_name("arrow").expect("arrow");
    assert_eq!(
        *world.get::<Decal>(arrow).expect("a decal"),
        Decal {
            size: [0.45, 0.3, 0.75],
            ..Decal::new(DecalImage::Cell(DecalCell::Arrow))
        }
    );
    let player = world.find_by_name("player").expect("player");
    let effects = world
        .get::<ShotEffects>(player)
        .expect("shot effects")
        .clone();
    assert_eq!(effects.muzzle, [asset("particles/flash.ron")]);
    assert_eq!(effects.sound, Some(asset("sounds/shot.ron")));
    assert_eq!(
        effects.hole,
        Some(BulletHole {
            roughness: Some(0.95),
            ..BulletHole::default()
        })
    );
}

#[test]
fn missing_files_and_out_of_range_values_are_reported_where_written() {
    let content = Content::new();
    content
        .file("particles/sparks.ron", EFFECT)
        .file(
            "prefabs/gun.ron",
            "Prefab(\n    components: { \"ShotEffects\": (tracer_speed: 0) },\n)\n",
        )
        .file(
            "scenes/bad.ron",
            r#"Scene(
    entities: [
        (name: "smoke", components: { "ParticleEmitter": (effect: "particles/smok.ron") }),
        (name: "sign", components: { "Decal": (image: Cell(Dirt), opacity: 2, size: (1, 0, 1)) }),
        (name: "gun", prefab: "prefabs/gun.ron",
         overrides: { "ShotEffects": (impact: ["particles/sparks.ron"], hole: (size: -1)) }),
    ],
)
"#,
        );
    let world = world();
    let error = load_scene(&content.root(), world.registry(), &asset("scenes/bad.ron"))
        .expect_err("broken");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 5, "{}", listing(diagnostics));

    let missing = at(diagnostics, "scenes/bad.ron", 3, 67);
    assert_eq!(
        missing.field.as_deref(),
        Some("entities[0].components.ParticleEmitter.effect")
    );
    assert!(
        missing
            .message
            .contains("`particles/smok.ron` does not exist"),
        "{}",
        missing.message
    );
    let size = at(diagnostics, "scenes/bad.ron", 4, 85);
    assert_eq!(
        size.field.as_deref(),
        Some("entities[1].components.Decal.size")
    );
    let opacity = at(diagnostics, "scenes/bad.ron", 4, 76);
    assert_eq!(
        opacity.field.as_deref(),
        Some("entities[1].components.Decal.opacity")
    );
    assert_eq!(opacity.expected.as_deref(), Some("a value between 0 and 1"));
    // The prefab's own value is reported once, in the prefab; the override for the field it
    // writes.
    let speed = at(diagnostics, "prefabs/gun.ron", 2, 49);
    assert_eq!(
        speed.field.as_deref(),
        Some("components.ShotEffects.tracer_speed")
    );
    let hole = at(diagnostics, "scenes/bad.ron", 6, 86);
    assert_eq!(
        hole.field.as_deref(),
        Some("entities[2].overrides.ShotEffects.hole.size")
    );
}

#[test]
fn materials_say_whether_they_receive_decals() {
    let content = Content::new();
    content
        .file("materials/skin.ron", "Material(receive_decals: false)\n")
        .file("materials/wall.ron", "Material()\n");
    let skin = load_material(&content.root(), &asset("materials/skin.ron")).expect("valid");
    assert!(!skin.receive_decals);
    let wall = load_material(&content.root(), &asset("materials/wall.ron")).expect("valid");
    assert!(wall.receive_decals, "the default, as in the renderer");
}
