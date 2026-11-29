//! Sessions on the training map (ADR-0170..0172), driven by the engine's input wiring: a
//! passive player killed at the bot's reaction time, what each peek shows of the bot, and a
//! whole standard session against a scripted player that aims at the bot's head and fires after
//! its own reaction, with every outcome, the same hashes in two runs, after a restore in the
//! middle and on every platform.

use std::sync::{Arc, Mutex};

use angle_trainer::{
    BotRound, BotShot, GAME, Health, Kill, Peek, PeekMotion, RoundEnded, RoundOutcome,
    RoundStarted, SessionEnded, SessionPhase, SessionState, WeaponState, bot_eye, clear_line,
    player_eye,
};
use ferro_app::{App, EngineInput, EngineOptions};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, Hash64, StableHasher, Tick};
use ferro_ecs::{Entity, Snapshot, World};
use ferro_input::{InputFrame, InputSource, LookSettings, Press, ViewAngles};
use serde_json::json;

/// The map.
const MAP: &str = "scenes/trainer_map.ron";

/// Hash of the per-tick hashes of the whole session of [`the_whole_standard_session`] (7457
/// ticks); Windows and Linux must agree. It changes with the map, the standard session, the
/// medium preset, the player's prefab or the trainer's systems: run the test on both systems,
/// then update both constants.
const SESSION_CHAIN: &str = "760fae99e39a93eb";

/// State hash at the end of that session; Windows and Linux must agree.
const SESSION_HASH: &str = "9f4c35997039ed38";

/// The frame of the next tick, set by the test before every tick: a source fed from outside,
/// like the scenario runner's (ADR-0162).
#[derive(Clone, Default)]
struct Fed(Arc<Mutex<Option<InputFrame>>>);

impl Fed {
    fn set(&self, frame: InputFrame) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(frame);
        }
    }
}

impl InputSource for Fed {
    fn frame(&mut self, tick: Tick) -> InputFrame {
        self.0
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .filter(|frame| frame.tick == tick)
            .unwrap_or_else(|| InputFrame::empty(tick))
    }
}

/// The map with the standard session and its input fed by `fed`.
fn map(fed: &Fed) -> App {
    let options = EngineOptions {
        input: EngineInput::Custom {
            source: Box::new(fed.clone()),
            look: LookSettings::default(),
        },
        ..EngineOptions::default()
    };
    GAME.scene_app_with(
        &GAME.content_root(),
        &AssetPath::parse(MAP).expect("a valid path"),
        None,
        options,
    )
    .unwrap_or_else(|error| panic!("{error}"))
    .app
}

fn entity(world: &World, name: &str) -> Entity {
    world
        .find_by_name(name)
        .unwrap_or_else(|| panic!("no entity called {name}"))
}

/// Changes fields of the session's difficulty before the first tick.
fn tune(app: &mut App, fields: &[(&str, serde_json::Value)]) {
    let world = app.world_mut();
    let difficulty = entity(world, "session/difficulty");
    for (field, value) in fields {
        world
            .set_field(difficulty, &format!("Difficulty.{field}"), value.clone())
            .unwrap_or_else(|error| panic!("{field}: {error}"));
    }
}

/// Weights that always draw `peek`.
fn only(peek: Peek) -> serde_json::Value {
    let weight = |p: Peek| u32::from(p == peek);
    json!({
        "wide": weight(Peek::Wide),
        "jiggle": weight(Peek::Jiggle),
        "shoulder": weight(Peek::Shoulder),
        "hold": weight(Peek::Hold),
    })
}

/// The yaw and pitch in degrees that look from `eye` at `target` (`ViewAngles` conventions),
/// with `libm` in `f64`: the mouse counts that reach them enter the simulated state.
fn angles_to(eye: Vec3, target: Vec3) -> (f32, f32) {
    let d = target - eye;
    let (dx, dy, dz) = (f64::from(d.x), f64::from(d.y), f64::from(d.z));
    let yaw = libm::atan2(-dx, -dz).to_degrees();
    let pitch = libm::atan2(dy, libm::sqrt(dx * dx + dz * dz)).to_degrees();
    (yaw as f32, pitch as f32)
}

