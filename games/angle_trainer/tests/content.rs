//! The trainer's content is valid (what `ferro validate` checks for scenes, prefabs, materials,
//! bindings, recordings, particle effects and sounds), every file of it is used, its scenes hold
//! what their tests use, the bots' hitboxes are the volumes drawn for them, the player's shot
//! effects agree with their files, the decal atlas keeps the layout of its cells, the effects
//! and the atlas are the engine's copies, the gunshot is the generated sound, and its broken
//! examples give the expected diagnostics.

mod gunshot;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use angle_trainer::GAME;
use ferro_app::render::check_particle_effect;
use ferro_app::{AudioOutput, Replay, engine};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_physics::{Hitboxes, HitscanTarget, Pose, PrimitiveShape, Ray, hitscan};
use ferro_scene::{ContentKind, ShotEffects};
use ferro_testkit::image_io::load_rgba;

fn listing(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_content_file_is_valid() {
    let root = GAME.content_root();
    let registry = GAME.registry();
    let listing_of = root
        .list(None, Some("ron"))
        .expect("the content folder is readable");
    assert!(listing_of.skipped.is_empty(), "{:?}", listing_of.skipped);
    // The game's bindings file, read as every app of the game reads it (ADR-0140).
    let bindings = engine::game_bindings(&root).unwrap_or_else(|error| panic!("{error}"));
    // Every sound definition and the audio files it plays, read and decoded as every app of the
    // game loads them at startup (ADR-0060, ADR-0140).
    engine::load_audio(&root, AudioOutput::Null).unwrap_or_else(|error| panic!("{error}"));
    let mut checked = Vec::new();
    for file in &listing_of.files {
        let text = root.read_to_string(file).expect("UTF-8 text");
        if let Some(kind) = ContentKind::detect(file, &text) {
            let problems = kind.check(&root, &registry, file);
            assert!(problems.is_empty(), "{file}:\n{}", listing(&problems));
            checked.push(format!("{}:{file}", kind.name()));
        } else if file.path() == engine::BINDINGS_FILE {
            checked.push(format!("bindings:{file}"));
        } else if file.path().ends_with(".input.ron") {
            // A recording replays in the game without a warning: made with its bindings.
            let replay = Replay::parse(text, file.path())
                .unwrap_or_else(|problems| panic!("{file}:\n{}", listing(&problems)));
            let problems = replay.check(&bindings);
            assert!(problems.is_empty(), "{file}:\n{}", listing(&problems));
            checked.push(format!("recording:{file}"));
        } else if file.path().starts_with("particles/") {
            // The rules of `ferro validate` (ADR-0154): the renderer's format and every texture
            // and mesh it names.
            check_particle_effect(&root, file, &text)
                .unwrap_or_else(|problems| panic!("{file}:\n{}", listing(&problems)));
            checked.push(format!("particles:{file}"));
        } else if file.path().starts_with("sounds/") {
            // Loaded with the others above; the generated ones are checked by `tests/sounds.rs`.
            checked.push(format!("sound:{file}"));
        } else {
            // UI screens, scenarios and the golden manifest have their own formats, which
            // `ferro validate` checks (`crates/ferro_cli/tests/validate.rs`); scenarios are run by
            // the CLI's tests (ADR-0160), goldens by `ferro golden` (ADR-0201), the screens by
            // `tests/play.rs`.
            assert!(
                ["style/", "ui/", "scenarios/", "golden/"]
                    .iter()
                    .any(|folder| file.path().starts_with(folder)),
                "{file} is neither a scene, a prefab, a material, input, a particle effect, a \
                 sound, a style file, a UI screen, a scenario nor the golden manifest"
            );
        }
    }
    // The trainer's game files are prefabs (weapons, difficulties, sessions; ADR-0170).
    assert_eq!(
        checked,
        [
            "prefab:difficulty/easy.ron",
            "prefab:difficulty/hard.ron",
            "prefab:difficulty/medium.ron",
            "prefab:difficulty/pro.ron",
            "bindings:input/bindings.ron",
            "material:materials/blockout_box.ron",
            "material:materials/blockout_cover.ron",
            "material:materials/blockout_floor.ron",
            "material:materials/blockout_trim.ron",
            "material:materials/blockout_wall.ron",
            "material:materials/bot_red.ron",
            "material:materials/concrete_floor.ron",
            "material:materials/concrete_wall.ron",
            "material:materials/rifle_black.ron",
            "material:materials/style_reference/barrel.ron",
            "material:materials/style_reference/concrete.ron",
            "material:materials/style_reference/crate.ron",
            "material:materials/style_reference/enemy.ron",
            "material:materials/style_reference/floor.ron",
            "material:materials/style_reference/lamp_spot.ron",
            "material:materials/style_reference/lamp_warm.ron",
            "material:materials/style_reference/letter.ron",
            "material:materials/style_reference/metal.ron",
            "material:materials/style_reference/sign.ron",
            "material:materials/style_reference/wall.ron",
            "particles:particles/blood.ron",
            "particles:particles/dust.ron",
            "particles:particles/impact_sparks.ron",
            "particles:particles/muzzle_flash.ron",
            "particles:particles/smoke.ron",
            "particles:particles/tracer.ron",
            "prefab:prefabs/block.ron",
            "prefab:prefabs/blockout/box.ron",
            "prefab:prefabs/blockout/corner.ron",
            "prefab:prefabs/blockout/cover_2.ron",
            "prefab:prefabs/blockout/floor.ron",
            "prefab:prefabs/blockout/wall_1.ron",
            "prefab:prefabs/blockout/wall_2.ron",
            "prefab:prefabs/blockout/wall_4.ron",
            "prefab:prefabs/bot.ron",
            "prefab:prefabs/floor_tile.ron",
            "prefab:prefabs/player.ron",
            "prefab:prefabs/rifle.ron",
            "recording:recordings/course_session.input.ron",
            "recording:recordings/window_session.input.ron",
            "scene:scenes/drills/duel.ron",
            "scene:scenes/drills/hold.ron",
            "scene:scenes/drills/jiggle.ron",
            "scene:scenes/drills/shoulder.ron",
            "scene:scenes/drills/wide.ron",
            "scene:scenes/fps_course.ron",
            "scene:scenes/range_a.ron",
            "scene:scenes/style_reference.ron",
            "scene:scenes/trainer_map.ron",
            "prefab:sessions/standard.ron",
            "prefab:settings.ron",
            "sound:sounds/bot_shot.ron",
            "sound:sounds/gunshot.ron",
            "sound:sounds/headshot.ron",
            "sound:sounds/hit.ron",
            "sound:sounds/kill.ron",
            "sound:sounds/reload.ron",
            "sound:sounds/round_end.ron",
            "sound:sounds/round_start.ron",
            "prefab:weapons/rifle.ron"
        ]
    );
    // The player's settings pass the checks of their values too (ADR-0174).
    angle_trainer::settings::load(&root)
        .unwrap_or_else(|problems| panic!("settings.ron:\n{}", listing(&problems)));
}

#[test]
fn every_content_file_is_used() {
    let root = GAME.content_root();
    let mut used = BTreeSet::new();
    // The style reference scene (ADR-0202) uses its materials and the generated files.
    for scene in [
        "scenes/drills/duel.ron",
        "scenes/drills/hold.ron",
        "scenes/drills/jiggle.ron",
        "scenes/drills/shoulder.ron",
        "scenes/drills/wide.ron",
        "scenes/fps_course.ron",
        "scenes/range_a.ron",
        "scenes/style_reference.ron",
        "scenes/trainer_map.ron",
    ] {
        let data = GAME
            .load_scene(&root, &AssetPath::parse(scene).expect("path"))
            .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
        used.extend(data.dependencies.keys().map(ToString::to_string));
    }
    // The bindings of every app of the game (ADR-0140), the session of M6 with the hashes of
    // its replay on Windows (ADR-0122), the screens of the window runner (ADR-0112, ADR-0178)
    // and the player's settings, which the game in a window reads outside any scene (ADR-0174).
    // Every difficulty preset is used by a drill. The scenes name the particle effects and the
    // sound of the shots (ADR-0154, ADR-0155); the decal atlas is read by the extract at its
    // fixed paths (ADR-0154) and the gunshot's audio file by its definition,
    // `sounds/gunshot.ron`. The session recorded in the window session is replayed by its
    // scenario (`tests/window_session.rs`).
    used.extend(
        [
            "input/bindings.ron",
            "recordings/course_session.hashes.jsonl",
            "recordings/course_session.input.ron",
            "recordings/window_session.input.ron",
            "settings.ron",
            "sounds/gunshot.wav",
            "textures/decal_atlas.png",
            "textures/decal_atlas_normal.png",
            "ui/hud.ron",
            "ui/pause.ron",
            "ui/results.ron",
            "ui/settings.ron",
            "ui/start.ron",
        ]
        .map(str::to_owned),
    );
    // The sounds the trainer's systems ask for (ADR-0179), with their files.
    for sound in angle_trainer::sounds::ALL {
        used.insert(sound.to_owned());
        used.insert(sound.replace(".ron", ".wav"));
    }
    // The example scenarios use the scenes; nothing uses them (ADR-0160). The golden manifest
    // and its references are used by `ferro golden` (ADR-0201), the bench baselines by
    // `ferro bench` (ADR-0203).
    let all: BTreeSet<String> = root
        .list(None, None)
        .expect("listing")
        .files
        .iter()
        .map(ToString::to_string)
        .filter(|file| {
            !["scenarios/", "golden/", "bench/"]
                .iter()
                .any(|folder| file.starts_with(folder))
        })
        .collect();
    assert_eq!(used, all);
}

#[test]
fn fps_course_has_the_player_a_floor_a_wall_a_ledge_a_bot_and_a_camera() {
    let root = GAME.content_root();
    let scene = GAME
        .load_scene(
            &root,
            &AssetPath::parse("scenes/fps_course.ron").expect("path"),
        )
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let names: Vec<&str> = scene.entities.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "floor",
            "wall",
            "ledge",
            "bot_1",
            "bot_1/body",
            "bot_1/head",
            "bot_1/weapon",
            "player",
            "player/eye",
            "player/weapon",
            "cam_overview",
            "floor_arrow",
            "smoke"
        ]
    );
    let player = scene.entity("player").expect("player");
    for component in [
        "CharacterController",
        "MovementParams",
        "InputControlled",
        "ViewAngles",
        "Hitscan",
        "ShotEffects",
        "Health",
    ] {
        assert!(player.components.contains_key(component), "{component}");
    }
    // The rifle of the weapon file is the child `weapon` (ADR-0170).
    let weapon = scene.entity("player/weapon").expect("weapon");
    assert_eq!(weapon.components["Weapon"]["fire_interval_ticks"], 13);
    assert!(
        !player.components.contains_key("Collider"),
        "the character controller is the capsule (ADR-0042)"
    );
    assert_eq!(player.world.translation, Vec3::ZERO);
    // The camera sits where the shots start (ADR-0120, ADR-0121): the primary one (ADR-0113).
    let eye = scene.entity("player/eye").expect("eye");
    assert!(eye.components.contains_key("Eye"));
    assert_eq!(eye.components["Camera"]["primary"], true);
    let height = player.components["Hitscan"]["eye_height"]
        .as_f64()
        .expect("a number") as f32;
    assert_eq!(eye.local.translation, Vec3::new(0.0, height, 0.0));
    let bot = scene.entity("bot_1").expect("bot");
    assert!(bot.components.contains_key("Hitboxes"), "a target");
    // The scene effects of M8 (ADR-0154): a static decal and a smoke column.
    let arrow = scene.entity("floor_arrow").expect("the floor's arrow");
    assert_eq!(arrow.components["Decal"]["image"]["Cell"], "Arrow");
    let smoke = scene.entity("smoke").expect("the smoke column");
    assert_eq!(
        smoke.components["ParticleEmitter"]["effect"],
        "particles/smoke.ron"
    );
}

