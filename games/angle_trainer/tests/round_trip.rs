//! The definition of done of M2 at library level, on the trainer's own range: the scene file
//! loads, its state dumps to JSON (the snapshot `ferro inspect` writes) and reloads identical,
//! and the reloaded app continues with the same hash at every tick as the original.

use angle_trainer::{GAME, PeekMotion, PeekPhase};
use ferro_app::App;
use ferro_core::{AssetPath, Hash64, Transform};
use ferro_ecs::Snapshot;

fn range_a() -> AssetPath {
    AssetPath::parse("scenes/range_a.ron").expect("valid path")
}

fn app() -> App {
    GAME.scene_app(&GAME.content_root(), &range_a(), None)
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

#[test]
fn the_state_dumps_to_json_and_reloads_identical_at_any_tick() {
    // Right after loading, during the first peek, and after several peeks.
    for ticks in [0, 100, 777] {
        let mut original = app();
        hashes(&mut original, ticks);
        let text = original
            .world()
            .snapshot()
            .expect("snapshot")
            .to_pretty_json();
        let snapshot = Snapshot::from_json(&text).expect("the file reads back");

        let mut restored = app();
        restored.restore(&snapshot).expect("restore");
        let again = restored.world().snapshot().expect("snapshot");
        assert_eq!(
            again.canonical_json(),
            snapshot.canonical_json(),
            "after {ticks} ticks"
        );
        assert_eq!(again.to_pretty_json(), text, "the same file, byte for byte");
        assert_eq!(restored.current_tick(), original.current_tick());

        let expected = hashes(&mut original, 600);
        let continued = hashes(&mut restored, 600);
        assert_eq!(continued, expected, "continuing after {ticks} ticks");
    }
}

#[test]
fn loading_the_same_file_twice_gives_the_same_state() {
    let first = app();
    let second = app();
    assert_eq!(
        first.world().snapshot().expect("snapshot").canonical_json(),
        second
            .world()
            .snapshot()
            .expect("snapshot")
            .canonical_json()
    );
    assert_eq!(first.seed(), 42, "the scene's seed");
}

#[test]
fn the_bot_peeks_and_its_children_follow() {
    let mut app = app();
    let world = app.world();
    let bot = world.find_by_name("bot_1").expect("bot");
    let head = world.find_by_name("bot_1/head").expect("head");
    let start = world.get::<Transform>(bot).expect("transform").translation;
    let mut farthest = 0.0_f32;
    let mut peeks = 0;
    let mut last = PeekPhase::Waiting;
    for _ in 0..2000 {
        app.tick();
        let world = app.world();
        let Some(motion) = world.get::<PeekMotion>(bot).map(|m| m.clone()) else {
            continue;
        };
        let bot_at = world.get::<Transform>(bot).expect("transform").translation;
        let head_at = world.get::<Transform>(head).expect("transform").translation;
        assert!(
            (head_at - bot_at).abs_diff_eq(ferro_core::math::Vec3::new(0.0, 1.62, 0.0), 1e-4),
            "the head stays on the bot: {bot_at} {head_at}"
        );
        farthest = farthest.max(bot_at.distance(start));
        if last != PeekPhase::Out && motion.phase == PeekPhase::Out {
            peeks += 1;
        }
        last = motion.phase;
    }
    assert!(
        (farthest - 1.5).abs() < 1e-4,
        "a wide peek reaches 1.5 m: {farthest}"
    );
    assert!(peeks >= 2, "several peeks in 2000 ticks: {peeks}");
}

/// The state hash of the range after 1000 ticks. Windows and Linux must agree on it (M2
/// report); it changes whenever the range's content or the trainer's systems change, and is
/// then updated after running this test on both systems. M2's `3e58cd53b94a881b` changed when
/// the engine's subsystems added their resources to every game's state (ADR-0140),
/// `cd02602291d2ff35` when the bots got their hitboxes (the volumes drawn for them) and with them
/// a pose history (ADR-0121), `18e8268d4afcdc23` when the range got its two cameras
/// (ADR-0110), `cfdf40f6fb901b76` when the scene `Environment` lost its ambient light and
/// got its skies (ADR-0113), and `beb807d9cf83e1ca` until the bots got their highlight (ADR-0180).
const RANGE_A_HASH_1000: &str = "767ac64e4240aca9";

#[test]
fn range_a_has_the_same_hash_on_every_platform() {
    let mut app = app();
    let last = *hashes(&mut app, 1000).last().expect("1000 hashes");
    eprintln!("range_a hash after 1000 ticks: {last}");
    assert_eq!(last.to_string(), RANGE_A_HASH_1000);
}