/// A scripted player: it looks at the bot's head whenever it sees it (the bot's own line of
/// sight is the same segment) and fires every tick once the bot has been in sight for its
/// reaction, which changes with the round: 60 ticks, 20 ticks, or never in every third round.
/// It reads only simulated state, so it plays the same after a restore.
fn aim_and_fire(world: &World) -> InputFrame {
    let tick = world.resource::<ferro_core::SimTime>().tick;
    let mut frame = InputFrame::empty(tick);
    let (player, bot) = (entity(world, "player"), entity(world, "bot_1"));
    let state = world
        .get::<SessionState>(entity(world, "session"))
        .map(|state| state.clone());
    let round = world.get::<BotRound>(bot).map(|round| round.clone());
    let (Some(state), Some(round)) = (state, round) else {
        return frame;
    };
    let alive = |e: Entity| world.get::<Health>(e).is_some_and(|h| h.is_alive());
    if state.phase != SessionPhase::Live || !alive(bot) || !alive(player) {
        return frame;
    }
    let (Some(eye), Some(head)) = (player_eye(world, player), bot_eye(world, bot)) else {
        return frame;
    };
    if !clear_line(world, eye, head) {
        return frame;
    }
    let view = *world.get::<ViewAngles>(player).expect("a view");
    let (yaw, pitch) = angles_to(eye, head);
    let per_count = f64::from(LookSettings::default().sensitivity.degrees_per_count());
    // The shortest turn, in (-180, 180].
    let turn = libm::fmod(f64::from(yaw) - f64::from(view.yaw) + 540.0, 360.0) - 180.0;
    let counts = [
        (-turn / per_count) as f32,
        ((f64::from(view.pitch) - f64::from(pitch)) / per_count) as f32,
    ];
    frame.mouse = counts;
    let reaction = match state.round % 3 {
        0 => None,
        1 => Some(60),
        _ => Some(20),
    };
    let reacted = reaction.is_some_and(|reaction| {
        round
            .seen_since
            .is_some_and(|since| tick.0 >= since.0 + reaction)
    });
    if reacted {
        frame.presses.push(Press {
            at: 0.5,
            mouse: counts,
            ..Press::new("Fire")
        });
    }
    frame
}

/// Runs `ticks` ticks with the scripted player; returns the state hash after each.
fn play(app: &mut App, fed: &Fed, ticks: u64) -> Vec<Hash64> {
    (0..ticks)
        .map(|_| {
            fed.set(aim_and_fire(app.world()));
            app.tick();
            app.world().state_hash().expect("hash")
        })
        .collect()
}

fn chain(hashes: &[Hash64]) -> Hash64 {
    let mut hasher = StableHasher::new();
    for hash in hashes {
        hasher.write(hash.to_string().as_bytes());
    }
    hasher.finish()
}

#[test]
fn a_passive_player_dies_at_the_bots_reaction_time() {
    let fed = Fed::default();
    let mut app = map(&fed);
    tune(
        &mut app,
        &[
            ("peek_weights", only(Peek::Hold)),
            ("reaction_ms", json!([250, 250])),
            ("accuracy", json!(1.0)),
            ("damage", json!(100)),
        ],
    );
    let (bot, player) = (entity(app.world(), "bot_1"), entity(app.world(), "player"));
    let mut seen = None;
    for _ in 0..2000 {
        app.tick();
        let world = app.world();
        if let Some(since) = world
            .get::<BotRound>(bot)
            .and_then(|round| round.seen_since)
        {
            seen = Some(since);
        }
        let Some(kill) = world.events::<Kill>().first().cloned() else {
            continue;
        };
        let since = seen.expect("the bot saw the player");
        assert_eq!((kill.by, kill.target, kill.part), (bot, player, None));
        assert_eq!(kill.tick.0, since.0 + 32, "250 ms are 32 ticks at 128 Hz");
        let shots = world.events::<BotShot>().to_vec();
        assert_eq!(shots.len(), 1);
        assert!(shots[0].hit);
        let ended = world.events::<RoundEnded>().to_vec();
        assert_eq!(ended.len(), 1, "the round ends in the tick of the death");
        assert_eq!(ended[0].outcome, RoundOutcome::Death);
        assert_eq!(
            world.get::<Health>(player).expect("health").current,
            Some(0)
        );
        return;
    }
    panic!("the passive player was never killed");
}