/// The player's shot effects as the course loads them.
fn player_shot_effects() -> ShotEffects {
    let root = GAME.content_root();
    let scene = GAME
        .load_scene(
            &root,
            &AssetPath::parse("scenes/fps_course.ron").expect("path"),
        )
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let player = scene.entity("player").expect("player");
    serde_json::from_value(player.components["ShotEffects"].clone()).expect("shot effects")
}

#[test]
fn the_player_shot_effects_agree_with_their_files() {
    let root = GAME.content_root();
    let effects = player_shot_effects();
    assert!(effects.issues().is_empty(), "{:?}", effects.issues());
    // Every effect of a shot ends: the engine drops its instance after `end_time` (ADR-0155).
    for (field, file) in effects.effect_files() {
        let text = root.read_to_string(file).expect("an effect file");
        let effect = check_particle_effect(&root, file, &text)
            .unwrap_or_else(|problems| panic!("{field}: {file}:\n{}", listing(&problems)));
        let end = effect.end_time();
        assert!(
            end.is_some_and(|end| end > 0.0 && end < 2.0),
            "{field}: {file} ends after {end:?} s"
        );
    }
    // The impacts start when the round arrives at the tracer's speed (ADR-0155): the field is
    // the speed of the tracer file's streak.
    let tracer = effects.tracer.as_ref().expect("a tracer");
    let text = root.read_to_string(tracer).expect("the tracer file");
    let effect = check_particle_effect(&root, tracer, &text).expect("a valid tracer");
    let streak = &effect.emitters[0].speed;
    assert_eq!(
        (streak.min, streak.max),
        (effects.tracer_speed, effects.tracer_speed),
        "the tracer's speed"
    );
    // The gunshot plays from the eye of every shot; the holes fade within a minute.
    assert_eq!(
        effects.sound.as_ref().map(AssetPath::path),
        Some("sounds/gunshot.ron")
    );
    let hole = effects.hole.expect("bullet holes");
    assert_eq!(hole.fade.lifetime, Some(45.0));
}

