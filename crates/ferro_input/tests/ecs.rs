//! `ferro_input` in a world driven by hand through the tick protocol of ADR-0013 (ADR-0052):
//! scripted input turning the view tick by tick, a live session with sub-tick events recorded
//! and replayed in a fresh world with identical frames, aims and state hashes (the M6 definition
//! of done at ECS level), the end of a replay, a snapshot taken mid-run that continues
//! identically, a recording that stops where its replay would part from the session, and a
//! faulty bot whose session still snapshots, records and replays identically.

use std::path::Path;

use ferro_core::{Hash64, SimTime, StableHasher, Tick, TickRate, WorldRng};
use ferro_ecs::{Entity, Name, Snapshot, World};
use ferro_input::{
    ActiveSource, Aim, Bindings, GamepadAxis, InputAccumulator, InputControlled, InputFrame,
    InputRecording, InputSetupError, InputSource, Key, LookSettings, MouseButton, MoveIntent,
    Press, RawEvent, RawInput, RecordingError, ScriptedInput, Sensitivity, Shown, TickStartView,
    ViewAngles, finish_recording, fire_aims, install_custom, install_live, install_replay,
    move_intent, shown_view, start_recording,
};

/// The simulation phases of a tick in order (ADR-0013); `Commands` is the protocol step that
/// applies the command buffer and `Extract` never runs headless.
const PHASES: [&str; 5] = ["Input", "PreUpdate", "Gameplay", "Physics", "PostUpdate"];

/// Ticks of the live session (5 s at 128 Hz).
const LIVE_TICKS: u64 = 640;

/// The live session is snapshotted after this tick, in the middle of mouse motion and a held
/// walk.
const SNAPSHOT_AFTER: u64 = 255;

fn data(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn bindings() -> Bindings {
    Bindings::load(&data("bindings.ron")).expect("the sample bindings are valid")
}

/// Valorant 0.4: 0.028° per count.
fn look() -> LookSettings {
    LookSettings::new(Sensitivity::from_degrees_per_count(0.028).expect("valid"))
}

/// What the game's `Gameplay` systems read in one tick: the aim of every shot and the movement.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    tick: Tick,
    aims: Vec<Aim>,
    intent: MoveIntent,
}

/// A world with the systems of `ferro_input` and a gameplay probe, ticked like `App::tick`.
struct Sim {
    world: World,
    player: Entity,
    /// `World::event_seq` at the end of the last tick.
    events_mark: u64,
    seen: Vec<Seen>,
}

/// The registrations and resources `AppBuilder::build` and the game's setup provide.
fn setup(world: &mut World) {
    world.register_resource::<SimTime>().expect("register");
    world.register_resource::<WorldRng>().expect("register");
    world.insert_resource(SimTime::new(TickRate::DEFAULT));
    world.insert_resource(WorldRng::new(7));
    ferro_input::register(world).expect("register");
}

impl Sim {
    /// A fresh world with the player looking along yaw 90.
    fn new() -> Self {
        let mut world = World::new();
        setup(&mut world);
        let player = world
            .spawn((
                Name::new("player"),
                InputControlled {},
                ViewAngles::new(90.0, 0.0),
            ))
            .expect("spawn");
        Self {
            world,
            player,
            events_mark: 0,
            seen: Vec::new(),
        }
    }

    /// One tick (ADR-0013): the previous tick's events dropped, the systems of each phase in
    /// order (the input systems first, a gameplay probe in `Gameplay`), the command buffer,
    /// then `SimTime` advances. Returns the hash of the state at this tick.
    fn tick(&mut self) -> Hash64 {
        self.world.clear_events_before(self.events_mark);
        for phase in PHASES {
            for &(_, system_phase, system) in ferro_input::SYSTEMS {
                if system_phase == phase {
                    system(&mut self.world);
                }
            }
            if phase == "Gameplay" {
                self.observe();
            }
        }
        let report = self.world.apply_commands();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        self.world.resource_mut::<SimTime>().advance();
        self.events_mark = self.world.event_seq();
        self.world.state_hash().expect("hash")
    }

