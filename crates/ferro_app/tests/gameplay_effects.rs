//! The shot effects in a game's app (ADR-0155): a scripted shot at a wall and one at a bot give
//! their records, the hole on the wall and the sound requests in the tick of each shot; the
//! event log has the `Shot`, `PlaySound` and `SoundPlayed` lines; two runs give the same
//! records, holes and hashes; the presentation state is in no snapshot and no state hash; and a
//! restore, to an earlier or a later snapshot, forgets it.

use std::fs;
use std::num::NonZeroU64;
use std::path::Path;

use ferro_app::engine::{PHYSICS_REBUILD, default_bindings};
use ferro_app::gameplay::{HitKind, SHOT_EFFECTS_RESET, ShotEffectsState, ShotRecord};
use ferro_app::{
    App, EngineInput, EngineOptions, EventLine, Game, HeadlessRun, Replay, RunOptions, RunReport,
};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, ContentRoot, Tick, TickRate};
use ferro_input::{LookSettings, ScriptedInput, ViewAngles};
use ferro_render::DecalDesc;

/// A game with no components or systems of its own: only the engine's.
const PLAIN: Game = Game {
    name: "plain",
    description: "the engine's subsystems alone",
    content_dir: "unused: the tests pass their own content root",
    setup: |_| {},
};

/// The shot effects of the player: a rifle's effects and, with `sound`, its sound.
fn effects(sound: bool) -> String {
    let sound = if sound {
        "sound: \"sounds/shot.ron\","
    } else {
        ""
    };
    format!(
        r#""ShotEffects": (
                muzzle: ["particles/flash.ron"],
                muzzle_offset: (0.1, -0.1, -0.5),
                tracer: "particles/tracer.ron",
                impact: ["particles/sparks.ron"],
                blood: ["particles/blood.ron"],
                hole: (roughness: 0.95),
                {sound}
            ),"#
    )
}

/// A wall 14 m ahead of the player, a bot's head 10 m ahead in the line of a level shot, and a
/// player with the shot effects `effects`.
fn range(effects: &str) -> String {
    format!(
        r#"Scene(
    seed: 5,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0)),
         components: {{ "Collider": (shape: Box(half_extents: (20, 0.5, 20))) }}),
        (name: "wall", transform: (pos: (0, 1.5, -14.5)),
         components: {{ "Collider": (shape: Box(half_extents: (5, 1.5, 0.5))) }}),
        (name: "bot", transform: (pos: (0, 0, -10)),
         components: {{ "Hitboxes": (parts: [
             (name: "head", shape: Sphere(radius: 0.14), offset: (translation: (0, 1.62, 0)),
              damage_multiplier: 4.0),
         ]) }}),
        (name: "player", components: {{
            "InputControlled": (),
            "ViewAngles": (yaw: 0, pitch: 0),
            "Hitscan": (range_m: 200),
            "AudioListener": (),
            {effects}
        }}),
    ],
)
"#
    )
}

/// The tick of the shot at the wall, aimed 2° up over the bot's head.
const WALL_TICK: u64 = 20;
/// The tick of the level shot at the bot's head.
const BOT_TICK: u64 = 40;
/// Ticks of the run.
const TICKS: u64 = 64;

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

fn write(root: &Path, file: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    fs::write(path, bytes).expect("write");
}

/// The content folder of the range, with a scene file `scene`.
fn content(scene: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path();
    write(root, "scenes/range.ron", scene);
    let effect = |lifetime: f32| {
        format!(
            "ParticleEffect(emitters: [(duration: 0.01, spawn: (bursts: [(time: 0.0, count: \
             4)]), lifetime: ({lifetime}, {lifetime}))])\n"
        )
    };
    write(root, "particles/flash.ron", effect(0.05));
    write(root, "particles/tracer.ron", effect(0.4));
    write(root, "particles/sparks.ron", effect(0.5));
    write(root, "particles/blood.ron", effect(0.5));
    write(
        root,
        "sounds/shot.ron",
        "SoundDef(files: [\"sounds/shot.wav\"], spatial: ())\n",
    );
    write(root, "sounds/shot.wav", wav(&[3000; 1600], 8000));
    dir
}

