//! The trainer played in the window session (without a window) and recorded as `ferro record`
//! records it replays identically headless (ADR-0051, ADR-0112, M9): a scripted hand plays the
//! first two rounds of the standard session on the training map, with frames of uneven length
//! and inputs between ticks, strafing, flicking to the bot's head and clicking, reloading and
//! jumping; the recording replays with the same state hash at every tick and the same
//! `events.jsonl`. `recordings/window_session.input.ron` is that recording, which the scenario
//! `scenarios/window_session.ron` replays with the scenario runner.
//!
//! After a change to the trainer's simulation, the map or the standard session, write the
//! recording again with `FERRO_RECORDING_BLESS=1 cargo test -p angle_trainer --test
//! window_session`, then update the ticks of the scenario and its pinned hash
//! (`tests/scenarios.rs`), on Windows and Linux.

mod aim;

use std::fs;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::time::Duration;

use angle_trainer::{Fallen, GAME, Health, SessionPhase, SessionState, SessionStats};
use ferro_app::session::{PlayerSettings, Session, SessionInput, SessionOptions};
use ferro_app::{
    EngineInput, EngineOptions, EventLine, Replay, RunOptions, TickHash, run_headless,
};
use ferro_core::AssetPath;
use ferro_ecs::World;
use ferro_input::{Key, LookSettings, MouseButton, RawInput};

/// The scene.
const SCENE: &str = "scenes/trainer_map.ron";

/// The committed recording, as a content path.
const RECORDING: &str = "recordings/window_session.input.ron";

/// Ticks of the session: the first two rounds of the standard session and a little after.
const TICKS: u64 = 760;

/// Frames of the flick to the head, then frames without motion before the click.
const FLICK_FRAMES: u32 = 4;
const SETTLE_FRAMES: u32 = 3;

/// What the hand is doing in a round.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Aim {
    /// Waiting for the bot's head to show.
    Watch,
    /// Turning towards the head: `counts` more per frame for `left` frames.
    Flick { left: u32, counts: [f32; 2] },
    /// Letting the last motion reach the ticks.
    Settle { left: u32 },
    /// Clicked; releases the button the next frame, then clicks `again` more times two frames
    /// apart (within the rifle's fire interval: the trigger drops them).
    Clicked { again: u32, wait: u32 },
    /// Done with the round.
    Done,
}

/// The scripted hand on the keyboard and the mouse: what it does before each frame, from what
/// the screen shows (the state at the end of the last tick).
struct Hand {
    look: LookSettings,
    round: u32,
    round_frame: u64,
    aim: Aim,
    reloaded: bool,
}

impl Hand {
    fn new(look: LookSettings) -> Self {
        Self {
            look,
            round: 0,
            round_frame: 0,
            aim: Aim::Done,
            reloaded: false,
        }
    }