    /// What a weapon and a movement system would read.
    fn observe(&mut self) {
        let tick = self.world.resource::<InputFrame>().tick;
        let seen = Seen {
            tick,
            aims: fire_aims(&self.world, self.player),
            intent: move_intent(&self.world, self.player).expect("controlled"),
        };
        self.seen.push(seen);
    }

    fn view(&self) -> ViewAngles {
        *self.world.get::<ViewAngles>(self.player).expect("view")
    }

    fn tick_start(&self) -> ViewAngles {
        self.world
            .get::<TickStartView>(self.player)
            .expect("written by input_look")
            .angles()
    }

    fn frame(&self) -> InputFrame {
        self.world.resource::<InputFrame>().clone()
    }

    /// What the window loop does with the live accumulator between ticks.
    fn live(&mut self, act: impl FnOnce(&mut InputAccumulator)) {
        let mut source = self.world.resource_mut::<ActiveSource>();
        act(source.live_mut().expect("a live source"));
    }
}

/// Rebuilds a world from `snapshot` with the registrations of [`Sim::new`]. `ferro_ecs` gains
/// World restore in M2; this covers what these tests need: entities in slot order without free
/// slots, and no events (the input systems send none).
fn restore(snapshot: &Snapshot) -> Sim {
    assert!(
        snapshot.allocator.free.is_empty()
            && snapshot.allocator.slots == snapshot.entities.len() as u64,
        "this helper restores worlds that never despawned"
    );
    assert_eq!(
        snapshot.next_event_seq, 0,
        "the input systems send no events"
    );
    let mut world = World::new();
    setup(&mut world);
    let mut player = None;
    for saved in &snapshot.entities {
        let entity = world.spawn_empty();
        assert_eq!(entity, saved.id, "entities come back in slot order");
        if let Some(name) = &saved.name {
            world
                .insert(entity, Name::new(name.as_str()))
                .expect("a valid name");
            if name == "player" {
                player = Some(entity);
            }
        }
        for (component, value) in &saved.components {
            world
                .insert_json(entity, component, value.clone())
                .expect("a registered component");
        }
    }
    for (resource, value) in &snapshot.resources {
        world
            .insert_resource_json(resource, value.clone())
            .expect("a registered resource");
    }
    assert_eq!(
        world.snapshot().expect("snapshot"),
        *snapshot,
        "restored exactly"
    );
    Sim {
        world,
        player: player.expect("the player"),
        events_mark: 0,
        seen: Vec::new(),
    }
}

fn close(actual: ViewAngles, yaw: f32, pitch: f32) -> bool {
    (actual.yaw - yaw).abs() < 1e-3 && (actual.pitch - pitch).abs() < 1e-3
}