/// The app of the range with the two scripted shots.
fn app(dir: &Path) -> App {
    let recording = ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
        .fire(WALL_TICK, 0.25, 1.0)
        .fire(BOT_TICK, 0.75, 1.0)
        .length(TICKS)
        .build(&default_bindings())
        .expect("a valid script");
    let options = EngineOptions {
        input: EngineInput::Replay(Replay::new(recording, "two_shots")),
        ..EngineOptions::default()
    };
    let scene = AssetPath::parse("scenes/range.ron").expect("a path");
    PLAIN
        .scene_app_with(&ContentRoot::new(dir), &scene, None, options)
        .unwrap_or_else(|error| panic!("{error}"))
        .app
}

/// What a run leaves: its report, the event log, the shot records and the holes.
struct Run {
    report: RunReport,
    lines: Vec<EventLine>,
    shots: Vec<ShotRecord>,
    holes: Vec<DecalDesc>,
}

/// Runs the range for [`TICKS`] ticks, aiming over the bot before the wall shot and level
/// before the bot shot (between two ticks, as a scenario's `look_at`), with the run files in
/// `out`. `clear` empties the presentation state after the tick of the first shot.
fn run(dir: &Path, out: &Path, clear: bool) -> Run {
    let mut app = app(dir);
    let options = RunOptions {
        ticks: TICKS,
        out_dir: Some(out.to_path_buf()),
        hash_every: NonZeroU64::new(1),
        ..RunOptions::default()
    };
    let mut run = HeadlessRun::new(&mut app, &options).expect("the run files");
    let player = run
        .app()
        .world()
        .find_by_name("player")
        .expect("the player");
    let mut shots = Vec::new();
    let mut holes = Vec::new();
    for tick in 0..TICKS {
        let pitch = match tick {
            WALL_TICK => Some(2.0),
            BOT_TICK => Some(0.0),
            _ => None,
        };
        if let Some(pitch) = pitch {
            *run.app_mut()
                .world_mut()
                .get_mut::<ViewAngles>(player)
                .expect("a view") = ViewAngles::new(0.0, pitch);
        }
        assert_eq!(run.step().expect("a tick"), Some(Tick(tick)));
        if let Some(state) = run.app().world().get_resource::<ShotEffectsState>() {
            shots = state.shots().cloned().collect();
            holes = state.holes().iter().copied().collect();
        }
        if clear && tick == WALL_TICK {
            run.app_mut()
                .world_mut()
                .remove_resource::<ShotEffectsState>();
        }
    }
    let report = run.finish().expect("finish");
    assert!(report.completed, "{:?}", report.failure());
    let lines = fs::read_to_string(out.join("events.jsonl"))
        .expect("events.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event line"))
        .collect();
    Run {
        report,
        lines,
        shots,
        holes,
    }
}