    /// The inputs before the frame that ends at `now`, stamped a little before it.
    fn inputs(&mut self, world: &World, now: Duration) -> Vec<(Duration, RawInput)> {
        let at = |micros: u64| now - Duration::from_micros(micros);
        let mut inputs = Vec::new();
        let Some((state, stats)) = session(world) else {
            return inputs;
        };
        if state.phase == SessionPhase::Live && state.round != self.round {
            self.round = state.round;
            self.round_frame = 0;
            self.aim = Aim::Watch;
        }
        if self.round == 0 {
            return inputs;
        }
        self.round_frame += 1;
        // Strafe right at the start of the round, then counter-strafe.
        match self.round_frame {
            10 => inputs.push((at(900), RawInput::key_down(Key::KeyD))),
            40 => {
                inputs.push((at(900), RawInput::key_up(Key::KeyD)));
                inputs.push((at(850), RawInput::key_down(Key::KeyA)));
            }
            46 => inputs.push((at(900), RawInput::key_up(Key::KeyA))),
            _ => {}
        }
        let bot = world.find_by_name("bot_1").expect("the bot");
        self.aim = match self.aim {
            Aim::Watch
                if state.phase == SessionPhase::Live && stats.current.visible_at.is_some() =>
            {
                let [x, y] = aim::counts_to_head(world, &self.look);
                let per_frame = [x / FLICK_FRAMES as f32, y / FLICK_FRAMES as f32];
                inputs.push((at(700), RawInput::motion(per_frame[0], per_frame[1])));
                Aim::Flick {
                    left: FLICK_FRAMES - 1,
                    counts: per_frame,
                }
            }
            Aim::Flick { left: 0, .. } => Aim::Settle {
                left: SETTLE_FRAMES,
            },
            Aim::Flick { left, counts } => {
                inputs.push((at(700), RawInput::motion(counts[0], counts[1])));
                Aim::Flick {
                    left: left - 1,
                    counts,
                }
            }
            Aim::Settle { left } if left > 0 => Aim::Settle { left: left - 1 },
            Aim::Settle { .. } => {
                // The last correction and the click in the same tick: the shot takes the aim at
                // the click, with the correction before it (ADR-0009).
                let [x, y] = aim::counts_to_head(world, &self.look);
                inputs.push((at(300), RawInput::motion(x, y)));
                inputs.push((at(200), RawInput::mouse_down(MouseButton::Left)));
                Aim::Clicked {
                    again: self.round.saturating_sub(1),
                    wait: 1,
                }
            }
            Aim::Clicked { again, wait: 1 } => {
                inputs.push((at(600), RawInput::mouse_up(MouseButton::Left)));
                Aim::Clicked { again, wait: 0 }
            }
            Aim::Clicked { again: 0, .. } => Aim::Done,
            Aim::Clicked { again, .. } => {
                inputs.push((at(200), RawInput::mouse_down(MouseButton::Left)));
                Aim::Clicked {
                    again: again - 1,
                    wait: 1,
                }
            }
            other => other,
        };
        // After the first kill: reload, then jump.
        let bot_dead = world.get::<Health>(bot).is_some_and(|h| !h.is_alive());
        if bot_dead && self.round == 1 && !self.reloaded {
            self.reloaded = true;
            inputs.push((at(500), RawInput::key_down(Key::KeyR)));
            inputs.push((at(400), RawInput::key_up(Key::KeyR)));
            inputs.push((at(300), RawInput::key_down(Key::Space)));
            inputs.push((at(100), RawInput::key_up(Key::Space)));
        }
        inputs
    }
}

/// The session's state and statistics.
fn session(world: &World) -> Option<(SessionState, SessionStats)> {
    let entity = world.find_by_name("session")?;
    let state = world.get::<SessionState>(entity)?.clone();
    let stats = world.get::<SessionStats>(entity)?.clone();
    Some((state, stats))
}

/// Plays the session with the hand, recording it into `recording` and its run files (a hash
/// per tick) into `out`.
fn play(recording: &Path, out: &Path) -> Session {
    let root = GAME.content_root();
    let settings = PlayerSettings::for_game(&GAME, &root).expect("the trainer's settings");
    let look = settings.look();
    let mut session = Session::start(
        GAME,
        root,
        SessionOptions {
            settings,
            record: Some(recording.to_path_buf()),
            out_dir: Some(out.to_path_buf()),
            hash_every: NonZeroU64::new(1),
            ticks: Some(TICKS),
            command: vec!["ferro".into(), "record".into(), SCENE.into()],
            ..SessionOptions::new(AssetPath::parse(SCENE).expect("a path"))
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let mut hand = Hand::new(look);
    // Frames of 4.1 to 4.9 ms (about 220 fps), never on a tick boundary.
    let mut now = Duration::from_millis(3);
    session.advance(now).expect("advance");
    let mut frame = 0_u64;
    while !session.should_quit() {
        frame += 1;
        now += Duration::from_micros(4_100 + 200 * (frame % 5));
        for (at, input) in hand.inputs(session.world(), now) {
            session.input(at, SessionInput::Raw(input));
        }
        session.advance(now).expect("advance");
        assert!(frame < 10_000, "the session never ended");
    }
    session
}

fn hashes(dir: &Path) -> Vec<TickHash> {
    fs::read_to_string(dir.join("hashes.jsonl"))
        .expect("hashes.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a hash line"))
        .collect()
}

fn events(dir: &Path) -> Vec<EventLine> {
    fs::read_to_string(dir.join("events.jsonl"))
        .expect("events.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event line"))
        .collect()
}