#[test]
fn a_scripted_recording_turns_the_view_tick_by_tick() {
    let script = ScriptedInput::new(TickRate::DEFAULT, look())
        .mouse(0, 1000.0, 0.0) // 28° to the right
        .mouse(1, 0.0, -500.0) // 14° up
        .mouse_at(2, 0.25, 250.0, 0.0)
        .fire(2, 0.5, 0.4) // the shot sees the first half of the tick's motion
        .mouse_at(2, 0.75, 250.0, 0.0)
        .mouse(4, 0.0, -100_000.0) // clamped at 89° up
        .mouse(5, -12_000.0, 0.0) // 336° to the left: wraps past 360
        .mouse(6, 0.0, 6000.0) // 168° down
        .length(8)
        .build(&bindings())
        .expect("valid script");
    let mut sim = Sim::new();
    install_replay(&mut sim.world, script).expect("same tick rate");

    // (yaw, pitch) after each tick, computed by hand from 0.028° per count.
    let expected = [
        (62.0, 0.0),
        (62.0, 14.0),
        (48.0, 14.0),
        (48.0, 14.0),
        (48.0, 89.0),
        (24.0, 89.0),
        (24.0, -79.0),
        (24.0, -79.0),
    ];
    let mut before = sim.view();
    for (tick, (yaw, pitch)) in expected.into_iter().enumerate() {
        sim.tick();
        let view = sim.view();
        assert!(close(view, yaw, pitch), "tick {tick}: {view:?}");
        assert_eq!(
            sim.tick_start(),
            before,
            "tick {tick} starts where the last ended"
        );
        assert_eq!(
            view,
            before.rotated(sim.frame().mouse_delta(), &look()),
            "tick {tick}: one rotation by the whole motion of the tick"
        );
        before = view;
    }
    let shot = &sim.seen[2];
    assert_eq!(shot.aims.len(), 1, "one shot at tick 2");
    let aim = shot.aims[0];
    assert!(close(aim.view(), 55.0, 14.0), "half of the motion: {aim:?}");
    assert_eq!(
        (aim.shown_tick, aim.alpha, aim.at),
        (Some(Tick(1)), 0.4, 0.5)
    );
    assert!(
        sim.seen
            .iter()
            .filter(|seen| seen.tick != Tick(2))
            .all(|seen| seen.aims.is_empty())
    );
}

#[test]
fn the_recording_header_decides_how_the_view_turns() {
    let header = LookSettings {
        invert_y: true,
        ..LookSettings::new(Sensitivity::cs2(1.0).expect("valid")) // 0.022° per count
    };
    let script = ScriptedInput::new(TickRate::DEFAULT, header)
        .mouse(0, 1000.0, -500.0)
        .build(&bindings())
        .expect("valid script");
    let mut sim = Sim::new();
    install_replay(&mut sim.world, script).expect("same tick rate");
    sim.tick();
    assert_eq!(*sim.world.resource::<LookSettings>(), header);
    assert!(
        close(sim.view(), 68.0, -11.0),
        "22° right, inverted: the mouse forward looks down: {:?}",
        sim.view()
    );
}

#[test]
fn past_the_end_of_a_replay_the_view_stops_turning() {
    let mut script = ScriptedInput::new(TickRate::DEFAULT, look())
        .press(0, "Walk")
        .axis(0, "MoveForward", 1.0);
    for tick in 0..10 {
        script = script.mouse(tick, 100.0, 10.0);
    }
    let recording = script.build(&bindings()).expect("valid script");
    assert_eq!(
        recording.ticks, 10,
        "the motion of the last tick ends the session"
    );
    let mut sim = Sim::new();
    install_replay(&mut sim.world, recording).expect("same tick rate");
    for _ in 0..10 {
        sim.tick();
    }
    let end = sim.view();
    assert!(close(end, 62.0, -2.8), "{end:?}");
    assert!(sim.world.resource::<ActiveSource>().is_finished(Tick(10)));
    for tick in 10..40 {
        sim.tick();
        let frame = sim.frame();
        assert_eq!(frame.tick, Tick(tick));
        assert_eq!(sim.view(), end, "tick {tick}: the view stops turning");
        assert_eq!(sim.tick_start(), end);
        assert!(frame.mouse == [0.0; 2] && frame.presses.is_empty());
        let intent = sim.seen.last().expect("seen").intent;
        assert!(
            intent.walk && intent.forward == 1.0,
            "tick {tick}: held keys and axes stay as the session left them"
        );
    }
}