#[test]
fn characters_receive_no_decals_and_the_course_does() {
    let root = GAME.content_root();
    let scene = GAME
        .load_scene(
            &root,
            &AssetPath::parse("scenes/fps_course.ron").expect("path"),
        )
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let receives = |file: &str| {
        scene
            .materials
            .get(&AssetPath::parse(file).expect("path"))
            .unwrap_or_else(|| panic!("{file} is used by the course"))
            .receive_decals
    };
    // A bullet hole on the wall behind a bot never lands on the bot or its rifle (ADR-0153).
    assert!(!receives("materials/bot_red.ron"));
    assert!(!receives("materials/rifle_black.ron"));
    assert!(receives("materials/concrete_floor.ron"));
    assert!(receives("materials/concrete_wall.ron"));
}

/// The engine's content folder, with the reference effects and the decal atlas the trainer
/// copies (ADR-0152, ADR-0154).
fn engine_content() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/ferro_render/content")
}

#[test]
fn the_decal_atlas_keeps_the_layout_of_the_cells() {
    // The extract reads the two images at their fixed paths (ADR-0154): a color image and a
    // normal map of the same square size, holding the 2 × 2 cells of `DecalCell`. Decoded
    // here, without a GPU, so that a broken or resized image fails before the end-to-end test.
    let content = Path::new(GAME.content_dir);
    let sizes: Vec<(u32, u32)> = [
        "textures/decal_atlas.png",
        "textures/decal_atlas_normal.png",
    ]
    .iter()
    .map(|file| {
        let image = load_rgba(&content.join(file)).unwrap_or_else(|error| panic!("{error}"));
        image.dimensions()
    })
    .collect();
    let (width, height) = sizes[0];
    assert_eq!(sizes, [(width, height); 2], "the same size");
    assert!(
        width == height && width % 2 == 0 && width >= 2,
        "a square of 2 × 2 cells: {width} × {height}"
    );
}