#[test]
fn scripted_shots_have_their_effects_holes_and_sound_lines() {
    let dir = content(&range(&effects(true)));
    let first = run(dir.path(), &dir.path().join("out_a"), false);
    let [wall, head] = first.shots.as_slice() else {
        panic!("two shots: {:?}", first.shots);
    };
    // The wall: 2° up over the bot's head, hit at z = -14 with an impact and a hole.
    assert_eq!((wall.number, wall.tick), (0, Tick(WALL_TICK)));
    assert_eq!(wall.time, (WALL_TICK as f64 + 0.25) / 128.0);
    let hit = wall.hit.expect("the wall");
    assert_eq!(hit.kind, HitKind::World);
    assert!((hit.point.z + 14.0).abs() < 1e-4, "{}", hit.point);
    assert!(hit.normal.abs_diff_eq(Vec3::Z, 1e-5));
    assert_eq!(
        wall.hit_effects,
        [AssetPath::parse("particles/sparks.ron").expect("a path")]
    );
    let arrival = wall.arrival.expect("arrives");
    let flight = (hit.point - wall.muzzle).length() / 250.0;
    assert!((arrival - wall.time - f64::from(flight)).abs() < 1e-6);
    assert_eq!(first.holes.len(), 1, "one hole, on the wall");
    assert_eq!(first.holes[0].start_time, arrival);
    assert_eq!(first.holes[0].roughness, Some(0.95));
    // The bot: a level shot into the head, blood and no hole.
    assert_eq!((head.number, head.tick), (1, Tick(BOT_TICK)));
    let bled = head.hit.expect("the head");
    assert_eq!(bled.kind, HitKind::Character);
    assert!(
        (bled.point - Vec3::new(0.0, 1.62, -9.86)).length() < 1e-3,
        "{}",
        bled.point
    );

    // The event log: each shot, then its sound request and the sound line, in the tick of the
    // shot.
    for (tick, target) in [(WALL_TICK, "wall"), (BOT_TICK, "bot")] {
        let of_tick: Vec<&EventLine> = first
            .lines
            .iter()
            .filter(|line| line.tick == Tick(tick))
            .collect();
        let kinds: Vec<&str> = of_tick.iter().map(|line| line.kind.as_str()).collect();
        assert_eq!(kinds, ["Shot", "PlaySound", "SoundPlayed"], "tick {tick}");
        assert_eq!(of_tick[0].entity.as_deref(), Some(target));
        assert_eq!(of_tick[1].entity.as_deref(), Some("player"));
        assert_eq!(of_tick[1].data["sound"], "sounds/shot.ron");
        let origin = &of_tick[0].data["origin"];
        assert_eq!(
            &of_tick[1].data["position"], origin,
            "from the eye of the shot"
        );
        assert_eq!(of_tick[2].data["sound"], "sounds/shot.ron");
        assert_eq!(of_tick[2].entity.as_deref(), Some("player"));
    }

    // Deterministic: the same records, holes, events and hashes in a second run.
    let second = run(dir.path(), &dir.path().join("out_b"), false);
    assert_eq!(second.shots, first.shots);
    assert_eq!(second.holes, first.holes);
    assert_eq!(second.lines, first.lines);
    assert_eq!(second.report.final_hash, first.report.final_hash);
    let hashes = |out: &str| fs::read_to_string(dir.path().join(out).join("hashes.jsonl"));
    assert_eq!(
        hashes("out_a").expect("hashes"),
        hashes("out_b").expect("hashes")
    );
}

#[test]
fn the_presentation_state_is_in_no_snapshot_and_no_hash() {
    let dir = content(&range(&effects(true)));
    let kept = run(dir.path(), &dir.path().join("out_kept"), false);
    // Throwing the state away after the first shot changes what is shown, not the simulation.
    let cleared = run(dir.path(), &dir.path().join("out_cleared"), true);
    assert_eq!(cleared.shots.len(), 1, "only the shot after the clear");
    assert_eq!(cleared.shots[0].number, 0, "counted again from a new state");
    let read = |dir: &Path, out: &str, file: &str| {
        fs::read_to_string(dir.join(out).join(file)).expect("a run file")
    };
    assert_eq!(
        read(dir.path(), "out_kept", "hashes.jsonl"),
        read(dir.path(), "out_cleared", "hashes.jsonl")
    );
    assert_eq!(kept.report.final_hash, cleared.report.final_hash);
    let snapshot = read(dir.path(), "out_kept", "snapshot.json");
    assert!(!snapshot.contains("ShotEffectsState"));
    assert!(
        snapshot.contains("\"ShotEffects\""),
        "the configuration is content, like a MeshRenderer"
    );

    // Without a sound the shots look the same and the log has no sound lines: the two requests
    // were the only events of the effects, numbered like every event of the simulation.
    let silent_dir = content(&range(&effects(false)));
    let silent = run(silent_dir.path(), &silent_dir.path().join("out"), false);
    assert_eq!(silent.shots, kept.shots);
    assert_eq!(silent.holes, kept.holes);
    let kinds = |lines: &[EventLine]| -> Vec<String> {
        lines
            .iter()
            .filter(|line| line.tick == Tick(WALL_TICK) || line.tick == Tick(BOT_TICK))
            .map(|line| line.kind.clone())
            .collect()
    };
    assert_eq!(kinds(&silent.lines), ["Shot", "Shot"]);
    assert_eq!(
        kinds(&kept.lines),
        [
            "Shot",
            "PlaySound",
            "SoundPlayed",
            "Shot",
            "PlaySound",
            "SoundPlayed"
        ]
    );
    let next_seq = |text: &str| {
        let snapshot: serde_json::Value = serde_json::from_str(text).expect("a snapshot");
        snapshot["next_event_seq"]
            .as_u64()
            .expect("the event counter")
    };
    assert_eq!(
        next_seq(&snapshot),
        next_seq(&read(silent_dir.path(), "out", "snapshot.json")) + 2,
        "two sound requests (ADR-0155)"
    );
}