/// The file `path` of the trainer's content folder.
fn content_file(path: &str) -> PathBuf {
    GAME.content_root().path().join(path)
}

#[test]
fn a_session_played_in_the_window_session_replays_headless_tick_by_tick() {
    let dir = tempfile::tempdir().expect("folder");
    let recording = dir.path().join("window_session.input.ron");
    let live = dir.path().join("live");
    let session = play(&recording, &live);
    let world = session.world();
    let bot = world.find_by_name("bot_1").expect("the bot");
    let report = session.finish().expect("finish");
    assert_eq!(report.run.completed_ticks, TICKS);
    let saved = report.recording.expect("recorded");
    assert_eq!((saved.ticks, saved.stopped), (TICKS, None));

    // What the hand did: two kills with headshots, a reload, a strafe and a jump.
    let lines = events(&live);
    let kills: Vec<u64> = lines
        .iter()
        .filter(|line| line.kind == "Kill" && line.by.as_deref() == Some("player"))
        .map(|line| line.tick.0)
        .collect();
    assert_eq!(kills.len(), 2, "a kill in each round: {kills:?}");
    let reloads = lines
        .iter()
        .filter(|line| line.kind == "ReloadStarted")
        .count();
    assert_eq!(reloads, 1);
    let shots = lines
        .iter()
        .filter(|line| line.kind == "Shot" && line.by.as_deref() == Some("player"))
        .count();
    assert_eq!(
        shots, 2,
        "the second click of round 2 falls in the fire interval"
    );
    eprintln!("kills at ticks {kills:?}");

    // The replay of the recording, as `ferro replay` runs it.
    let text = fs::read_to_string(&recording).expect("the recording");
    let replay = Replay::parse(text.clone(), "window_session.input.ron").expect("valid");
    let scene = AssetPath::parse(SCENE).expect("a path");
    let mut app = GAME
        .scene_app_with(
            &GAME.content_root(),
            &scene,
            None,
            EngineOptions {
                input: EngineInput::Replay(replay),
                ..EngineOptions::default()
            },
        )
        .unwrap_or_else(|error| panic!("{error}"))
        .app;
    let replayed_dir = dir.path().join("replay");
    let replayed = run_headless(
        &mut app,
        &RunOptions {
            ticks: TICKS,
            hash_every: NonZeroU64::new(1),
            out_dir: Some(replayed_dir.clone()),
            ..RunOptions::default()
        },
    )
    .expect("replay");
    let live_hashes = hashes(&live);
    assert_eq!(live_hashes.len() as u64, TICKS);
    if let Some(at) = live_hashes
        .iter()
        .zip(hashes(&replayed_dir))
        .position(|(live, replayed)| *live != replayed)
    {
        panic!("the replay differs from the session from tick {at}");
    }
    assert_eq!(replayed.final_hash, report.run.final_hash);
    assert_eq!(
        lines,
        events(&replayed_dir),
        "the same events, line by line"
    );
    // The bot of round 2 lies dead at the end, without its hitboxes.
    let fallen = app.world().get::<Fallen>(bot).map(|fallen| fallen.tick.0);
    assert_eq!(fallen, kills.last().copied());

    // The committed recording is this one.
    let file = content_file(RECORDING);
    if std::env::var_os("FERRO_RECORDING_BLESS").is_some() {
        fs::write(&file, &text).expect("write the recording");
    }
    let committed = fs::read_to_string(&file).unwrap_or_default();
    assert!(
        committed == text,
        "{RECORDING} is not the session of this test: write it again with \
         FERRO_RECORDING_BLESS=1 (see the module documentation)"
    );
}