#[test]
fn the_effects_and_the_atlas_are_the_engine_copies() {
    // ADR-0156: the six reference effects and the two atlas images, byte for byte, so the
    // engine's tests of them (the effect goldens, the atlas generated with 256-pixel cells) hold
    // for the game's copies. A game that retouches one changes this test with it.
    let content = Path::new(GAME.content_dir);
    let engine = engine_content();
    let particles = AssetPath::parse("particles").expect("a folder");
    let effects_of = |root: &ContentRoot| -> Vec<String> {
        root.list(Some(&particles), Some("ron"))
            .expect("a particles folder")
            .files
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    let effects = effects_of(&GAME.content_root());
    assert_eq!(
        effects,
        effects_of(&ContentRoot::new(engine.clone())),
        "the six reference effects"
    );
    assert_eq!(effects.len(), 6);
    let images = [
        "textures/decal_atlas.png",
        "textures/decal_atlas_normal.png",
    ];
    for file in effects.iter().map(String::as_str).chain(images) {
        let read = |folder: &Path| {
            std::fs::read(folder.join(file))
                .unwrap_or_else(|error| panic!("{}: {error}", folder.join(file).display()))
        };
        assert!(
            read(content) == read(&engine),
            "{file} differs from crates/ferro_render/content/{file}"
        );
    }
}

#[test]
fn the_gunshot_is_the_generated_sound() {
    let file = Path::new(GAME.content_dir).join("sounds/gunshot.wav");
    let generated = gunshot::wav();
    if std::env::var_os("FERRO_SOUND_BLESS").is_some() {
        std::fs::write(&file, &generated).expect("the gunshot is written");
    }
    let saved = std::fs::read(&file).expect("sounds/gunshot.wav");
    assert!(
        saved == generated,
        "sounds/gunshot.wav is not the sound of tests/gunshot/mod.rs: run \
         `FERRO_SOUND_BLESS=1 cargo test -p angle_trainer --test content` after changing it"
    );
    // 0.6 s of 16-bit mono at 48 kHz, loud at the start and silent at the end.
    assert_eq!(saved.len(), 44 + 2 * gunshot::LENGTH);
    let samples = gunshot::samples();
    let peak = samples
        .iter()
        .map(|sample| sample.unsigned_abs())
        .max()
        .unwrap_or(0);
    assert!(peak > 20_000, "peak {peak}");
    assert_eq!(samples.last(), Some(&0));
}

/// The corners `(min, max)` of the axis-aligned box `center ± half`.
fn corners(center: Vec3, half: Vec3) -> (Vec3, Vec3) {
    (center - half, center + half)
}

#[test]
fn the_bot_is_hit_where_it_is_drawn() {
    let root = GAME.content_root();
    let scene = GAME
        .load_scene(
            &root,
            &AssetPath::parse("scenes/fps_course.ron").expect("path"),
        )
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let bot = scene.entity("bot_1").expect("bot");
    let hitboxes: Hitboxes =
        serde_json::from_value(bot.components["Hitboxes"].clone()).expect("hitboxes");
    assert_eq!(
        hitboxes
            .parts
            .iter()
            .map(|part| (part.name.as_str(), part.damage_multiplier))
            .collect::<Vec<_>>(),
        [("head", 4.0), ("body", 1.0), ("legs", 0.75)]
    );
    for part in &hitboxes.parts {
        assert_eq!(
            part.offset.rotation,
            Quat::IDENTITY,
            "{} is upright",
            part.name
        );
    }

    // The head is the sphere drawn as the head (1 m across before its scale).
    let head = hitboxes.get("head").expect("a head hitbox");
    let drawn_head = scene.entity("bot_1/head").expect("a drawn head");
    assert_eq!(drawn_head.components["MeshRenderer"]["primitive"], "Sphere");
    let scale = drawn_head.local.scale;
    assert!(scale.x == scale.y && scale.y == scale.z, "round: {scale}");
    assert_eq!(
        head.shape,
        PrimitiveShape::Sphere {
            radius: scale.x / 2.0
        }
    );
    assert_eq!(head.offset.translation, drawn_head.local.translation);

    // The legs and the body split the box drawn as the body (1 m edges before its scale) at the
    // hips: together they are that box, no more and no less.
    let drawn_body = scene.entity("bot_1/body").expect("a drawn body");
    assert_eq!(drawn_body.components["MeshRenderer"]["primitive"], "Cube");
    let (low, high) = corners(drawn_body.local.translation, drawn_body.local.scale / 2.0);
    let box_of = |name: &str| {
        let part = hitboxes
            .get(name)
            .unwrap_or_else(|| panic!("no {name} hitbox"));
        match part.shape {
            PrimitiveShape::Box { half_extents } => corners(part.offset.translation, half_extents),
            other => panic!("the {name} hitbox is {other:?}, not a box"),
        }
    };
    let (legs_low, legs_high) = box_of("legs");
    let (body_low, body_high) = box_of("body");
    let hips = legs_high.y;
    let same = |a: Vec3, b: Vec3| a.abs_diff_eq(b, 1e-6);
    assert!(low.y < hips && hips < high.y, "hips at {hips}");
    assert!(
        same(legs_low, low) && same(legs_high, Vec3::new(high.x, hips, high.z)),
        "legs {legs_low}..{legs_high}, drawn body {low}..{high}"
    );
    assert!(
        same(body_low, Vec3::new(low.x, hips, low.z)) && same(body_high, high),
        "body {body_low}..{body_high}, drawn body {low}..{high}"
    );

    // Shots straight at the bot from the player's side: the part hit is the drawn primitive the
    // shot meets first. The body box hides the bottom of the head sphere, so the visible chin is
    // head and the top of the body is body.
    let pose = Pose::from(&bot.world);
    let targets = [HitscanTarget {
        id: 1,
        pose,
        hitboxes: &hitboxes,
    }];
    let shoot = |sideways: f32, height: f32| {
        let at = pose.translation;
        let ray = Ray::new(Vec3::new(at.x + sideways, height, at.z + 5.0), Vec3::NEG_Z);
        hitscan(ray, 100.0, &targets, None).map(|hit| hit.hitbox)
    };
    for (sideways, height, part) in [
        (0.0, 1.70, Some("head")),
        (0.0, 1.51, Some("head")), // the chin, just above the body
        (0.0, 1.49, Some("body")), // the top of the body, in front of the bottom of the head
        (0.1, 1.51, None),         // beside the chin, above the body: nothing is drawn
        (0.21, 1.2, Some("body")), // the edge of the body
        (0.21, 0.5, Some("legs")), // the edge of the legs
        (0.0, 0.02, Some("legs")),
        (0.23, 0.5, None), // 1 cm beside the body
    ] {
        assert_eq!(
            shoot(sideways, height).as_deref(),
            part,
            "a shot {sideways} m beside the bot's axis, {height} m high"
        );
    }
}

#[test]
fn range_a_is_the_design_scene_built_from_primitives() {
    let root = GAME.content_root();
    let scene = GAME
        .load_scene(
            &root,
            &AssetPath::parse("scenes/range_a.ron").expect("path"),
        )
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let names: Vec<&str> = scene.entities.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "floor",
            "bot_1",
            "bot_1/body",
            "bot_1/head",
            "bot_1/weapon",
            "player_spawn",
            "cam_player_start",
            "cam_overview"
        ]
    );
    assert_eq!(scene.seed, Some(42));
    let start = scene
        .entity("cam_player_start")
        .expect("the player's camera");
    assert_eq!(
        start.components["Camera"]["primary"],
        serde_json::json!(true),
        "the default camera of shots and of the window (ADR-0110)"
    );
    let bot = scene.entity("bot_1").expect("bot");
    assert_eq!(
        bot.components["BotBrain"],
        serde_json::json!({"reaction_ms": 220, "peek": "Wide"})
    );
    let head = scene.entity("bot_1/head").expect("head");
    assert!(
        head.world
            .translation
            .abs_diff_eq(ferro_core::math::Vec3::new(8.0, 1.62, 4.0), 1e-5),
        "the head is at the design's head height: {}",
        head.world.translation
    );
    assert_eq!(scene.materials.len(), 3);
}

