//! The engine's subsystems in a game's app (ADR-0140): physics bodies from a scene file that
//! fall, rest and survive a restore with the same per-tick hashes; a character driven by a
//! replayed recording; sound lines in the event log; debug lines; the game's bindings.

use std::fs;
use std::path::Path;

use ferro_app::engine::{self, BINDINGS_FILE, default_bindings};
use ferro_app::{
    App, AudioOutput, EngineError, EngineInput, EngineOptions, EventLine, Game, Phase, Replay,
    RunOptions, SceneAppError, run_headless,
};
use ferro_audio::PlaySound;
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, ContentRoot, DebugLines, Hash64, SimTime, Tick, TickRate, Transform};
use ferro_ecs::{Snapshot, World};
use ferro_input::{
    ActiveSource, Bindings, InputFrame, InputSource, LookSettings, ScriptedInput, ViewAngles,
};
use ferro_physics::{BodyVelocity, MoveIntent, MoveState, PhysicsDebug};

/// A game with no components or systems of its own: only the engine's.
const PLAIN: Game = Game {
    name: "plain",
    description: "the engine's subsystems alone",
    content_dir: "unused: the tests pass their own content root",
    setup: |_| {},
};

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

/// Hash of the state after the 600 ticks of the crate scene; Windows and Linux must agree.
const DROP_HASH_600: &str = "cba5f29992d16e88";

/// Hash of the state at the end of the replayed walk; Windows and Linux must agree.
const WALK_HASH: &str = "db72b01c5e430eec";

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

#[test]
fn a_restore_while_the_crate_falls_continues_with_the_same_hashes() {
    let dir = content(&[("scenes/drop.ron", DROP)]);
    let mut original = app(
        &PLAIN,
        dir.path(),
        "scenes/drop.ron",
        EngineOptions::default(),
    );
    hashes(&mut original, 100);
    assert!(
        transform(&original, "crate").translation.y > 1.5,
        "still in the air at tick 99"
    );
    // `ferro inspect --tick 99` writes this file; `ferro sim --from` reads it back.
    let text = original
        .world()
        .snapshot()
        .expect("snapshot")
        .to_pretty_json();
    let snapshot = Snapshot::from_json(&text).expect("the file reads back");

    let mut restored = app(
        &PLAIN,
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
    if let Some(tick) = expected.iter().zip(&continued).position(|(a, b)| a != b) {
        panic!(
            "the restored run diverges at tick {}: {} vs {}",
            100 + tick,
            continued[tick],
            expected[tick]
        );
    }
    assert!(
        (transform(&restored, "crate").translation.y - 0.5).abs() < 0.02,
        "the restored crate lands too"
    );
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
    // Right after loading, while running straight, and right after the turn.
    for warmup in [0, 40, 66] {
        let mut original = app(&PLAIN, dir.path(), "scenes/walk.ron", replaying());
        hashes(&mut original, warmup);
        let snapshot = original.world().snapshot().expect("snapshot");
        let mut restored = app(&PLAIN, dir.path(), "scenes/walk.ron", replaying());
        restored.restore(&snapshot).expect("restore");
        let rest = 192 - warmup;
        assert_eq!(
            hashes(&mut restored, rest),
            hashes(&mut original, rest),
            "continuing after {warmup} ticks"
        );
    }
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
fn a_custom_source_and_live_input_use_the_game_bindings() {
    /// A bot that always runs forward.
    struct Forward;

    impl InputSource for Forward {
        fn frame(&mut self, tick: Tick) -> InputFrame {
            let mut frame = InputFrame::empty(tick);
            frame.axes.insert("MoveForward".to_owned(), 1.0);
            frame
        }
    }

    let dir = content(&[("scenes/walk.ron", WALK)]);
    let options = EngineOptions {
        input: EngineInput::Custom {
            source: Box::new(Forward),
            look: LookSettings::default(),
        },
        ..EngineOptions::default()
    };
    let mut bot = app(&PLAIN, dir.path(), "scenes/walk.ron", options);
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
