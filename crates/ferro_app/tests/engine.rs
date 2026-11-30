//! The engine's subsystems in a game's app (ADR-0140): physics bodies from a scene file that
//! fall, rest and survive a restore with the same per-tick hashes, also for a gameplay system
//! that queries the physics world; a character driven by a replayed recording, and one that
//! loses its view; the order of the engine's and the game's systems; sound lines in the event
//! log; debug lines; the game's bindings; the snapshots a game's app refuses.

use std::fs;
use std::path::Path;

use ferro_app::engine::{self, BINDINGS_FILE, INPUT_BRIDGE, PHYSICS_REBUILD, default_bindings};
use ferro_app::gameplay::{
    EYE_PITCH, FIRE_HITSCAN, RECORD_POSES, SHOT_EFFECTS, SHOT_EFFECTS_RESET,
};
use ferro_app::{
    App, AudioOutput, EngineError, EngineInput, EngineOptions, EventLine, Game,
    PROPAGATE_TRANSFORMS, Phase, Replay, RestoreError, RunOptions, SceneAppError, run_headless,
};
use ferro_audio::PlaySound;
use ferro_core::math::Vec3;
use ferro_core::{
    AssetPath, ContentRoot, DebugLines, Diagnostic, Hash64, SimTime, Tick, TickRate, Transform,
};
use ferro_ecs::{Resource, Snapshot, World};
use ferro_input::{
    ActiveSource, Bindings, InputFrame, InputSource, LookSettings, ScriptedInput, Sensitivity,
    ViewAngles,
};
use ferro_physics::{BodyVelocity, MoveIntent, MoveState, PhysicsDebug, QueryFilter, Ray};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A game with no components or systems of its own: only the engine's.
const PLAIN: Game = Game {
    name: "plain",
    description: "the engine's subsystems alone",
    content_dir: "unused: the tests pass their own content root",
    setup: |_| {},
};

/// What the probing game's queries of the physics world saw in the last tick: simulated
/// state, so a physics world that does not match the components shows in the state hash.
#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq)]
struct Probe {
    /// Height of the first collider below a point 10 m above the origin (-100 for none).
    below: f32,
    /// Whether a ray across the player's waist hits the player's body.
    player: bool,
}

/// A `Gameplay` system that queries the physics world like the hitscans of the shooting do
/// (ADR-0042): a ray down onto the origin and, with a `player`, a ray at the player's body.
fn probe(world: &mut World) {
    let down = Ray::new(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0));
    let below = ferro_physics::ecs::raycast(world, down, 20.0, &QueryFilter::default())
        .map_or(-100.0, |(_, hit)| hit.point.y);
    let player = world.find_by_name("player").is_some_and(|player| {
        let feet = world
            .get::<Transform>(player)
            .map_or(Vec3::ZERO, |transform| transform.translation);
        let across = Ray::new(feet + Vec3::new(5.0, 0.9, 0.0), Vec3::new(-1.0, 0.0, 0.0));
        ferro_physics::ecs::raycast(world, across, 10.0, &QueryFilter::default())
            .is_some_and(|(hit, _)| hit == player)
    });
    *world.resource_mut::<Probe>() = Probe { below, player };
}

/// A game whose gameplay queries the physics world every tick ([`probe`]).
const PROBING: Game = Game {
    name: "probing",
    description: "a gameplay system that queries the physics world every tick",
    content_dir: "unused: the tests pass their own content root",
    setup: |builder| {
        builder
            .register_resource::<Probe>()
            .insert_resource(Probe::default())
            .add_system(Phase::Gameplay, "probe", probe);
    },
};

/// A bot that always runs forward.
struct Forward;

impl InputSource for Forward {
    fn frame(&mut self, tick: Tick) -> InputFrame {
        let mut frame = InputFrame::empty(tick);
        frame.axes.insert("MoveForward".to_owned(), 1.0);
        frame
    }
}

/// Options with the [`Forward`] bot as the input source.
fn running_bot() -> EngineOptions {
    EngineOptions {
        input: EngineInput::Custom {
            source: Box::new(Forward),
            look: LookSettings::default(),
        },
        ..EngineOptions::default()
    }
}

/// A static floor and a crate that falls on it from 5 m (its centre; the floor's top is at 0).
const DROP: &str = r#"Scene(
    seed: 7,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0)),
         components: { "Collider": (shape: Box(half_extents: (10, 0.5, 10))) }),
        (name: "crate", transform: (pos: (0, 5, 0)),
         components: {
             "Collider": (shape: Box(half_extents: (0.5, 0.5, 0.5))),
             "RigidBody": (kind: Dynamic),
         }),
    ],
)
"#;

/// A floor and a player character that the input controls.
const WALK: &str = r#"Scene(
    seed: 3,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0)),
         components: { "Collider": (shape: Box(half_extents: (50, 0.5, 50))) }),
        (name: "player",
         components: {
             "CharacterController": (),
             "InputControlled": (),
             "ViewAngles": (yaw: 0, pitch: 0),
         }),
    ],
)
"#;