#[test]
fn the_state_hash_fingerprints_the_input_of_each_tick() {
    let base = ScriptedInput::new(TickRate::DEFAULT, look()).length(8);
    let reload = base.clone().click(5, "Reload", 0.5, 1.0);
    let mut plain = Sim::new();
    let mut clicked = Sim::new();
    install_replay(&mut plain.world, base.build(&bindings()).expect("valid"))
        .expect("same tick rate");
    install_replay(
        &mut clicked.world,
        reload.build(&bindings()).expect("valid"),
    )
    .expect("same tick rate");
    for tick in 0..8 {
        let (a, b) = (plain.tick(), clicked.tick());
        assert_eq!(plain.view(), clicked.view());
        assert_eq!(a == b, tick != 5, "tick {tick}: only the click differs");
    }
}

/// When a click happens inside its tick.
const CLICK_AT: f32 = 0.45;

/// The player clicks in these ticks, at [`CLICK_AT`], then moves the mouse a little more.
fn clicks_in(tick: u64) -> bool {
    (40..=330).contains(&tick) && tick.is_multiple_of(25)
}

/// The raw events of `tick` in time order: mouse motion with values that are not round, keys,
/// the wheel, clicks, a focus loss and a gamepad stick. Plain arithmetic, no transcendental
/// functions, so every platform generates the same session.
fn session_events(tick: u64) -> Vec<RawEvent> {
    let mut events = Vec::new();
    if (20..=330).contains(&tick) {
        let dx = ((tick % 13) as f32 - 6.0) * 1.5;
        let dy = ((tick % 5) as f32 - 2.0) * 0.75;
        events.push(RawEvent::new(0.1, RawInput::motion(dx, dy)));
    }
    if clicks_in(tick) {
        events.extend([
            RawEvent::new(CLICK_AT, RawInput::mouse_down(MouseButton::Left)),
            RawEvent::new(0.5, RawInput::motion(0.5, -0.25)),
            RawEvent::new(0.8, RawInput::mouse_up(MouseButton::Left)),
        ]);
    }
    let stick = |value| RawInput::GamepadAxis {
        axis: GamepadAxis::RightStickX,
        value,
    };
    let event = match tick {
        3 => Some(RawEvent::new(0.2, RawInput::key_down(Key::KeyW))),
        100 => Some(RawEvent::new(0.3, RawInput::key_down(Key::Space))),
        101 => Some(RawEvent::new(0.1, RawInput::key_up(Key::Space))),
        150 => Some(RawEvent::new(0.6, RawInput::Wheel { notches: -1.0 })),
        200 => Some(RawEvent::new(0.0, RawInput::key_down(Key::ShiftLeft))),
        210 => Some(RawEvent::new(0.05, RawInput::key_down(Key::KeyA))),
        240 => Some(RawEvent::new(0.05, RawInput::key_up(Key::KeyA))),
        260 => Some(RawEvent::new(0.5, RawInput::key_up(Key::ShiftLeft))),
        320 => Some(RawEvent::new(0.0, RawInput::key_down(Key::ControlLeft))),
        330 => Some(RawEvent::new(0.9, RawInput::key_up(Key::ControlLeft))),
        350 => Some(RawEvent::new(0.5, RawInput::FocusLost)),
        400 => Some(RawEvent::new(0.2, stick(0.25))),
        420 => Some(RawEvent::new(0.2, stick(0.0))),
        _ => None,
    };
    events.extend(event);
    // Chronological, as the platform reports them (equal times keep their order).
    events.sort_by(|a, b| a.at.total_cmp(&b.at));
    events
}

/// The window loop presents a frame before most ticks; before every seventh none is drawn, so
/// a click then sees a frame one more tick behind (ADR-0050).
fn frame_drawn_before(tick: u64) -> bool {
    tick % 7 != 3
}

/// Everything a live session produced.
struct LiveRun {
    recording: InputRecording,
    frames: Vec<InputFrame>,
    hashes: Vec<Hash64>,
    seen: Vec<Seen>,
    /// The view on screen at every click: where the player aimed.
    drawn_at_clicks: Vec<(Tick, ViewAngles)>,
    /// The state after tick [`SNAPSHOT_AFTER`].
    snapshot: Snapshot,
}