#[test]
fn each_peek_shows_what_it_should_of_the_bot() {
    for peek in Peek::ALL {
        let fed = Fed::default();
        let mut app = map(&fed);
        // A jiggle at 4.5 m/s shows the head for about 18 ticks, less than a reaction of
        // 300 ms (39 ticks); a wide peek that stays out half a second shows it for longer.
        tune(
            &mut app,
            &[
                ("peek_weights", only(peek)),
                ("accuracy", json!(0.0)),
                ("reaction_ms", json!([300, 300])),
                ("peek_speed", json!(4.5)),
                ("peek_pause_ms", json!([500, 500])),
            ],
        );
        let bot = entity(app.world(), "bot_1");
        let (mut farthest, mut distance, mut seen, mut shots) = (0.0_f32, None, false, 0);
        loop {
            app.tick();
            let world = app.world();
            if let Some(round) = world.get::<BotRound>(bot).filter(|round| round.active) {
                distance = Some(round.distance);
                seen |= round.seen_since.is_some();
            }
            if let Some(motion) = world.get::<PeekMotion>(bot) {
                farthest = farthest.max(motion.offset);
            }
            shots += world.events::<BotShot>().len();
            if let Some(ended) = world.events::<RoundEnded>().first() {
                assert_eq!(
                    ended.outcome,
                    RoundOutcome::Timeout,
                    "{peek:?}: it never hits"
                );
                break;
            }
        }
        assert_eq!(
            Some(farthest),
            distance,
            "{peek:?} goes out to its distance"
        );
        let (sees, fires) = match peek {
            Peek::Shoulder => (false, false),
            Peek::Jiggle => (true, false),
            Peek::Wide | Peek::Hold => (true, true),
        };
        assert_eq!(seen, sees, "{peek:?}: the head shows");
        assert_eq!(
            shots > 0,
            fires,
            "{peek:?}: in sight long enough to react ({shots} shots)"
        );
    }
}

/// Plays the standard session to its end with the scripted player; returns the hashes, the
/// events of its rounds and its summary.
fn whole_session() -> (Vec<Hash64>, Vec<(RoundStarted, RoundEnded)>, SessionEnded) {
    let fed = Fed::default();
    let mut app = map(&fed);
    let mut hashes = Vec::new();
    let mut started = Vec::new();
    let mut rounds = Vec::new();
    for _ in 0..20_000 {
        hashes.extend(play(&mut app, &fed, 1));
        let world = app.world();
        started.extend(world.events::<RoundStarted>().iter().cloned());
        for ended in world.events::<RoundEnded>().iter() {
            let start = started.pop().expect("a round started");
            rounds.push((start, ended.clone()));
        }
        if let Some(summary) = world.events::<SessionEnded>().first() {
            return (hashes, rounds, summary.clone());
        }
    }
    panic!("the session never ended");
}

#[test]
fn the_whole_standard_session() {
    let (hashes, rounds, summary) = whole_session();
    let outcomes: Vec<RoundOutcome> = rounds.iter().map(|(_, ended)| ended.outcome).collect();
    eprintln!(
        "the standard session: {} ticks, rounds {:?}",
        hashes.len(),
        rounds
            .iter()
            .map(|(start, end)| (start.peek, start.reaction_ms, end.outcome, end.ticks))
            .collect::<Vec<_>>()
    );
    assert_eq!(rounds.len(), 10);
    assert_eq!(
        (summary.rounds, summary.ticks),
        (10, hashes.len() as u64),
        "the summary"
    );
    let count = |outcome| outcomes.iter().filter(|o| **o == outcome).count() as u32;
    assert_eq!(
        (summary.kills, summary.deaths, summary.timeouts),
        (
            count(RoundOutcome::Kill),
            count(RoundOutcome::Death),
            count(RoundOutcome::Timeout)
        )
    );
    for outcome in [
        RoundOutcome::Kill,
        RoundOutcome::Death,
        RoundOutcome::Timeout,
    ] {
        assert!(outcomes.contains(&outcome), "{outcome:?} in {outcomes:?}");
    }
    // Every pass of five rounds plays every angle once.
    for pass in rounds.chunks(5) {
        let mut angles: Vec<Entity> = pass.iter().map(|(start, _)| start.angle).collect();
        angles.sort();
        angles.dedup();
        assert_eq!(angles.len(), 5, "{pass:?}");
    }
    // Twice the same, and the same on every platform.
    let (again, _, _) = whole_session();
    assert_eq!(again, hashes);
    let last = *hashes.last().expect("hashes");
    let chained = chain(&hashes);
    eprintln!("the standard session: final hash {last}, chain {chained}");
    assert_eq!(last.to_string(), SESSION_HASH);
    assert_eq!(chained.to_string(), SESSION_CHAIN);
}

#[test]
fn a_session_restored_in_the_middle_of_a_round_continues_the_same() {
    let fed = Fed::default();
    let mut original = map(&fed);
    // In the middle of the third round or so.
    play(&mut original, &fed, 1000);
    let state = original
        .world()
        .get::<SessionState>(entity(original.world(), "session"))
        .expect("a session")
        .clone();
    eprintln!(
        "snapshot at tick 999: {:?} round {}",
        state.phase, state.round
    );
    let text = original
        .world()
        .snapshot()
        .expect("snapshot")
        .to_pretty_json();
    let snapshot = Snapshot::from_json(&text).expect("the file reads back");
    let refed = Fed::default();
    let mut restored = map(&refed);
    restored.restore(&snapshot).expect("restore");
    let expected = play(&mut original, &fed, 1500);
    let continued = play(&mut restored, &refed, 1500);
    if let Some(index) = expected.iter().zip(&continued).position(|(a, b)| a != b) {
        panic!("restored at tick 999, it diverges at tick {}", 1000 + index);
    }
    let weapon = entity(restored.world(), "player/weapon");
    assert!(restored.world().get::<WeaponState>(weapon).is_some());
}