/// Hash of the state after the 600 ticks of the crate scene; Windows and Linux must agree. It was
/// `cba5f29992d16e88` before the scene `Environment` lost its ambient light and got its skies
/// (ADR-0113).
const DROP_HASH_600: &str = "dd304156c06c3ac9";

/// Hash of the state at the end of the replayed walk; Windows and Linux must agree. It was
/// `db72b01c5e430eec` before the `Environment` change of ADR-0113.
const WALK_HASH: &str = "51f25c22b8a6a5cf";

/// A content folder with `files` (content path, text).
fn content(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary folder");
    for (file, text) in files {
        write(dir.path(), file, text.as_bytes());
    }
    dir
}

fn write(root: &Path, file: &str, bytes: &[u8]) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    fs::write(path, bytes).expect("write");
}

fn path(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("a valid content path")
}

/// The app of `scene` in `dir`, built with `options`.
fn app(game: &Game, dir: &Path, scene: &str, options: EngineOptions) -> App {
    game.scene_app_with(&ContentRoot::new(dir), &path(scene), None, options)
        .unwrap_or_else(|error| panic!("{error}"))
        .app
}

/// Runs `ticks` ticks and returns the state hash after each.
fn hashes(app: &mut App, ticks: u64) -> Vec<Hash64> {
    (0..ticks)
        .map(|_| {
            app.tick();
            app.world().state_hash().expect("hash")
        })
        .collect()
}

fn transform(app: &App, name: &str) -> Transform {
    let world = app.world();
    let entity = world.find_by_name(name).expect("the entity exists");
    *world.get::<Transform>(entity).expect("a transform")
}