/// A live session on the player's PC: between ticks the raw events of the next tick go into the
/// live accumulator with their sub-tick times, as the window loop will do, and the whole session
/// is recorded through the recorder resource.
fn live_run() -> LiveRun {
    let mut sim = Sim::new();
    install_live(&mut sim.world, bindings(), look());
    start_recording(&mut sim.world).expect("before tick 0");
    let mut frames = Vec::new();
    let mut hashes = Vec::new();
    let mut drawn_at_clicks = Vec::new();
    let mut snapshot = None;
    for tick in 0..LIVE_TICKS {
        if frame_drawn_before(tick) {
            let alpha = ((tick * 37) % 100) as f32 / 100.0;
            sim.live(|live| live.set_shown(Tick(tick), alpha));
        }
        let (before, after): (Vec<RawEvent>, Vec<RawEvent>) = session_events(tick)
            .into_iter()
            .partition(|event| event.at < CLICK_AT);
        sim.live(|live| live.push_all(before));
        if clicks_in(tick) {
            // The view on screen at the moment of the click: where the player aimed.
            let drawn = shown_view(&sim.world, sim.player).expect("the player has a view");
            drawn_at_clicks.push((Tick(tick), drawn));
        }
        sim.live(|live| live.push_all(after));
        hashes.push(sim.tick());
        frames.push(sim.frame());
        if tick == SNAPSHOT_AFTER {
            snapshot = Some(sim.world.snapshot().expect("snapshot"));
        }
    }
    let recording = finish_recording(&mut sim.world).expect("a valid recording");
    LiveRun {
        recording,
        frames,
        hashes,
        seen: sim.seen,
        drawn_at_clicks,
        snapshot: snapshot.expect("taken"),
    }
}

/// The recording as it travels from the player's PC: written to text and read back.
fn shipped(recording: &InputRecording) -> InputRecording {
    let text = recording.to_ron().expect("serialize");
    InputRecording::from_ron(&text, "recordings/session.input.ron").expect("valid recording")
}

#[test]
fn a_live_session_replays_identically_in_a_fresh_world() {
    let live = live_run();
    let recording = shipped(&live.recording);
    assert_eq!(recording, live.recording);
    assert_eq!(recording.ticks, LIVE_TICKS);
    assert!(
        recording
            .check(&bindings(), TickRate::DEFAULT, &look(), "session.input.ron")
            .is_empty()
    );
    assert!(
        recording.frames.len() < 400,
        "sparse: {} of {LIVE_TICKS} ticks stored",
        recording.frames.len()
    );

    let mut replay = Sim::new();
    install_replay(&mut replay.world, recording).expect("same tick rate");
    for tick in 0..LIVE_TICKS {
        let hash = replay.tick();
        let index = tick as usize;
        assert_eq!(replay.frame(), live.frames[index], "tick {tick}: frame");
        assert_eq!(hash, live.hashes[index], "tick {tick}: state hash");
    }
    assert_eq!(
        replay.seen, live.seen,
        "the game reads the same aims and movement"
    );

    // The shots leave where the crosshair was on screen at each click (ADR-0009).
    assert_eq!(live.drawn_at_clicks.len(), 12);
    for (tick, drawn) in &live.drawn_at_clicks {
        let seen = &live.seen[tick.0 as usize];
        assert_eq!(seen.aims.len(), 1, "tick {}", tick.0);
        assert_eq!(seen.aims[0].view(), *drawn, "tick {}", tick.0);
    }
    // What the session exercised.
    let behind: Vec<u64> = live
        .seen
        .iter()
        .flat_map(|seen| {
            let tick = seen.tick.0;
            seen.aims
                .iter()
                .map(move |aim| tick - aim.shown_tick.expect("after tick 0").0)
        })
        .collect();
    assert!(
        behind.contains(&1) && behind.contains(&2),
        "frames one and two ticks behind: {behind:?}"
    );
    let jumps: Vec<u64> = live
        .seen
        .iter()
        .filter(|seen| seen.intent.jump)
        .map(|seen| seen.tick.0)
        .collect();
    assert_eq!(jumps, [100, 150], "the space bar and a wheel notch");
    let intent = |tick: usize| live.seen[tick].intent;
    assert!(intent(255).walk && intent(255).forward == 1.0);
    assert!(intent(220).right == -1.0 && !intent(250).crouch && intent(325).crouch);
    assert!(intent(360).forward == 0.0, "the focus loss released W");
    assert_eq!(live.frames[410].axis2("LookStick").x, 0.25);
}