/// Runs the tick `app` is at, with the view [`run`] gives the player before the shot ticks.
fn step(app: &mut App) {
    let pitch = match app.current_tick().0 {
        WALL_TICK => Some(2.0),
        BOT_TICK => Some(0.0),
        _ => None,
    };
    if let Some(pitch) = pitch {
        let player = app.world().find_by_name("player").expect("the player");
        *app.world_mut()
            .get_mut::<ViewAngles>(player)
            .expect("a view") = ViewAngles::new(0.0, pitch);
    }
    app.tick();
}

/// Runs `app` until tick `end` (excluded).
fn run_until(app: &mut App, end: u64) {
    while app.current_tick().0 < end {
        step(app);
    }
}

/// The ticks of the shots `app` shows and the number of its holes.
fn shown(app: &App) -> (Vec<Tick>, usize) {
    app.world()
        .get_resource::<ShotEffectsState>()
        .map_or((Vec::new(), 0), |state| {
            let ticks = state.shots().map(|record| record.tick).collect();
            (ticks, state.holes().len())
        })
}

#[test]
fn a_restore_forgets_the_shots_of_the_other_timeline() {
    let dir = content(&range(&effects(true)));
    let mut original = app(dir.path());
    assert_eq!(
        original.restore_hooks(),
        [SHOT_EFFECTS_RESET, PHYSICS_REBUILD]
    );
    run_until(&mut original, WALL_TICK + 10);
    assert_eq!(shown(&original), (vec![Tick(WALL_TICK)], 1));
    let after_wall = original.world().snapshot().expect("snapshot");
    let after_wall_hash = original.world().state_hash().expect("hash");
    run_until(&mut original, TICKS);
    assert_eq!(shown(&original), (vec![Tick(WALL_TICK), Tick(BOT_TICK)], 1));
    let at_end = original.world().snapshot().expect("snapshot");
    let at_end_hash = original.world().state_hash().expect("hash");

    // Back to the earlier snapshot: the shot at the bot is of another timeline now, and the
    // hook leaves the simulated state as restored (`App::restore` checks it too).
    original.restore(&after_wall).expect("restore");
    assert_eq!(shown(&original), (Vec::new(), 0));
    assert_eq!(
        original.world().state_hash().expect("hash"),
        after_wall_hash
    );
    // The same simulation goes on; the shot at the bot shows again, counted from 0.
    run_until(&mut original, TICKS);
    assert_eq!(shown(&original), (vec![Tick(BOT_TICK)], 0));
    let number = original
        .world()
        .resource::<ShotEffectsState>()
        .shots()
        .next()
        .map(|record| record.number);
    assert_eq!(number, Some(0));
    assert_eq!(original.world().state_hash().expect("hash"), at_end_hash);

    // On to the later snapshot from an app that has shot only at the wall: its shot does not
    // show in a timeline it is not part of.
    let mut behind = app(dir.path());
    run_until(&mut behind, WALL_TICK + 10);
    assert_eq!(shown(&behind), (vec![Tick(WALL_TICK)], 1));
    behind.restore(&at_end).expect("restore");
    assert_eq!(shown(&behind), (Vec::new(), 0));
    assert_eq!(behind.world().state_hash().expect("hash"), at_end_hash);
}