#[test]
fn a_dynamic_crate_falls_and_comes_to_rest_on_a_static_floor() {
    let dir = content(&[("scenes/drop.ron", DROP)]);
    let mut app = app(
        &PLAIN,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    let start = transform(&app, "crate").translation;
    assert_eq!(start, Vec3::new(0.0, 5.0, 0.0));
    let mut lowest = start.y;
    let mut landed_at = None;
    for tick in 0..600 {
        app.tick();
        let y = transform(&app, "crate").translation.y;
        lowest = lowest.min(y);
        if landed_at.is_none() && y < 0.51 {
            landed_at = Some(tick);
        }
    }
    let at_rest = transform(&app, "crate");
    // Free fall from 5 m to 0.5 m takes about 0.96 s, 123 ticks at 128 Hz.
    let landed_at = landed_at.expect("the crate reaches the floor");
    assert!(
        (115..135).contains(&landed_at),
        "landed at tick {landed_at}"
    );
    assert!(lowest > 0.45, "it does not sink into the floor: {lowest}");
    assert!(
        (at_rest.translation.y - 0.5).abs() < 0.01,
        "it rests on the floor: {at_rest:?}"
    );
    assert!(at_rest.translation.x.abs() < 0.01 && at_rest.translation.z.abs() < 0.01);
    let world = app.world();
    let crate_ = world.find_by_name("crate").expect("crate");
    let velocity = world.get::<BodyVelocity>(crate_).expect("written back");
    assert!(
        velocity.linear.length() < 0.01,
        "it comes to rest: {velocity:?}"
    );
    let hash = world.state_hash().expect("hash");
    eprintln!("drop scene hash after 600 ticks: {hash}");
    assert_eq!(hash.to_string(), DROP_HASH_600);
}

#[test]
fn two_runs_of_the_crate_scene_have_the_same_hash_at_every_tick() {
    let dir = content(&[("scenes/drop.ron", DROP)]);
    let mut first = app(
        &PLAIN,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    let mut second = app(
        &PLAIN,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    assert_eq!(hashes(&mut first, 400), hashes(&mut second, 400));
}

/// Panics at the first tick where `continued` (from tick `first`) differs from `expected`.
fn assert_same_hashes(expected: &[Hash64], continued: &[Hash64], first: u64) {
    assert_eq!(expected.len(), continued.len());
    if let Some(tick) = expected.iter().zip(continued).position(|(a, b)| a != b) {
        panic!(
            "the restored run diverges at tick {}: {} vs {}",
            first + tick as u64,
            continued[tick],
            expected[tick]
        );
    }
}

#[test]
fn a_restore_while_the_crate_falls_continues_with_the_same_hashes() {
    let dir = content(&[("scenes/drop.ron", DROP)]);
    // The gameplay of this game queries the physics world before the physics of every tick,
    // as the shooting does: a physics world that the restore did not rebuild shows in its
    // state at the first tick.
    let mut original = app(
        &PROBING,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    assert_eq!(
        original.restore_hooks(),
        [SHOT_EFFECTS_RESET, PHYSICS_REBUILD],
        "the gameplay's, then the engine's subsystems'"
    );
    hashes(&mut original, 100);
    assert!(
        transform(&original, "crate").translation.y > 1.5,
        "still in the air at tick 99"
    );
    let seen = original.world().resource::<Probe>().below;
    assert!(seen > 2.0, "the probe sees the crate in the air: {seen}");
    // `ferro inspect --tick 99` writes this file; `ferro sim --from` reads it back.
    let text = original
        .world()
        .snapshot()
        .expect("snapshot")
        .to_pretty_json();
    let snapshot = Snapshot::from_json(&text).expect("the file reads back");

    let mut restored = app(
        &PROBING,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    hashes(&mut restored, 7); // a world that already moved: the restore replaces it all
    restored.restore(&snapshot).expect("restore");
    assert_eq!(restored.current_tick(), Tick(100));
    assert_eq!(
        restored.world().state_hash().expect("hash"),
        original.world().state_hash().expect("hash")
    );
    let expected = hashes(&mut original, 400);
    let continued = hashes(&mut restored, 400);
    assert_same_hashes(&expected, &continued, 100);
    assert!(
        (transform(&restored, "crate").translation.y - 0.5).abs() < 0.02,
        "the restored crate lands too"
    );
}

#[test]
fn a_snapshot_taken_right_after_loading_continues_with_the_same_hashes() {
    // The app builds its physics world from the scene's components before tick 0, as a
    // restore does: otherwise the gameplay of tick 0 would query an empty world in the
    // original run and the rebuilt one after a restore.
    let dir = content(&[("scenes/drop.ron", DROP)]);
    let mut original = app(
        &PROBING,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    let snapshot = original.world().snapshot().expect("snapshot");
    let mut restored = app(
        &PROBING,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    hashes(&mut restored, 3);
    restored.restore(&snapshot).expect("restore");
    assert_eq!(restored.current_tick(), Tick(0));
    let expected = hashes(&mut original, 20);
    let seen = original.world().resource::<Probe>().below;
    assert!(seen > 4.0, "the probe sees the falling crate: {seen}");
    assert_same_hashes(&expected, &hashes(&mut restored, 20), 0);
}

/// A walk: forward from tick 0, 1000 counts to the left (28 degrees at 0.028 degrees per
/// count) at tick 64, stop at tick 128; 192 ticks.
fn walk_script() -> ScriptedInput {
    ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
        .axis(0, "MoveForward", 1.0)
        .mouse(64, -1000.0, 0.0)
        .axis(128, "MoveForward", 0.0)
        .length(192)
}

#[test]
fn a_replayed_recording_walks_the_character_and_turns_it_with_the_mouse() {
    let dir = content(&[("scenes/walk.ron", WALK)]);
    let recording = walk_script()
        .build(&default_bindings())
        .expect("a valid script");
    let file = dir.path().join("recordings").join("walk.input.ron");
    recording.save(&file).expect("save the recording");
    let replay = Replay::parse(
        fs::read_to_string(&file).expect("read it back"),
        "recordings/walk.input.ron",
    )
    .expect("a valid recording");
    assert_eq!(replay.recording, recording, "the file round-trips");
    let options = EngineOptions {
        input: EngineInput::Replay(replay),
        ..EngineOptions::default()
    };
    let mut app = app(&PLAIN, dir.path(), "scenes/walk.ron", options);
    let player = app.world().find_by_name("player").expect("player");
    let view = |app: &App| *app.world().get::<ViewAngles>(player).expect("a view");
    let speed = |app: &App| {
        let state = app.world().get::<MoveState>(player).map(|state| *state);
        state.map_or(0.0, |state| state.velocity.length())
    };

    for _ in 0..64 {
        app.tick();
    }
    let walked = transform(&app, "player");
    assert!(walked.translation.z < -2.0, "forward is -Z: {walked:?}");
    // Straight ahead, but for the sub-millimetre slides of the character controller.
    assert!(
        walked.translation.x.abs() < 1e-3,
        "straight ahead: {walked:?}"
    );
    assert!(
        walked.translation.y.abs() < 1e-3,
        "on the floor: {walked:?}"
    );
    assert_eq!(view(&app).yaw, 0.0);
    assert_eq!(walked.rotation, Transform::IDENTITY.rotation);

    app.tick(); // tick 64: the mouse turns the view, the bridge the body and the intent
    let yaw = view(&app).yaw;
    assert!((yaw - 28.0).abs() < 1e-3, "28 degrees to the left: {yaw}");
    let turned = transform(&app, "player");
    assert_eq!(turned.rotation, Transform::from_yaw_degrees(yaw).rotation);
    let intent = *app.world().get::<MoveIntent>(player).expect("an intent");
    assert_eq!((intent.forward, intent.yaw_degrees), (1.0, yaw));

    for _ in 65..128 {
        app.tick();
    }
    let later = transform(&app, "player");
    let moved = later.translation - turned.translation;
    // Positive yaw turns from -Z towards -X: (-sin 28°, -cos 28°) = (-0.47, -0.88).
    assert!(
        moved.x < -1.0 && moved.z < -2.0,
        "towards the new yaw: {moved}"
    );
    // The velocity turns with the ground acceleration and friction of the movement model
    // (ADR-0041): its sideways part fades by the friction of every tick, so after half a
    // second it runs within a few degrees of the view.
    let velocity = app
        .world()
        .get::<MoveState>(player)
        .map(|state| state.velocity)
        .expect("a move state");
    let heading = (-velocity.x).atan2(-velocity.z).to_degrees();
    assert!(
        (25.0..28.01).contains(&heading),
        "towards 28 degrees: {velocity} ({heading})"
    );
    let running = speed(&app);
    assert!(running > 4.0, "running speed: {running}");

    for _ in 128..192 {
        app.tick();
    }
    assert_eq!(app.current_tick(), Tick(192));
    assert!(speed(&app) < 0.05 * running, "stopped: {}", speed(&app));
    let end = transform(&app, "player");
    assert!(
        end.translation.y.abs() < 1e-3,
        "still on the floor: {end:?}"
    );
    let hash = app.world().state_hash().expect("hash");
    eprintln!("walk replay hash after 192 ticks: {hash}");
    assert_eq!(hash.to_string(), WALK_HASH);
}

#[test]
fn a_restored_replay_continues_with_the_same_hashes() {
    let dir = content(&[("scenes/walk.ron", WALK)]);
    let recording = walk_script()
        .build(&default_bindings())
        .expect("a valid script");
    let replaying = || EngineOptions {
        input: EngineInput::Replay(Replay::new(recording.clone(), "walk")),
        ..EngineOptions::default()
    };
    // Right after loading, while running straight, and right after the turn; the probing
    // gameplay shoots at the player's body every tick, so the character's body must be where
    // the restored components say.
    for warmup in [0, 40, 66] {
        let mut original = app(&PROBING, dir.path(), "scenes/walk.ron", replaying());
        hashes(&mut original, warmup);
        let snapshot = original.world().snapshot().expect("snapshot");
        let mut restored = app(&PROBING, dir.path(), "scenes/walk.ron", replaying());
        hashes(&mut restored, 5);
        restored.restore(&snapshot).expect("restore");
        let rest = 192 - warmup;
        let expected = hashes(&mut original, rest);
        assert!(
            original.world().resource::<Probe>().player,
            "the probe hits the player"
        );
        assert_same_hashes(&expected, &hashes(&mut restored, rest), warmup);
    }
}

#[test]
fn a_character_that_loses_its_view_comes_to_rest() {
    let dir = content(&[("scenes/walk.ron", WALK)]);
    let mut app = app(&PLAIN, dir.path(), "scenes/walk.ron", running_bot());
    let player = app.world().find_by_name("player").expect("player");
    let speed = |app: &App| {
        let state = app.world().get::<MoveState>(player).map(|state| *state);
        state.map_or(0.0, |state| state.velocity.length())
    };
    for _ in 0..64 {
        app.tick();
    }
    let running = speed(&app);
    assert!(running > 4.0, "the bot runs: {running}");
    // Its view goes (death, spectating): the input no longer drives it.
    app.world_mut().remove::<ViewAngles>(player);
    for _ in 0..128 {
        app.tick();
    }
    let intent = *app
        .world()
        .get::<MoveIntent>(player)
        .expect("still an intent");
    assert_eq!(
        intent,
        MoveIntent {
            yaw_degrees: intent.yaw_degrees,
            ..MoveIntent::default()
        },
        "the idle intent"
    );
    assert!(speed(&app) < 1e-3, "it stopped: {}", speed(&app));
    let stopped = transform(&app, "player").translation;
    for _ in 0..32 {
        app.tick();
    }
    let later = transform(&app, "player").translation;
    // Within the sub-micrometre ground snapping of the character controller.
    assert!(
        later.abs_diff_eq(stopped, 1e-5),
        "at rest: {stopped} then {later}"
    );
    assert!(stopped.y.abs() < 1e-3, "on the floor: {stopped}");
}

#[test]
fn a_recording_with_an_unknown_action_is_reported_with_file_line_and_field() {
    let recording = r#"InputRecording(
    version: 1,
    tick_rate: 128,
    bindings_hash: "0000000000000000",
    mouse_motion_action: "Look",
    look: (sensitivity: 0.028),
    ticks: 10,
    frames: [
        (tick: 0, axes: {"MoveForward": 1.0}),
        (tick: 2, held: ["Sprint"], axes: {"MoveForward": 1.0}),
    ],
)
"#;
    let dir = content(&[("scenes/walk.ron", WALK)]);
    let replay = Replay::parse(recording, "recordings/sprint.input.ron").expect("well formed");
    let options = EngineOptions {
        input: EngineInput::Replay(replay),
        ..EngineOptions::default()
    };
    let error = PLAIN
        .scene_app_with(
            &ContentRoot::new(dir.path()),
            &path("scenes/walk.ron"),
            None,
            options,
        )
        .expect_err("Sprint is not an action");
    let SceneAppError::Engine(EngineError::Recording(problems)) = &error else {
        panic!("expected a recording error, got {error}");
    };
    let sprint = problems
        .iter()
        .find(|problem| problem.is_error())
        .expect("an error");
    assert_eq!(sprint.file.as_deref(), Some("recordings/sprint.input.ron"));
    assert_eq!(sprint.field.as_deref(), Some("frames[1].held"));
    assert_eq!(sprint.line, Some(10), "the line of the frame: {sprint}");
    assert!(
        sprint
            .message
            .contains("frame of tick 2: action `Sprint` is not in the bindings"),
        "{sprint}"
    );
    // The bindings hash differs too: a warning, reported with the error.
    assert!(problems.iter().any(|problem| !problem.is_error()));
    assert_eq!(error.diagnostics(), *problems);
}

#[test]
fn the_game_bindings_come_from_its_content_or_the_engine_defaults() {
    let none = content(&[]);
    assert_eq!(
        engine::game_bindings(&ContentRoot::new(none.path())),
        Ok(default_bindings())
    );

    let own = r#"Bindings(
    actions: [(name: "Shoot", kind: Button), (name: "Look", kind: Axis2)],
    bindings: [(action: "Shoot", input: MouseButton(Left)), (action: "Look", input: MouseMotion)],
)
"#;
    let dir = content(&[(BINDINGS_FILE, own)]);
    let bindings = engine::game_bindings(&ContentRoot::new(dir.path())).expect("valid");
    assert_eq!(bindings.actions().len(), 2);
    assert!(bindings.action("Shoot").is_some());

    let broken =
        "Bindings(\n    actions: [(name: \"Fire\", kind: Trigger)],\n    bindings: [],\n)\n";
    let dir = content(&[(BINDINGS_FILE, broken)]);
    let Err(EngineError::Bindings(problems)) = engine::game_bindings(&ContentRoot::new(dir.path()))
    else {
        panic!("a broken bindings file is an error");
    };
    assert_eq!(problems[0].file.as_deref(), Some(BINDINGS_FILE));
    assert_eq!(problems[0].line, Some(2), "{}", problems[0]);
}

#[test]
fn without_a_bindings_file_custom_and_live_sources_get_the_engine_defaults() {
    let dir = content(&[("scenes/walk.ron", WALK)]);
    let mut bot = app(&PLAIN, dir.path(), "scenes/walk.ron", running_bot());
    assert_eq!(*bot.world().resource::<Bindings>(), default_bindings());
    for _ in 0..32 {
        bot.tick();
    }
    assert!(
        transform(&bot, "player").translation.z < -0.5,
        "the bot runs"
    );

    let options = EngineOptions {
        input: EngineInput::Live(LookSettings::default()),
        audio: AudioOutput::Null,
    };
    let mut live = app(&PLAIN, dir.path(), "scenes/walk.ron", options);
    let world = live.world_mut();
    assert_eq!(*world.resource::<Bindings>(), default_bindings());
    assert!(
        world.resource_mut::<ActiveSource>().live_mut().is_some(),
        "the window runner pushes its events into the live accumulator"
    );
    live.tick();
    let still = transform(&live, "player").translation;
    assert!(
        still.abs_diff_eq(Vec3::ZERO, 1e-4),
        "no events, no motion: {still}"
    );
}

/// The bindings of a game with a `Sprint` button, which the engine's defaults do not have.
const SPRINT_BINDINGS: &str = r#"Bindings(
    actions: [
        (name: "Sprint", kind: Button),
        (name: "MoveForward", kind: Axis1),
        (name: "Look", kind: Axis2),
    ],
    bindings: [
        (action: "Sprint", input: Key("ShiftLeft")),
        (action: "MoveForward", input: Key("KeyW")),
        (action: "Look", input: MouseMotion),
    ],
)
"#;

#[test]
fn the_game_bindings_file_checks_replays_and_goes_to_custom_and_live_sources() {
    let dir = content(&[("scenes/walk.ron", WALK), (BINDINGS_FILE, SPRINT_BINDINGS)]);
    let bindings = Bindings::from_ron(SPRINT_BINDINGS, BINDINGS_FILE).expect("valid bindings");
    // A session that sprints: it does not fit the engine's defaults, only the game's bindings.
    let recording = ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
        .axis(0, "MoveForward", 1.0)
        .press(2, "Sprint")
        .length(8)
        .build(&bindings)
        .expect("a valid script");
    let sprint = Replay::new(recording, "recordings/sprint.input.ron");
    assert!(
        sprint
            .check(&default_bindings())
            .iter()
            .any(Diagnostic::is_error),
        "Sprint is not in the defaults"
    );
    assert!(
        sprint.check(&bindings).is_empty(),
        "it fits the game's bindings"
    );
    let options = EngineOptions {
        input: EngineInput::Replay(sprint),
        ..EngineOptions::default()
    };
    let mut replay = app(&PLAIN, dir.path(), "scenes/walk.ron", options);
    for _ in 0..3 {
        replay.tick();
    }
    assert!(replay.world().resource::<InputFrame>().is_held("Sprint"));

    let bot = app(&PLAIN, dir.path(), "scenes/walk.ron", running_bot());
    assert_eq!(*bot.world().resource::<Bindings>(), bindings);
    let options = EngineOptions {
        input: EngineInput::Live(LookSettings::default()),
        ..EngineOptions::default()
    };
    let live = app(&PLAIN, dir.path(), "scenes/walk.ron", options);
    assert_eq!(*live.world().resource::<Bindings>(), bindings);
}

#[test]
fn a_broken_bindings_file_stops_only_the_sources_that_use_it() {
    let broken =
        "Bindings(\n    actions: [(name: \"Fire\", kind: Trigger)],\n    bindings: [],\n)\n";
    let dir = content(&[("scenes/walk.ron", WALK), (BINDINGS_FILE, broken)]);
    // A run without input never reads them.
    let mut quiet = app(
        &PLAIN,
        dir.path(),
        "scenes/walk.ron",
        EngineOptions::default(),
    );
    quiet.tick();

    let recording = walk_script()
        .build(&default_bindings())
        .expect("a valid script");
    let sources = [
        EngineInput::Replay(Replay::new(recording, "recordings/walk.input.ron")),
        running_bot().input,
        EngineInput::Live(LookSettings::default()),
    ];
    for input in sources {
        let source = format!("{input:?}");
        let options = EngineOptions {
            input,
            ..EngineOptions::default()
        };
        let error = PLAIN
            .scene_app_with(
                &ContentRoot::new(dir.path()),
                &path("scenes/walk.ron"),
                None,
                options,
            )
            .expect_err("the bindings are broken");
        let SceneAppError::Engine(EngineError::Bindings(problems)) = &error else {
            panic!("{source}: expected a bindings error, got {error}");
        };
        assert_eq!(problems[0].file.as_deref(), Some(BINDINGS_FILE), "{source}");
        assert_eq!(problems[0].line, Some(2), "{source}: {}", problems[0]);
    }
}

/// One system of the game in every phase, named after it.
const EVERYWHERE: Game = Game {
    name: "everywhere",
    description: "a system of its own in every phase",
    content_dir: "unused: the tests pass their own content root",
    setup: |builder| {
        builder
            .add_system(Phase::Input, "game_input", |_| {})
            .add_system(Phase::PreUpdate, "game_pre_update", |_| {})
            .add_system(Phase::Gameplay, "game_gameplay", |_| {})
            .add_system(Phase::Physics, "game_physics", |_| {})
            .add_system(Phase::PostUpdate, "game_post_update", |_| {})
            .add_system(Phase::Extract, "game_extract", |_| {});
    },
};

#[test]
fn the_engine_systems_surround_the_game_systems_in_every_phase() {
    // The order contract of ADR-0140 with the gameplay of ADR-0121 (each first in its phase:
    // the pose history before the input, the eye pitch and the hitscan before the game's
    // systems), which the renderer's extraction (after the physics debug draw) builds on.
    let app = EVERYWHERE.builder().build().expect("build");
    let order: Vec<(Phase, String)> = app
        .systems()
        .into_iter()
        .map(|system| (system.phase, system.name))
        .collect();
    let expected = [
        (Phase::Input, RECORD_POSES),
        (Phase::Input, "input_read"),
        (Phase::Input, "input_record"),
        (Phase::Input, "input_look"),
        (Phase::Input, INPUT_BRIDGE),
        (Phase::Input, "game_input"),
        (Phase::Input, "audio_begin_tick"),
        (Phase::PreUpdate, EYE_PITCH),
        (Phase::PreUpdate, "game_pre_update"),
        (Phase::Gameplay, FIRE_HITSCAN),
        (Phase::Gameplay, "game_gameplay"),
        (Phase::Physics, "physics_sync"),
        (Phase::Physics, "physics_characters"),
        (Phase::Physics, "physics_step"),
        (Phase::Physics, "physics_write_back"),
        (Phase::Physics, "game_physics"),
        (Phase::PostUpdate, PROPAGATE_TRANSFORMS),
        (Phase::PostUpdate, SHOT_EFFECTS),
        (Phase::PostUpdate, "game_post_update"),
        (Phase::PostUpdate, "audio_listener"),
        (Phase::PostUpdate, "audio_requests"),
        (Phase::PostUpdate, "audio_emitters"),
        (Phase::PostUpdate, "audio_log"),
        (Phase::Commands, "apply_commands"),
        (Phase::Extract, "physics_debug_draw"),
        (Phase::Extract, "game_extract"),
    ]
    .map(|(phase, name)| (phase, name.to_owned()));
    assert_eq!(order, expected);
}

#[test]
fn a_snapshot_without_look_settings_is_refused_and_changes_nothing() {
    let dir = content(&[("scenes/walk.ron", WALK)]);
    let mut app = app(&PLAIN, dir.path(), "scenes/walk.ron", running_bot());
    hashes(&mut app, 5);
    let before = app.world().state_hash().expect("hash");
    // A snapshot of the same scene written before the engine's subsystems were wired in (the
    // M2 build) has none of their resources: `input_look` would stop at the first tick.
    let mut old = app.world().snapshot().expect("snapshot");
    for resource in ["LookSettings", "InputFrame", "PhysicsConfig"] {
        old.resources.remove(resource);
    }
    let error = app.restore(&old).expect_err("no LookSettings");
    assert_eq!(
        error,
        RestoreError::MissingEngineResource {
            resource: "LookSettings"
        }
    );
    let diagnostic = error.to_diagnostic("mid.json");
    assert_eq!(diagnostic.file.as_deref(), Some("mid.json"));
    assert_eq!(diagnostic.field.as_deref(), Some("resources.LookSettings"));
    assert!(
        diagnostic.message.contains("older build"),
        "{}",
        diagnostic.message
    );
    assert_eq!(
        app.world().state_hash().expect("hash"),
        before,
        "nothing changed"
    );

    // The input systems insert the frame of every tick and the physics reads its configuration
    // only when there is one: a snapshot without them restores and runs.
    let mut lean = app.world().snapshot().expect("snapshot");
    lean.resources.remove("InputFrame");
    lean.resources.remove("PhysicsConfig");
    app.restore(&lean).expect("LookSettings is there");
    hashes(&mut app, 3);
}

#[test]
fn a_replay_refuses_a_snapshot_whose_look_settings_turn_the_view_differently() {
    let dir = content(&[("scenes/walk.ron", WALK)]);
    let fast = LookSettings::new(Sensitivity::from_degrees_per_count(0.1).expect("valid"));
    let recording = ScriptedInput::new(TickRate::DEFAULT, fast)
        .axis(0, "MoveForward", 1.0)
        .mouse(64, -1000.0, 0.0)
        .length(128)
        .build(&default_bindings())
        .expect("a valid script");
    let replaying = || EngineOptions {
        input: EngineInput::Replay(Replay::new(recording.clone(), "recordings/fast.input.ron")),
        ..EngineOptions::default()
    };
    // A run without input (and `ferro inspect`) has the default look settings.
    let mut plain = app(
        &PLAIN,
        dir.path(),
        "scenes/walk.ron",
        EngineOptions::default(),
    );
    hashes(&mut plain, 50);
    let foreign = plain.world().snapshot().expect("snapshot");
    let mut replay = app(&PLAIN, dir.path(), "scenes/walk.ron", replaying());
    let before = replay.world().state_hash().expect("hash");
    let error = replay.restore(&foreign).expect_err("other look settings");
    let RestoreError::ReplayLook {
        recording: header,
        snapshot,
    } = &error
    else {
        panic!("expected a look settings error, got {error}");
    };
    assert!(header.contains("\"sensitivity\":0.1"), "{header}");
    assert!(snapshot.contains("\"sensitivity\":0.028"), "{snapshot}");
    let diagnostic = error.to_diagnostic("plain.json");
    assert_eq!(diagnostic.field.as_deref(), Some("resources.LookSettings"));
    assert_eq!(diagnostic.found.as_deref(), Some(snapshot.as_str()));
    assert_eq!(
        replay.world().state_hash().expect("hash"),
        before,
        "nothing changed"
    );
    assert_eq!(*replay.world().resource::<LookSettings>(), fast);

    // Settings that turn the view alike are accepted, like the check of the recording does
    // (`LookSettings::rotates_like`): here a pitch limit written as its negative.
    let mut alike = foreign.clone();
    alike.resources.insert(
        "LookSettings".to_owned(),
        serde_json::json!({"sensitivity": 0.1, "invert_y": false, "max_pitch": -89.0}),
    );
    replay.restore(&alike).expect("the same rotation");

    // A snapshot of the same replay continues with the same hashes.
    let mut original = app(&PLAIN, dir.path(), "scenes/walk.ron", replaying());
    hashes(&mut original, 50);
    let own = original.world().snapshot().expect("snapshot");
    replay.restore(&own).expect("the replay's own snapshot");
    assert_same_hashes(&hashes(&mut original, 78), &hashes(&mut replay, 78), 50);
}

/// A 16-bit mono PCM WAV file of `samples` at `rate` Hz.
fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).expect("a short sound");
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes()); // bytes per second
    out.extend_from_slice(&2_u16.to_le_bytes()); // bytes per frame
    out.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Asks for a beep from the speaker at tick 3 (a game's `Gameplay` system).
fn beeper(world: &mut World) {
    if world.resource::<SimTime>().tick != Tick(3) {
        return;
    }
    let speaker = world
        .find_by_name("speaker")
        .expect("the scene has a speaker");
    world.send_event(PlaySound::new("sounds/beep.ron").with_emitter(speaker));
}

const BEEPING: Game = Game {
    name: "beeping",
    description: "a speaker that beeps once",
    content_dir: "unused: the tests pass their own content root",
    setup: |builder| {
        builder.add_system(Phase::Gameplay, "beeper", beeper);
    },
};

const SPEAKER: &str = r#"Scene(
    entities: [
        (name: "listener", transform: (pos: (0, 0, 0)), components: { "AudioListener": () }),
        (name: "speaker", transform: (pos: (3, 0, -4))),
    ],
)
"#;

#[test]
fn a_play_request_is_a_sound_line_of_the_event_log() {
    let dir = content(&[
        ("scenes/speaker.ron", SPEAKER),
        (
            "sounds/beep.ron",
            "SoundDef(files: [\"sounds/beep.wav\"], spatial: ())\n",
        ),
    ]);
    write(dir.path(), "sounds/beep.wav", &wav(&[1000; 800], 8000));
    let out = dir.path().join("out");
    let mut beeping = app(
        &BEEPING,
        dir.path(),
        "scenes/speaker.ron",
        EngineOptions::default(),
    );
    let options = RunOptions {
        ticks: 10,
        out_dir: Some(out.clone()),
        ..RunOptions::default()
    };
    let report = run_headless(&mut beeping, &options).expect("run");
    assert!(report.completed, "{:?}", report.failure());

    let lines: Vec<EventLine> = fs::read_to_string(out.join("events.jsonl"))
        .expect("events.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event line"))
        .collect();
    assert_eq!(report.events, lines.len() as u64, "sound lines are counted");
    let played = lines
        .iter()
        .position(|line| line.kind == "SoundPlayed")
        .expect("the beep was played");
    let sound = &lines[played];
    assert_eq!(sound.tick, Tick(3));
    assert_eq!(sound.entity.as_deref(), Some("speaker"));
    assert_eq!(sound.data["sound"], "sounds/beep.ron");
    assert_eq!(sound.data["distance"], 5.0);
    // Its `seq` is the number of world events sent before it (ADR-0063): the request is the
    // last of them.
    let request = &lines[played - 1];
    assert_eq!(
        (request.tick, request.kind.as_str()),
        (Tick(3), "PlaySound")
    );
    let world_events_before = lines[..played]
        .iter()
        .filter(|line| !line.kind.starts_with("Sound"))
        .count() as u64;
    assert_eq!(sound.seq, world_events_before);
    assert_eq!(sound.seq, request.seq + 1);
    assert!(
        lines.windows(2).all(|pair| pair[0].seq <= pair[1].seq),
        "seq never decreases along the file"
    );
    let world_seqs: Vec<u64> = lines
        .iter()
        .filter(|line| !line.kind.starts_with("Sound"))
        .map(|line| line.seq)
        .collect();
    assert!(
        world_seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "unique for the world's events: {world_seqs:?}"
    );

    // Audio never changes the state: the same run without the sounds has the same hash.
    let silent = content(&[("scenes/speaker.ron", SPEAKER)]);
    let mut quiet = app(
        &BEEPING,
        silent.path(),
        "scenes/speaker.ron",
        EngineOptions::default(),
    );
    let quiet_report = run_headless(
        &mut quiet,
        &RunOptions {
            ticks: 10,
            ..RunOptions::default()
        },
    )
    .expect("run");
    assert_eq!(quiet_report.final_hash, report.final_hash);
    assert_eq!(
        quiet_report.events + 1,
        report.events,
        "one sound line less"
    );
}

#[test]
fn broken_sounds_are_diagnostics_of_the_app() {
    let dir = content(&[
        ("scenes/speaker.ron", SPEAKER),
        (
            "sounds/beep.ron",
            "SoundDef(files: [\"sounds/missing.wav\"])\n",
        ),
    ]);
    let error = BEEPING
        .scene_app_with(
            &ContentRoot::new(dir.path()),
            &path("scenes/speaker.ron"),
            None,
            EngineOptions::default(),
        )
        .expect_err("the audio file is missing");
    let SceneAppError::Engine(EngineError::Sounds(problems)) = &error else {
        panic!("expected a sound error, got {error}");
    };
    assert!(
        problems
            .iter()
            .any(|problem| problem.file.as_deref() == Some("sounds/beep.ron")),
        "{problems:?}"
    );
}

#[test]
fn debug_lines_do_not_grow_across_ticks() {
    let dir = content(&[("scenes/drop.ron", DROP)]);
    let mut app = app(
        &PLAIN,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    app.world_mut().insert_resource(PhysicsDebug::ALL);
    app.set_extract(true);
    let counts: Vec<usize> = (0..10)
        .map(|_| {
            app.tick();
            app.world().resource::<DebugLines>().len()
        })
        .collect();
    assert!(counts[0] > 0, "the colliders are drawn");
    assert!(
        counts.iter().all(|count| *count == counts[0]),
        "the lines of one tick only: {counts:?}"
    );
}