/// The scenario of design §9, adapted to the trainer's names: the scene with a player is the
/// course of the FPS controller, where `bot_1` stands 10 m away. Its expectations are written
/// as in the design.
const DESIGN_EXAMPLE: &str = r#"Scenario(
    scene: "scenes/fps_course.ron",
    seed: 7,
    input: Script([
        (tick: 0,  look_at: "bot_1/head"),
        (tick: 10, action: Fire),
    ]),
    run_ticks: 60,
    expect: [
        At(tick: 12, entity: "bot_1", check: "Health.current == 0"),
        Event(kind: "Kill", by: "player", within_ticks: (10, 14)),
        NoErrors,
    ],
    shots: [12],
)
"#;

/// The frame of `tick` for the design's script, from the state after the previous tick: at
/// tick 0 the view turns to the head of `bot_1` (the runner's `look_at`, ADR-0162), at tick 10
/// a press of `Fire`.
fn design_script(world: &World, tick: u64) -> InputFrame {
    let mut frame = InputFrame::empty(Tick(tick));
    if tick == 0 {
        let eye = world
            .get::<ferro_core::Transform>(entity(world, "player/eye"))
            .expect("the eye")
            .translation;
        let head = world
            .get::<ferro_core::Transform>(entity(world, "bot_1/head"))
            .expect("the head")
            .translation;
        let view = *world
            .get::<ViewAngles>(entity(world, "player"))
            .expect("a view");
        let (yaw, pitch) = angles_to(eye, head);
        let per_count = f64::from(LookSettings::default().sensitivity.degrees_per_count());
        let turn = libm::fmod(f64::from(yaw) - f64::from(view.yaw) + 540.0, 360.0) - 180.0;
        frame.mouse = [
            (-turn / per_count) as f32,
            ((f64::from(view.pitch) - f64::from(pitch)) / per_count) as f32,
        ];
    }
    if tick == 10 {
        frame.presses.push(Press::new("Fire"));
    }
    frame
}

#[test]
fn the_design_example_kills_the_bot_with_a_headshot() {
    use ferro_testkit::scenario::{EventRecord, RunRecord, Scenario, evaluate};

    let scenario = Scenario::parse(DESIGN_EXAMPLE, "scenarios/bot_dies_to_headshot.ron")
        .unwrap_or_else(|problem| panic!("{problem}"));
    let fed = Fed::default();
    let options = EngineOptions {
        input: EngineInput::Custom {
            source: Box::new(fed.clone()),
            look: LookSettings::default(),
        },
        ..EngineOptions::default()
    };
    let mut app = GAME
        .scene_app_with(
            &GAME.content_root(),
            &scenario.scene,
            Some(scenario.seed),
            options,
        )
        .unwrap_or_else(|error| panic!("{error}"))
        .app;
    let snapshot_ticks = scenario.snapshot_ticks();
    let mut record = RunRecord::default();
    for tick in 0..scenario.run_ticks {
        fed.set(design_script(app.world(), tick));
        app.tick();
        let world = app.world();
        for line in ferro_app::event_lines(world, Tick(tick)).expect("event lines") {
            let value = serde_json::to_value(&line).expect("a line");
            let event: EventRecord = serde_json::from_value(value).expect("an event record");
            record.events.push(event);
        }
        if snapshot_ticks.contains(&tick) {
            let snapshot = world.snapshot().expect("snapshot");
            record.snapshots.push(ferro_testkit::scenario::Snapshot {
                tick,
                entities: snapshot
                    .entities
                    .into_iter()
                    .filter_map(|e| {
                        let components = e.components.into_iter().collect();
                        e.name
                            .map(|name| (name, serde_json::Value::Object(components)))
                    })
                    .collect(),
            });
        }
    }
    let report = evaluate(&scenario, &record);
    report.assert_passed();
    let kills: Vec<&EventRecord> = record.events.iter().filter(|e| e.kind == "Kill").collect();
    assert_eq!(kills.len(), 1);
    assert_eq!(
        (
            kills[0].tick,
            kills[0].entity.as_deref(),
            kills[0].by.as_deref()
        ),
        (10, Some("bot_1"), Some("player"))
    );
}
