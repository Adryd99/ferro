//! Determinism of the sub-tick shots (ADR-0120): a scripted session with moving, turning and
//! physics-driven targets gives the same shots and per-tick state hashes in two runs and after
//! a restore from a snapshot (also for a click after the restore that shows ticks from before
//! it), and its shots have the same fingerprint on every platform.

mod common;

use common::{
    Slide, entity, range_app, recording, script, spawn_bot, spawn_floor, spawn_player,
    spawn_walker, spawn_wall,
};
use ferro_app::App;
use ferro_app::gameplay::{PoseHistory, Shot};
use ferro_core::Hash64;
use ferro_core::math::Vec3;
use ferro_ecs::Snapshot;
use ferro_input::{InputRecording, Shown, ViewAngles};
use ferro_physics::MoveIntent;

/// Ticks of the session.
const TICKS: u64 = 120;

/// Ticks run before the snapshot of the restore test (the state at tick 19).
const SNAPSHOT_AFTER: u64 = 20;

/// The session: clicks with sub-tick samples, frames one to three ticks old, mouse motion.
fn session() -> InputRecording {
    let mut script = script()
        .fire(5, 0.5, Shown::new(1, 0.5))
        .fire(19, 0.2, Shown::new(1, 0.2))
        // The first tick after the restore: 86 counts down (2.4°) aim at the turning body,
        // whose box the shot meets where the interpolated rotation put it; back up after.
        .mouse_at(20, 0.2, 0.0, 86.0)
        .fire(20, 0.5, Shown::new(1, 0.5))
        .mouse_at(20, 0.8, 0.0, -86.0)
        // Showing ticks 18 and 19, both from before the snapshot.
        .fire(21, 0.7, Shown::new(3, 0.5))
        .fire(24, 0.1, Shown::new(1, 0.0))
        .mouse_at(40, 0.3, 200.0, 0.0)
        .fire(40, 0.5, Shown::new(2, 0.4))
        .mouse_at(41, 0.0, -200.0, 0.0);
    for tick in (70..100).step_by(4) {
        script = script.fire(tick, 0.5, Shown::new(1, 0.5));
    }
    recording(&script.length(TICKS))
}

/// The range of the session: a bot sliding and turning across the view 10 m ahead, a bot that
/// walks across 15 m ahead as a physics character, a back wall 20 m ahead.
fn app() -> App {
    range_app(
        |world| {
            spawn_floor(world)?;
            spawn_wall(
                world,
                "back_wall",
                Vec3::new(0.0, 2.0, -20.0),
                Vec3::new(3.0, 2.0, 0.5),
            )?;
            spawn_player(world, Vec3::ZERO, ViewAngles::default())?;
            // The head crosses the line of sight (x = 0) during tick 18.
            let slider = spawn_bot(world, "bot_1", Vec3::new(-1.85, 0.0, -10.0))?;
            world.insert(
                slider,
                Slide {
                    velocity: [12.8, 0.0, 0.0],
                    spin_degrees: 90.0,
                },
            )?;
            spawn_walker(
                world,
                "bot_2",
                Vec3::new(3.0, 0.0, -15.0),
                MoveIntent {
                    right: -1.0,
                    ..MoveIntent::default()
                },
            )
            .map(drop)
        },
        session(),
    )
}

/// What a run produced: the state hash after every tick and the shots of every tick.
#[derive(Debug, PartialEq)]
struct Run {
    hashes: Vec<Hash64>,
    shots: Vec<Shot>,
}

/// Runs `app` until `SimTime.tick` is `until`.
fn run(app: &mut App, until: u64) -> Run {
    let mut run = Run {
        hashes: Vec::new(),
        shots: Vec::new(),
    };
    while app.current_tick().0 < until {
        app.tick();
        run.hashes.push(app.world().state_hash().expect("hash"));
        run.shots
            .extend(app.world().events::<Shot>().iter().cloned());
    }
    run
}

/// The names of what the shots hit, with their parts.
fn outcomes(app: &App, shots: &[Shot]) -> Vec<(u64, Option<String>, Option<String>)> {
    shots
        .iter()
        .map(|shot| {
            let name = shot
                .entity
                .and_then(|entity| app.world().name_of(entity))
                .map(str::to_owned);
            (shot.tick.0, name, shot.part.clone())
        })
        .collect()
}