#[test]
fn a_snapshot_taken_mid_run_continues_identically() {
    let live = live_run();
    let mut resumed = restore(&live.snapshot);
    assert_eq!(
        resumed.world.resource::<SimTime>().tick,
        Tick(SNAPSHOT_AFTER + 1)
    );
    assert_eq!(resumed.frame(), live.frames[SNAPSHOT_AFTER as usize]);
    install_replay(&mut resumed.world, shipped(&live.recording)).expect("same tick rate");
    for tick in SNAPSHOT_AFTER + 1..LIVE_TICKS {
        let hash = resumed.tick();
        let index = tick as usize;
        assert_eq!(resumed.frame(), live.frames[index], "tick {tick}: frame");
        assert_eq!(hash, live.hashes[index], "tick {tick}: state hash");
    }
    let offset = (SNAPSHOT_AFTER + 1) as usize;
    assert_eq!(
        resumed.seen,
        live.seen[offset..],
        "the same aims and movement"
    );
}

/// XXH3 of every per-tick hash in order.
fn digest(hashes: &[Hash64]) -> Hash64 {
    let mut hasher = StableHasher::new();
    for hash in hashes {
        hasher.write(&hash.value().to_le_bytes());
    }
    hasher.finish()
}

/// XXH3 of the bits of every aim the game read, in tick order: tick, yaw, pitch, `forward` (the
/// one value computed with sine and cosine, through libm), `at`, `alpha` and the tick on screen.
/// The aims are not simulated state, so the state hashes do not cover them.
fn aims_digest(seen: &[Seen]) -> Hash64 {
    let mut hasher = StableHasher::new();
    for seen in seen {
        for aim in &seen.aims {
            hasher.write(&seen.tick.0.to_le_bytes());
            let forward = aim.forward;
            for value in [
                aim.yaw, aim.pitch, forward.x, forward.y, forward.z, aim.at, aim.alpha,
            ] {
                hasher.write(&value.to_bits().to_le_bytes());
            }
            let shown = aim.shown_tick.map_or(u64::MAX, |tick| tick.0);
            hasher.write(&shown.to_le_bytes());
        }
    }
    hasher.finish()
}

/// The hashes of the live session and the aims of its shots, the same on every platform:
/// computed on Windows (x86_64-pc-windows-msvc) and on Linux (x86_64-unknown-linux-gnu under
/// WSL), with and without default features, when this test was written. A different value means
/// that the simulated state or its format changed, or the aim computation (update the constants
/// after checking the new values on both platforms), or that something depends on the platform,
/// which breaks replays and shots across machines.
#[test]
fn the_session_hashes_are_the_same_on_every_platform() {
    const DIGEST: &str = "a4461844bce4d428";
    const FINAL: &str = "217eeb4ff5cbd5b6";
    const AIMS: &str = "07b9e99ad49169a0";
    let live = live_run();
    let last = live.hashes.last().expect("ticks").to_string();
    let digest = digest(&live.hashes).to_string();
    let shots: usize = live.seen.iter().map(|seen| seen.aims.len()).sum();
    assert_eq!(shots, 12, "every click is a shot");
    let aims = aims_digest(&live.seen).to_string();
    println!("session digest {digest}, final state hash {last}, aims digest {aims}");
    assert_eq!(
        (digest.as_str(), last.as_str(), aims.as_str()),
        (DIGEST, FINAL, AIMS),
        "digest of the per-tick hashes, final state hash and digest of the aims"
    );
}

