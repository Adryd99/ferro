//! The session of M6 (design §11, ADR-0122): `recordings/course_session.input.ron` is the
//! scripted session of this file, made headless on Windows in place of one recorded by hand,
//! and `recordings/course_session.hashes.jsonl` the state hash after every tick of its replay
//! on Windows (`ferro replay ... --hash-every 1`). Replaying it on any platform must give the
//! same hash at every tick: in WSL this test is the DoD of M6.
//!
//! After a change to the session, write the recording again with
//! `FERRO_RECORDING_BLESS=1 cargo test -p angle_trainer --test recordings`, then its hashes with
//! `cargo ferro replay recordings/course_session.input.ron --scene scenes/fps_course.ron
//! --hash-every 1 --out <dir>` and copy `<dir>/hashes.jsonl` over the reference (M6.md).

use std::fs;
use std::path::PathBuf;

use angle_trainer::{GAME, Kill};
use ferro_app::gameplay::Shot;
use ferro_app::{App, EngineInput, EngineOptions, Replay, TickHash, engine};
use ferro_core::{AssetPath, Tick, TickRate, Transform};
use ferro_input::{InputRecording, LookSettings, ScriptedInput, Shown};

/// The session, as a content path.
const SESSION: &str = "recordings/course_session.input.ron";

/// The hashes of its replay on Windows, as a content path.
const HASHES: &str = "recordings/course_session.hashes.jsonl";

/// Ticks of the session (6 s at 128 Hz).
const TICKS: u64 = 768;

/// Mouse counts that turn the start view to bot_1's head (16.70 degrees to the left at 0.028
/// degrees per count): the bot stands at (-3, 0, -10), its head at the eye height.
const TO_THE_BOT: f32 = -596.4;

/// A session on `scenes/fps_course.ron` with what a player does: turn to the bot over a
/// fifth of a second and click twice (the second click with the frame of two ticks before on
/// screen, within the rifle's fire interval: it does not fire), turn back, walk, run with a
/// hand that never keeps the mouse still, jump, reach the wall, strafe along it, shoot the
/// wall, counter-strafe and stop.
fn session() -> ScriptedInput {
    let mut script = ScriptedInput::new(TickRate::DEFAULT, LookSettings::default());
    for tick in 8..32 {
        script = script.mouse(tick, TO_THE_BOT / 24.0, 0.0);
    }
    script = script.fire(36, 0.4, 0.6).fire(40, 0.7, Shown::new(2, 0.3));
    for tick in 48..72 {
        script = script.mouse(tick, -TO_THE_BOT / 24.0, 0.0);
    }
    script = script
        .press(80, "Walk")
        .axis(80, "MoveForward", 1.0)
        .release(200, "Walk")
        .press(260, "Jump")
        .release(261, "Jump");
    // The hand on the mouse: a small back-and-forth every tick of the run.
    for tick in 100..400 {
        let side = if tick % 2 == 0 { 1.5 } else { -1.5 };
        script = script.mouse_at(tick, 0.5, side, -side / 3.0);
    }
    script
        .axis(480, "MoveForward", 0.0)
        .axis(480, "MoveRight", 1.0)
        .fire(520, 0.5, 0.5)
        .axis(600, "MoveRight", -1.0)
        .axis(616, "MoveRight", 0.0)
        .length(TICKS)
}

/// The session as a recording made with the trainer's bindings.
fn recording() -> InputRecording {
    let bindings = engine::game_bindings(&GAME.content_root()).expect("the trainer's bindings");
    session().build(&bindings).expect("a valid script")
}

/// The file `path` of the trainer's content folder.
fn content_file(path: &str) -> PathBuf {
    GAME.content_root().path().join(path)
}

/// The app of the course replaying the committed session, read as `ferro replay` reads it.
fn replay_app() -> App {
    let text = fs::read_to_string(content_file(SESSION)).expect("the session is committed");
    let replay = Replay::parse(text, SESSION).expect("a valid recording");
    let options = EngineOptions {
        input: EngineInput::Replay(replay),
        ..EngineOptions::default()
    };
    let scene = AssetPath::parse("scenes/fps_course.ron").expect("a valid path");
    GAME.scene_app_with(&GAME.content_root(), &scene, None, options)
        .unwrap_or_else(|error| panic!("{error}"))
        .app
}

#[test]
fn the_committed_session_is_the_scripted_one() {
    let expected = recording().to_ron().expect("RON text");
    let file = content_file(SESSION);
    if std::env::var_os("FERRO_RECORDING_BLESS").is_some() {
        fs::write(&file, &expected).expect("write the session");
    }
    let committed = fs::read_to_string(&file).expect("the session is committed");
    assert!(
        committed == expected,
        "{SESSION} is not the session of this test: write it again with \
         FERRO_RECORDING_BLESS=1, then its hashes (see the module documentation)"
    );
    assert_eq!(recording().ticks, TICKS);
}

#[test]
fn the_session_replays_with_the_hash_of_its_windows_run_at_every_tick() {
    let text = fs::read_to_string(content_file(HASHES)).expect("the hashes are committed");
    let expected: Vec<TickHash> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("a line of hashes.jsonl"))
        .collect();
    assert_eq!(
        expected.len() as u64,
        TICKS,
        "one hash per tick (--hash-every 1)"
    );
    let mut app = replay_app();
    for line in &expected {
        app.tick();
        let hash = app.world().state_hash().expect("hash");
        assert_eq!(
            (Tick(app.current_tick().0 - 1), hash),
            (line.tick, line.hash),
            "the replay differs from its Windows run"
        );
    }
}

#[test]
fn the_session_kills_the_bot_with_a_headshot_then_hits_the_wall() {
    let mut app = replay_app();
    let world = app.world();
    let (player, bot, wall) = (
        world.find_by_name("player").expect("player"),
        world.find_by_name("bot_1").expect("bot"),
        world.find_by_name("wall").expect("wall"),
    );
    let mut shots = Vec::new();
    let mut kills = Vec::new();
    for _ in 0..TICKS {
        app.tick();
        shots.extend(app.world().events::<Shot>().iter().cloned());
        kills.extend(app.world().events::<Kill>().iter().cloned());
    }
    // The click of tick 40 comes 4 ticks after the first shot, within the rifle's fire
    // interval of 13 ticks: the trigger keeps it from firing (ADR-0170).
    let summary: Vec<(Tick, Option<_>, Option<&str>)> = shots
        .iter()
        .map(|shot| (shot.tick, shot.entity, shot.part.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            (Tick(36), Some(bot), Some("head")),
            (Tick(520), Some(wall), None),
        ]
    );
    assert!(shots.iter().all(|shot| shot.by == player));
    assert_eq!(
        kills,
        [Kill {
            by: player,
            target: bot,
            part: Some("head".to_owned()),
            tick: Tick(36)
        }],
        "160 damage on the head of a bot with 150 hit points"
    );
    let feet = app
        .world()
        .get::<Transform>(player)
        .map(|transform| transform.translation)
        .expect("a transform");
    eprintln!("the session ends with the player at {feet}");
    assert!(feet.z < -13.0, "it ends by the wall: {feet}");
}