#[test]
fn two_runs_give_the_same_shots_and_hashes() {
    let mut first = app();
    let mut second = app();
    let a = run(&mut first, TICKS);
    let b = run(&mut second, TICKS);
    assert_eq!(a.hashes.len(), TICKS as usize);
    assert_eq!(a, b);
    // The first clicks, as the geometry says: the back wall left of the sliding bot, its head
    // as it crosses, its body (aimed lower), its head from a frame three ticks old, the back
    // wall again once it has passed.
    let hits = outcomes(&first, &a.shots);
    let back_wall = || Some("back_wall".to_owned());
    let bot_1 = || Some("bot_1".to_owned());
    let part = |name: &str| Some(name.to_owned());
    assert_eq!(
        hits[..5],
        [
            (5, back_wall(), None),
            (19, bot_1(), part("head")),
            (20, bot_1(), part("body")),
            (21, bot_1(), part("head")),
            (24, back_wall(), None),
        ]
    );
    assert_eq!(a.shots.len(), 14, "{hits:?}");
}

#[test]
fn a_restored_world_shoots_like_the_original() {
    let mut original = app();
    let full = run(&mut original, TICKS);

    let mut interrupted = app();
    let before = run(&mut interrupted, SNAPSHOT_AFTER);
    let snapshot = interrupted.world().snapshot().expect("snapshot");
    // The history is simulated state: it travels with the snapshot, through its JSON file.
    let bot = entity(&interrupted, "bot_1");
    let history = interrupted
        .world()
        .get::<PoseHistory>(bot)
        .expect("a history")
        .clone();
    assert_eq!(
        history.last_tick().map(|tick| tick.0),
        Some(SNAPSHOT_AFTER - 1)
    );
    let file = Snapshot::from_json(&snapshot.to_pretty_json()).expect("the snapshot reads back");

    let mut restored = app();
    restored.restore(&file).expect("restore");
    ferro_physics::ecs::rebuild(restored.world_mut());
    assert_eq!(
        restored.world().state_hash().expect("hash"),
        snapshot.hash()
    );
    assert_eq!(
        restored.world().get::<PoseHistory>(bot).map(|h| h.clone()),
        Some(history)
    );
    let after = run(&mut restored, TICKS);

    let split = SNAPSHOT_AFTER as usize;
    assert_eq!(before.hashes[..], full.hashes[..split]);
    assert_eq!(
        after.hashes[..],
        full.hashes[split..],
        "per-tick hashes after the restore"
    );
    let shots_after: Vec<&Shot> = full
        .shots
        .iter()
        .filter(|shot| shot.tick.0 >= SNAPSHOT_AFTER)
        .collect();
    assert_eq!(after.shots.iter().collect::<Vec<_>>(), shots_after);
    // The first clicks after the restore showed ticks from before the snapshot, and hit.
    let first: Vec<(u64, Option<&str>)> = after.shots[..2]
        .iter()
        .map(|shot| (shot.tick.0, shot.part.as_deref()))
        .collect();
    assert_eq!(first, [(20, Some("body")), (21, Some("head"))]);
}

#[test]
fn the_shots_have_the_same_fingerprint_on_every_platform() {
    let mut app = app();
    let session = run(&mut app, TICKS);
    // The shots as JSON lines: points, normals and directions come from the physics (character
    // movement, ray casts), the input (view angles) and the pose interpolation (lerp and slerp
    // with libm), all of which must give the same bits on Windows and Linux.
    let lines: Vec<String> = session
        .shots
        .iter()
        .map(|shot| serde_json::to_string(shot).expect("json"))
        .collect();
    let fingerprint = Hash64::of(lines.join("\n").as_bytes());
    let last = session.hashes.last().expect("hashes");
    println!("shot fingerprint {fingerprint}, final state hash {last}");
    for line in &lines {
        println!("{line}");
    }
    // A different value means the shot results changed: a different format of the `Shot`
    // event, a change of the shot math or of the subsystems it uses, or a platform dependency.
    assert_eq!(fingerprint.to_string(), "993d9072e1074f3f");
}