/// A live session recorded with the raw events of [`live_run`] (no frames on screen) whose look
/// settings change at tick `change_at`: its state hashes and the error that ends the recording.
fn record_until_the_look_changes(change_at: u64, ticks: u64) -> (Vec<Hash64>, InputSetupError) {
    let mut sim = Sim::new();
    install_live(&mut sim.world, bindings(), look());
    start_recording(&mut sim.world).expect("before tick 0");
    let mut hashes = Vec::new();
    for tick in 0..ticks {
        if tick == change_at {
            // The settings menu applies the "Valorant 0.4" preset again.
            sim.world.insert_resource(valorant_04());
        }
        sim.live(|live| live.push_all(session_events(tick)));
        hashes.push(sim.tick());
    }
    let error = finish_recording(&mut sim.world).expect_err("the look settings changed");
    (hashes, error)
}

/// Valorant 0.4 as the preset computes it: 0.07 × 0.4 in `f64`, which is not 0.028 but turns
/// the view by the same `f32` degrees per count.
fn valorant_04() -> LookSettings {
    LookSettings::new(Sensitivity::valorant(0.4).expect("valid"))
}

#[test]
fn a_look_change_ends_the_recording_where_the_replay_would_part() {
    // The two settings turn the view alike, but they are different simulated state.
    assert!(valorant_04().rotates_like(&look()) && valorant_04() != look());
    let hash_with = |settings: LookSettings| {
        let mut world = World::new();
        setup(&mut world);
        world.insert_resource(settings);
        world.state_hash().expect("hash")
    };
    assert_ne!(hash_with(valorant_04()), hash_with(look()));

    const CHANGE_AT: u64 = 150;
    let (hashes, error) = record_until_the_look_changes(CHANGE_AT, CHANGE_AT + 10);
    assert!(
        error.to_string().starts_with(
            "the input recording stopped after 150 ticks: the look settings changed at tick 150"
        ),
        "{error}"
    );
    let (problem, recorded) = match error {
        InputSetupError::Recording { error, recorded } => (error, recorded),
        other => panic!("a recording problem: {other:?}"),
    };
    assert_eq!(
        problem,
        RecordingError::LookChanged {
            tick: Tick(CHANGE_AT)
        }
    );
    assert_eq!(recorded.ticks, CHANGE_AT, "every tick before the change");

    // The ticks kept replay the session with the same state hashes.
    let mut replay = Sim::new();
    install_replay(&mut replay.world, shipped(&recorded)).expect("same tick rate");
    for (tick, live_hash) in hashes.iter().enumerate().take(CHANGE_AT as usize) {
        assert_eq!(replay.tick(), *live_hash, "tick {tick}: state hash");
    }
}

/// A bot that walks, turns and shoots with values live input cannot produce: frames labeled
/// with the wrong tick, mouse motion that is not finite, axes and stick positions out of range,
/// presses out of order and screens that cannot have been shown.
struct SloppyBot;

impl InputSource for SloppyBot {
    fn frame(&mut self, tick: Tick) -> InputFrame {
        let n = tick.0;
        let mut frame = InputFrame::empty(Tick(n + 1000));
        frame.mouse = if n % 9 == 4 {
            [f32::NAN, 1.0]
        } else {
            [(n % 11) as f32 - 5.0, 0.5]
        };
        frame.held.insert("Walk".to_owned());
        frame.axes.insert("MoveForward".to_owned(), 3.0);
        let right = if n.is_multiple_of(2) {
            f32::INFINITY
        } else {
            -0.25
        };
        frame.axes.insert("MoveRight".to_owned(), right);
        frame.axes2.insert("LookStick".to_owned(), [2.0, -0.5]);
        if n % 10 == 7 {
            frame.presses = vec![
                Press {
                    at: 0.8,
                    mouse: [2.0, f32::NAN],
                    ticks_behind: 0,
                    alpha: 1.5,
                    ..Press::new("Fire")
                },
                Press {
                    at: 0.2,
                    mouse: [-1.0, 0.25],
                    ticks_behind: 99,
                    alpha: f32::NAN,
                    ..Press::new("Fire")
                },
            ];
            frame.released.insert("Fire".to_owned());
        }
        frame
    }
}