#[test]
fn the_broken_examples_give_the_expected_diagnostics() {
    let root = ContentRoot::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/broken"));
    let error = GAME
        .load_scene(&root, &AssetPath::parse("scenes/broken.ron").expect("path"))
        .expect_err("broken");
    let lines: Vec<String> = error.diagnostics.iter().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        [
            "prefabs/loop_b.ron:2:36: error: prefab cycle: prefabs/loop_a.ron -> \
             prefabs/loop_b.ron -> prefabs/loop_a.ron (field `children[0].prefab`, expected a \
             prefab that does not contain itself, found prefabs/loop_a.ron -> \
             prefabs/loop_b.ron -> prefabs/loop_a.ron)",
            // The trainer's components (ADR-0170..0174, `Feedback` of ADR-0178, `Fallen` of
            // ADR-0180) and those of the engine's subsystems (ADR-0140, with the collision files
            // of ADR-0130), gameplay (ADR-0121) and content (ADR-0110, ADR-0113, ADR-0154,
            // ADR-0155).
            "scenes/broken.ron:5:24: error: unknown component `BotBrian`; did you mean \
             `BotBrain`? (field `entities[0].components.BotBrian`, expected one of `Angle`, \
             `AudioEmitter`, `AudioListener`, `BodyVelocity`, `BotBrain`, `BotRound`, `Camera`, \
             `CharacterController`, `Collider`, `CollisionFile`, `CollisionLayers`, `Decal`, \
             `Difficulty`, `Eye`, `Fallen`, `Feedback`, `Health`, `Highlight`, `Hitboxes`, \
             `Hitscan`, `InputControlled`, `MeshRenderer`, `MoveIntent`, `MoveState`, `MovementParams`, \
             `ParticleEmitter`, `PeekMotion`, `PointLight`, `PoseHistory`, `RigidBody`, \
             `SessionPlan`, `SessionState`, `SessionStats`, `Settings`, `ShotEffects`, \
             `SpawnPoint`, `SpotLight`, `TickStartView`, `ViewAngles`, `Weapon`, `WeaponState`, \
             found `BotBrian`)",
            "scenes/broken.ron:6:54: error: `BotBrain` has no field `peak`; available: \
             `peek`, `reaction_ms`; did you mean `peek`? (field \
             `entities[0].overrides.BotBrain.peak`, expected one of `peek`, `reaction_ms`, \
             found `peak`)",
            "scenes/broken.ron:7:33: error: `prefabs/bto.ron` does not exist in the content \
             folder; did you mean `prefabs/bot.ron`? (field `entities[1].prefab`, expected an \
             existing file, e.g. `prefabs/bot.ron`, found nothing)",
            "scenes/broken.ron:8:16: error: entity name `bot_1` is already used at \
             scenes/broken.ron:4:16; entity names must be unique (field `entities[2].name`, \
             expected a name no other entity uses, found `bot_1`)"
        ],
        "{}",
        lines.join("\n")
    );
}

