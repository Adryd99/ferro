//! The training map (`scenes/trainer_map.ron`, ADR-0172): its lanes, angles and starts, pieces
//! that collide where they are drawn, the line of sight of every angle at every peek's distance,
//! and the standard session resolved on it.

use angle_trainer::{Angle, BotRound, GAME, Peek, SessionPhase, SessionState, Side, clear_line};
use ferro_app::App;
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, Diagnostic, Transform};
use ferro_ecs::{Entity, World};
use ferro_scene::SceneData;

/// The map.
const MAP: &str = "scenes/trainer_map.ron";

/// The height of the bots' head and of the player's eye.
const HEAD: f32 = 1.62;

fn listing(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn scene() -> SceneData {
    GAME.load_scene(
        &GAME.content_root(),
        &AssetPath::parse(MAP).expect("a valid path"),
    )
    .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)))
}

fn app() -> App {
    GAME.scene_app(
        &GAME.content_root(),
        &AssetPath::parse(MAP).expect("a valid path"),
        None,
    )
    .unwrap_or_else(|error| panic!("{error}"))
    .app
}

fn entity(world: &World, name: &str) -> Entity {
    world
        .find_by_name(name)
        .unwrap_or_else(|| panic!("no entity called {name}"))
}

/// The angles of the map with their start and side, in entity order.
const ANGLES: [(&str, &str, Side); 5] = [
    ("angle_tight", "start_tight", Side::Left),
    ("angle_wide", "start_wide", Side::Right),
    ("angle_double_left", "start_double", Side::Left),
    ("angle_double_right", "start_double", Side::Right),
    ("angle_box", "start_box", Side::Left),
];

#[test]
fn the_map_has_its_angles_starts_player_bot_and_session() {
    let scene = scene();
    assert_eq!(scene.seed, Some(9));
    for (name, start, side) in ANGLES {
        let entity = scene.entity(name).unwrap_or_else(|| panic!("{name}"));
        let angle: Angle =
            serde_json::from_value(entity.components["Angle"].clone()).expect("an angle");
        assert_eq!((angle.start.as_str(), angle.side), (start, side), "{name}");
        let start = scene.entity(start).expect("the start");
        assert!(start.components.contains_key("SpawnPoint"));
        assert_eq!(start.world.translation.z, 0.0, "2 m from the back wall");
        assert_eq!(
            entity.world.rotation,
            Transform::from_yaw_degrees(180.0).rotation,
            "{name} faces the player's side"
        );
    }
    for name in [
        "player",
        "player/eye",
        "player/weapon",
        "bot_1",
        "bot_1/head",
        "session",
        "session/difficulty",
    ] {
        assert!(scene.entity(name).is_some(), "{name}");
    }
    let session = scene.entity("session").expect("session");
    assert!(session.components.contains_key("SessionPlan"));
    let difficulty = scene.entity("session/difficulty").expect("difficulty");
    assert_eq!(
        difficulty.components["Difficulty"]["accuracy"], 0.3,
        "medium"
    );
    // 8 floor slabs, 20 side walls, 16 back and far walls, 4 corners and the 7 pieces of the
    // lanes, each with its mesh.
    let pieces = scene
        .entities
        .iter()
        .filter(|entity| entity.components.contains_key("Collider"))
        .count();
    assert_eq!(pieces, 8 + 20 + 16 + 4 + 7);
}

#[test]
fn every_piece_collides_where_it_is_drawn() {
    let scene = scene();
    let mut checked = 0;
    for piece in scene
        .entities
        .iter()
        .filter(|entity| entity.components.contains_key("Collider"))
    {
        let collider = &piece.components["Collider"];
        let half: [f32; 3] =
            serde_json::from_value(collider["shape"]["Box"]["half_extents"].clone())
                .unwrap_or_else(|_| panic!("{} is a box: {collider}", piece.name));
        let offset: [f32; 3] =
            serde_json::from_value(collider["offset"]["translation"].clone()).expect("an offset");
        let mesh = scene
            .entity(&format!("{}/mesh", piece.name))
            .unwrap_or_else(|| panic!("{} has a mesh", piece.name));
        assert_eq!(mesh.components["MeshRenderer"]["primitive"], "Cube");
        assert_eq!(
            mesh.local.scale,
            Vec3::from_array(half) * 2.0,
            "{}: the drawn size is the collider's",
            piece.name
        );
        assert_eq!(
            mesh.local.translation,
            Vec3::from_array(offset),
            "{}",
            piece.name
        );
        assert_eq!(
            piece.world.scale,
            Vec3::ONE,
            "{} is placed without scale",
            piece.name
        );
        checked += 1;
    }
    assert_eq!(checked, 55);
}

/// The bot's head at `offset` m out of the cover of `angle`, and the eye of a player at the
/// angle's start.
fn head_and_eye(world: &World, angle: Entity, offset: f32) -> (Vec3, Vec3) {
    let cover = *world.get::<Transform>(angle).expect("a cover");
    let definition = world.get::<Angle>(angle).expect("an angle").clone();
    let start = entity(world, &definition.start);
    let at = world.get::<Transform>(start).expect("a start").translation;
    let head = cover.translation + definition.direction(&cover) * offset + Vec3::Y * HEAD;
    (head, at + Vec3::Y * HEAD)
}

#[test]
fn every_angle_hides_the_bot_at_cover_and_shows_its_head_when_it_peeks() {
    let app = app();
    let world = app.world();
    for (name, _, _) in ANGLES {
        let angle = entity(world, name);
        let definition = world.get::<Angle>(angle).expect("an angle").clone();
        let seen = |offset: f32| {
            let (head, eye) = head_and_eye(world, angle, offset);
            clear_line(world, head, eye)
        };
        // Where the head's center comes into sight, to the centimeter.
        let edge = (0..300)
            .map(|cm| cm as f32 / 100.0)
            .find(|&offset| seen(offset))
            .unwrap_or(f32::INFINITY);
        eprintln!("{name}: the head shows from {edge:.2} m out of cover");
        assert!(!seen(0.0), "{name}: hidden behind cover");
        assert!(
            !seen(definition.distance(Peek::Shoulder)),
            "{name}: a shoulder peek hides the head"
        );
        for peek in [Peek::Jiggle, Peek::Hold, Peek::Wide] {
            assert!(
                seen(definition.distance(peek)),
                "{name}: a {peek:?} peek shows the head"
            );
        }
        assert!(
            (0.45..0.56).contains(&edge),
            "{name}: the cover is 0.5 m behind the edge: {edge}"
        );
    }
}

#[test]
fn the_standard_session_takes_the_bot_and_waits_for_its_first_round() {
    let mut app = app();
    app.tick();
    let world = app.world();
    let session = entity(world, "session");
    let state = world
        .get::<SessionState>(session)
        .expect("started at tick 0")
        .clone();
    assert!(state.problems.is_empty(), "{:?}", state.problems);
    assert_eq!(state.phase, SessionPhase::Waiting);
    let angles: Vec<Entity> = ANGLES
        .iter()
        .map(|(name, _, _)| entity(world, name))
        .collect();
    assert_eq!(state.angles, angles, "every angle of the map");
    assert_eq!(state.order.len(), 5);
    assert_eq!(
        (state.bot, state.player, state.difficulty),
        (
            Some(entity(world, "bot_1")),
            Some(entity(world, "player")),
            Some(entity(world, "session/difficulty"))
        )
    );
    assert_eq!(state.next_round_at.0, 192, "1.5 s at 128 Hz");
    let round = world
        .get::<BotRound>(entity(world, "bot_1"))
        .expect("the session's bot")
        .clone();
    assert!(!round.active);
}