#[test]
fn a_faulty_bot_session_snapshots_records_and_replays_identically() {
    const TICKS: u64 = 60;
    const SNAPSHOT_AT: u64 = 29;
    let mut bot = Sim::new();
    install_custom(&mut bot.world, SloppyBot, look());
    bot.world.insert_resource(bindings()); // A recording needs the bindings.
    start_recording(&mut bot.world).expect("before tick 0");
    let mut hashes = Vec::new();
    let mut frames = Vec::new();
    let mut snapshot = None;
    for tick in 0..TICKS {
        hashes.push(bot.tick());
        frames.push(bot.frame());
        if tick == SNAPSHOT_AT {
            snapshot = Some(bot.world.snapshot().expect("snapshot"));
        }
    }
    let shot = &frames[7];
    assert_eq!((shot.tick, shot.axis("MoveForward")), (Tick(7), 1.0));
    let samples: Vec<(f32, [f32; 2], u32, f32)> = shot
        .presses
        .iter()
        .map(|press| (press.at, press.mouse, press.ticks_behind, press.alpha))
        .collect();
    assert_eq!(
        samples,
        [(0.8, [0.0; 2], 1, 1.0), (0.8, [-1.0, 0.25], 8, 1.0)],
        "presses in order, on a screen that existed"
    );
    assert_eq!(bot.seen[7].aims.len(), 2);
    let recording = finish_recording(&mut bot.world).expect("every frame was made valid");
    let recording = shipped(&recording);

    let mut replay = Sim::new();
    install_replay(&mut replay.world, recording).expect("same tick rate");
    for tick in 0..TICKS {
        let hash = replay.tick();
        let index = tick as usize;
        assert_eq!(replay.frame(), frames[index], "tick {tick}: frame");
        assert_eq!(hash, hashes[index], "tick {tick}: state hash");
    }
    assert_eq!(replay.seen, bot.seen, "the same aims and movement");

    let mut resumed = restore(&snapshot.expect("taken"));
    install_custom(&mut resumed.world, SloppyBot, look());
    resumed.world.insert_resource(bindings());
    for tick in SNAPSHOT_AT + 1..TICKS {
        assert_eq!(
            resumed.tick(),
            hashes[tick as usize],
            "tick {tick}: state hash"
        );
    }
}

#[test]
fn the_shot_aim_and_the_screen_agree_with_shown_frames() {
    // A press after a tick boundary but before the next frame sees a frame one tick older.
    let script = ScriptedInput::new(TickRate::DEFAULT, look())
        .mouse_at(12, 0.25, 80.0, 0.0)
        .fire(12, 0.375, 0.4)
        .fire(13, 0.05, Shown::new(2, 0.4))
        .build(&bindings())
        .expect("valid script");
    let mut sim = Sim::new();
    install_replay(&mut sim.world, script).expect("same tick rate");
    for _ in 0..14 {
        sim.tick();
    }
    let (first, late) = (sim.seen[12].aims[0], sim.seen[13].aims[0]);
    assert_eq!(first.shown_tick, Some(Tick(11)));
    assert_eq!(
        late.shown_tick,
        Some(Tick(11)),
        "the same frame was on screen"
    );
    assert!(close(first.view(), 87.76, 0.0), "{first:?}");
    assert_eq!(late.view(), first.view(), "no motion since the first shot");
}