#[test]
fn a_weapon_without_rounds_does_not_load_and_says_where() {
    // A weapon file with an empty magazine and no interval, as `ferro validate` and every
    // command read it (ADR-0170): the loader names the file, the line and the field.
    let dir = tempfile::tempdir().expect("a folder");
    let write = |path: &str, text: &str| {
        let file = dir.path().join(path);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        std::fs::write(file, text).expect("written");
    };
    write(
        "weapons/broken.ron",
        "Prefab(\n    components: {\n        \"Weapon\": (\n            damage: 40,\n            \
         fire_interval_ticks: 13,\n            magazine: 0,\n            reload_ticks: 320,\n        \
         ),\n    },\n)\n",
    );
    write(
        "scenes/s.ron",
        "Scene(\n    entities: [\n        (name: \"rifle\", prefab: \"weapons/broken.ron\"),\n    ],\n)\n",
    );
    let root = ContentRoot::new(dir.path());
    let error = GAME
        .load_scene(&root, &AssetPath::parse("scenes/s.ron").expect("path"))
        .expect_err("an empty magazine");
    let lines: Vec<String> = error.diagnostics.iter().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        [
            "weapons/broken.ron:6:23: error: Expected a nonzero u32 but found the unsigned \
             integer `0` instead (field `components.Weapon.magazine`, expected a nonzero u32, \
             found the unsigned integer `0`)"
        ]
    );
}
