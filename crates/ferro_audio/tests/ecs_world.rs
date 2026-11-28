//! The audio systems in worlds driven by hand through the tick protocol of ADR-0013 (the loop
//! of `ferro_app`, which this crate cannot depend on, written out), with the null backend.
//!
//! A small range: a bot strafes and shoots, the player walks, turns, steps and shoots, a target
//! hums until it is removed. Its `events.jsonl` lines are identical on two runs and carry the
//! same records as the engine used alone; a moving listener changes pan and attenuation; the
//! simulated state and its hash are the same with and without the audio systems, and whatever
//! happens to the engine (replaced, volumes changed, sounds missing).

use std::collections::BTreeMap;

use ferro_audio::{
    AudioEmitter, AudioEngine, AudioListener, AudioSettings, Bus, Clip, EmitterId, NullBackend,
    PlayParams, PlaySound, SYSTEMS, SoundDef, SoundEvent, SoundLibrary, event_records, register,
};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, Hash64, Rng, SimTime, Tick, TickRate, Transform, WorldRng};
use ferro_ecs::{Component, Despawned, Entity, EventRecord, Name, Resource, Spawned, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SEED: u64 = 42;
const TICKS: u64 = 200;
const RIFLE: &str = "sounds/weapons/rifle_shot.ron";
const STEP: &str = "sounds/footstep.ron";
const HUM: &str = "sounds/target_hum.ron";
const SHOT: &str = "sounds/test_shot.ron";
/// Where the humming target stands.
const TARGET: Vec3 = Vec3::new(0.0, 1.0, -20.0);
/// Kinds of the sound events.
const SOUND_KINDS: [&str; 3] = ["SoundPlayed", "SoundStopped", "BusVolumeChanged"];
/// The simulation phases of `ferro_app` in order (ADR-0013); `Commands` is the step after them
/// and `Extract` does not run headless.
const PHASES: [&str; 5] = ["Input", "PreUpdate", "Gameplay", "Physics", "PostUpdate"];

/// Rounds left in a gun (a game component: part of the simulated state).
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Ammo {
    rounds: u32,
}

/// Shots fired so far (a game resource: part of the simulated state).
#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
struct Shots {
    fired: u32,
}

/// One line of `events.jsonl`, as `ferro_app::EventLine` writes it (ADR-0014).
#[derive(Debug, Clone, PartialEq, Serialize)]
struct EventLine {
    tick: u64,
    seq: u64,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    entity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    entity_id: Option<Entity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    by_id: Option<Entity>,
    data: Value,
}

impl EventLine {
    fn new(tick: u64, record: EventRecord) -> Self {
        Self {
            tick,
            seq: record.seq,
            kind: record.kind,
            entity: record.entity_name,
            entity_id: record.entity,
            by: record.by_name,
            by_id: record.by,
            data: record.data,
        }
    }

    fn is_sound(&self) -> bool {
        SOUND_KINDS.contains(&self.kind)
    }
}

/// A system and the phase it runs in.
type System = (&'static str, fn(&mut World));

/// A world advanced one tick at a time like `ferro_app` does: events of the previous tick
/// dropped, systems by phase in declared order, commands applied, `SimTime` advanced.
struct Run {
    world: World,
    systems: Vec<System>,
    /// `World::event_seq` at the end of the last tick.
    mark: u64,
}

impl Run {
    /// The game's systems, then (when `audio`) every audio system, as ADR-0063 asks.
    fn new(world: World, game: &[System], audio: bool) -> Self {
        let mut systems = game.to_vec();
        if audio {
            systems.extend(SYSTEMS.iter().map(|system| (system.phase, system.run)));
        }
        Self {
            world,
            systems,
            mark: 0,
        }
    }

    /// Runs one tick and returns its `events.jsonl` lines, written with
    /// `ferro_audio::event_records` as ADR-0063 asks.
    fn tick(&mut self) -> Vec<EventLine> {
        let world = &mut self.world;
        world.clear_events_before(self.mark);
        for phase in PHASES {
            for (system_phase, run) in &self.systems {
                if *system_phase == phase {
                    run(world);
                }
            }
        }
        let report = world.apply_commands();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let tick = world.resource::<SimTime>().tick.0;
        world.resource_mut::<SimTime>().advance();
        self.mark = world.event_seq();
        let records = event_records(world).expect("serializable events");
        records
            .into_iter()
            .map(|record| EventLine::new(tick, record))
            .collect()
    }

    /// The state hash after the last tick.
    fn hash(&self) -> Hash64 {
        self.world.state_hash().expect("hash")
    }
}

fn path(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid path")
}

/// The sound content of the tests: a varied 3D rifle with two files, two footsteps, a looping
/// hum and a test shot without variation (linear rolloff from 2 to 42 m).
fn library() -> SoundLibrary {
    let definitions = [
        (
            RIFLE,
            r#"SoundDef(
                files: ["sounds/weapons/rifle_01.wav", "sounds/weapons/rifle_02.wav"],
                volume: (0.85, 1.0),
                pitch: (0.95, 1.05),
                spatial: (min_distance: 2.0, max_distance: 60.0, rolloff: Inverse),
            )"#,
        ),
        (
            STEP,
            r#"SoundDef(
                files: ["sounds/step_a.wav", "sounds/step_b.wav"],
                volume: (0.4, 0.6),
                spatial: (min_distance: 1.0, max_distance: 20.0, rolloff: Linear),
            )"#,
        ),
        (
            HUM,
            r#"SoundDef(files: ["sounds/hum.wav"], looping: true,
                spatial: (min_distance: 1.0, max_distance: 30.0, rolloff: Linear))"#,
        ),
        (
            SHOT,
            r#"SoundDef(files: ["sounds/weapons/rifle_01.wav"],
                spatial: (min_distance: 2.0, max_distance: 42.0, rolloff: Linear))"#,
        ),
    ];
    let mut library = SoundLibrary::new();
    for (id, text) in definitions {
        let def = SoundDef::from_ron(text, id).expect("valid definition");
        library.insert(path(id), def);
    }
    library
}

/// Silent clips at 8 kHz: 0.5 s and 0.6 s rifles, 0.1 s steps, a 1 s hum.
fn clips() -> BTreeMap<AssetPath, Clip> {
    [
        ("sounds/weapons/rifle_01.wav", 4000),
        ("sounds/weapons/rifle_02.wav", 4800),
        ("sounds/step_a.wav", 800),
        ("sounds/step_b.wav", 800),
        ("sounds/hum.wav", 8000),
    ]
    .into_iter()
    .map(|(file, samples)| (path(file), Clip::from_mono(8000, &vec![0.0; samples])))
    .collect()
}

/// The registrations and resources the app sets up (ADR-0013), plus the audio types and, when
/// `engine`, an engine on the null backend with the sounds loaded.
fn world(engine: bool) -> World {
    let mut world = World::new();
    world.register::<Transform>().expect("register");
    world.register::<Ammo>().expect("register");
    world.register_resource::<Shots>().expect("register");
    world.register_resource::<SimTime>().expect("register");
    world.register_resource::<WorldRng>().expect("register");
    world.register_event::<Spawned>().expect("register");
    world.register_event::<Despawned>().expect("register");
    register(&mut world).expect("register audio");
    world.insert_resource(SimTime::new(TickRate::DEFAULT));
    world.insert_resource(WorldRng::new(SEED));
    world.insert_resource(Shots::default());
    if engine {
        let mut engine = AudioEngine::null(AudioSettings::for_world(&world));
        engine.load_clips(&library(), clips()).expect("load");
        world.insert_resource(engine);
    }
    world
}

/// Where the player stands and looks at `tick`: walking forward and turning left.
fn player_transform(tick: u64) -> Transform {
    let seconds = tick as f32 / 128.0;
    Transform {
        translation: Vec3::new(0.0, 1.7, -3.0 * seconds),
        ..Transform::from_yaw_degrees(tick as f32 * 0.5)
    }
}

/// Where the bot stands at `tick`: strafing to the left, ahead and to the right of the player.
fn bot_position(tick: u64) -> Vec3 {
    let seconds = tick as f32 / 128.0;
    Vec3::new(6.0 - 2.0 * seconds, 1.7, -8.0)
}

/// The range: the player (the listener), a bot and a humming target, spawned before tick 0.
fn range(audio: bool) -> Run {
    let mut world = world(audio);
    let ammo = Ammo { rounds: 30 };
    let player = (Name::new("player"), player_transform(0), ammo.clone());
    world
        .spawn((player, AudioListener {}))
        .expect("spawn player");
    let bot = (
        Name::new("bot_1"),
        Transform::from_translation(bot_position(0)),
        ammo,
    );
    world.spawn(bot).expect("spawn bot");
    let target = (
        Name::new("target"),
        Transform::from_translation(TARGET),
        AudioEmitter::new(HUM),
    );
    world.spawn(target).expect("spawn target");
    let game: [System; 4] = [
        ("Gameplay", move_actors),
        ("Gameplay", shoot),
        ("Gameplay", footsteps),
        ("PostUpdate", retire_target),
    ];
    Run::new(world, &game, audio)
}

fn tick_of(world: &World) -> u64 {
    world.resource::<SimTime>().tick.0
}

fn named(world: &World, name: &str) -> Entity {
    world
        .find_by_name(name)
        .unwrap_or_else(|| panic!("no `{name}`"))
}

fn move_actors(world: &mut World) {
    let tick = tick_of(world);
    let player = named(world, "player");
    *world.get_mut::<Transform>(player).expect("transform") = player_transform(tick);
    let bot = named(world, "bot_1");
    world
        .get_mut::<Transform>(bot)
        .expect("transform")
        .translation = bot_position(tick);
}

/// The bot fires every 40 ticks from tick 20, the player a double tap at ticks 60 and 61.
fn shoot(world: &mut World) {
    let tick = tick_of(world);
    for (name, fires) in [
        ("bot_1", tick % 40 == 20),
        ("player", tick == 60 || tick == 61),
    ] {
        if !fires {
            continue;
        }
        let shooter = named(world, name);
        world.get_mut::<Ammo>(shooter).expect("ammo").rounds -= 1;
        world.resource_mut::<Shots>().fired += 1;
        world.send_event(PlaySound::new(RIFLE).with_emitter(shooter));
    }
}

/// A footstep of the player every 16 ticks, a little louder or softer at random.
fn footsteps(world: &mut World) {
    let tick = tick_of(world);
    if !tick.is_multiple_of(16) {
        return;
    }
    let player = named(world, "player");
    let loudness = world
        .resource_mut::<WorldRng>()
        .stream("footsteps")
        .unit_f32();
    let request = PlaySound::new(STEP)
        .with_emitter(player)
        .with_volume(0.8 + 0.2 * loudness);
    world.send_event(request);
}

/// The target is removed at tick 150.
fn retire_target(world: &mut World) {
    if tick_of(world) == 150 {
        let target = named(world, "target");
        world.commands().despawn(target);
    }
}

/// Runs the range for [`TICKS`] ticks and returns every line.
fn run_range(audio: bool) -> Vec<EventLine> {
    let mut run = range(audio);
    (0..TICKS).flat_map(|_| run.tick()).collect()
}

/// `events.jsonl` as `ferro_app` writes it.
fn jsonl(lines: &[EventLine]) -> String {
    lines
        .iter()
        .map(|line| serde_json::to_string(line).expect("json") + "\n")
        .collect()
}

/// A value as the ECS writes it in `data`: through JSON text, so that `f32`s keep their
/// shortest form (ADR-0011).
fn json_of<T: Serialize>(value: &T) -> Value {
    serde_json::from_str(&serde_json::to_string(value).expect("json")).expect("parse")
}

/// The same range on the engine alone: the plays, the emitter and the stop that the systems
/// derive from the world, in the same order, with the entities as emitter ids.
fn standalone_log() -> Vec<(u64, &'static str, Value)> {
    let settings = AudioSettings {
        seed: SEED,
        tick_rate: TickRate::DEFAULT,
    };
    let mut engine = AudioEngine::new(NullBackend::new(), settings);
    engine.load_clips(&library(), clips()).expect("load");
    let (player, bot, target) = (
        EmitterId::from_entity(0, 0),
        EmitterId::from_entity(1, 0),
        EmitterId::from_entity(2, 0),
    );
    let mut loudness = Rng::derive(SEED, "footsteps");
    let mut hum = None;
    let mut log = Vec::new();
    for tick in 0..TICKS {
        engine.update(Tick(tick));
        let listener = player_transform(tick);
        engine.set_listener(&listener).expect("listener");
        let at_player = PlayParams::at(listener.translation).with_emitter(player);
        if tick % 40 == 20 {
            let shot = PlayParams::at(bot_position(tick)).with_emitter(bot);
            engine.play(RIFLE, shot).expect("bot shot");
        }
        if tick == 60 || tick == 61 {
            engine.play(RIFLE, at_player).expect("player shot");
        }
        if tick.is_multiple_of(16) {
            let step = at_player.with_volume(0.8 + 0.2 * loudness.unit_f32());
            engine.play(STEP, step).expect("step");
        }
        if tick == 0 {
            let emitter = PlayParams::at(TARGET).with_emitter(target);
            hum = Some(engine.play(HUM, emitter).expect("hum"));
        }
        if tick == 151 {
            assert!(engine.stop(hum.expect("the hum")), "the hum still plays");
        }
        for event in engine.take_events() {
            let data = match &event {
                SoundEvent::SoundPlayed(record) => json_of(record),
                SoundEvent::SoundStopped(record) => json_of(record),
                SoundEvent::BusVolumeChanged(record) => json_of(record),
            };
            log.push((tick, event.name(), data));
        }
    }
    // The engine logged exactly what the null backend received.
    assert_eq!(engine.backend().events().len(), log.len());
    log
}

#[test]
fn the_range_logs_its_sounds_with_ticks_entities_and_records() {
    let lines = run_range(true);
    let sounds: Vec<&EventLine> = lines.iter().filter(|line| line.is_sound()).collect();
    // 13 footsteps, 5 bot shots, 2 player shots, the hum and its stop.
    let count = |kind: &str| sounds.iter().filter(|line| line.kind == kind).count();
    assert_eq!((count("SoundPlayed"), count("SoundStopped")), (21, 1));
    assert_eq!(
        lines.iter().filter(|line| line.kind == "PlaySound").count(),
        20,
        "every request is in the log too"
    );

    // "The shot was played at tick 20" (design §8): the request, then the play it caused.
    let shot_lines: Vec<&EventLine> = lines.iter().filter(|line| line.tick == 20).collect();
    let kinds: Vec<&str> = shot_lines.iter().map(|line| line.kind).collect();
    assert_eq!(kinds, ["PlaySound", "SoundPlayed"]);
    let shot = shot_lines[1];
    assert_eq!(shot.entity.as_deref(), Some("bot_1"));
    assert_eq!(shot.entity_id, Some(Entity::from_raw(1, 0)));
    assert_eq!(shot.data["sound"], RIFLE);
    assert_eq!(shot.data["emitter"], 1);
    assert_eq!(shot.data["tick"], 20);
    assert!(shot_lines[0].seq < shot.seq);
    let position = json_of(&[bot_position(20).x, 1.7, -8.0]);
    assert_eq!(shot.data["position"], position);

    // The target hums from tick 0 and stops the tick after its despawn, without a name.
    let hum: Vec<(u64, &str, Option<&str>)> = sounds
        .iter()
        .filter(|line| line.data["sound"] == HUM)
        .map(|line| (line.tick, line.kind, line.entity.as_deref()))
        .collect();
    assert_eq!(
        hum,
        [
            (0, "SoundPlayed", Some("target")),
            (151, "SoundStopped", None)
        ]
    );

    let first = serde_json::to_string(shot).expect("json");
    assert!(
        first.starts_with(r#"{"tick":20,"seq":"#)
            && first
                .contains(r#","kind":"SoundPlayed","entity":"bot_1","entity_id":"1v0","data":{"#),
        "{first}"
    );
}

#[test]
fn two_runs_write_identical_lines() {
    let first = jsonl(&run_range(true));
    let second = jsonl(&run_range(true));
    assert_eq!(first, second);
    assert!(first.lines().count() > 40, "{first}");
}

#[test]
fn the_lines_carry_the_records_of_the_engine_used_alone() {
    let lines = run_range(true);
    let from_ecs: Vec<(u64, &str, Value)> = lines
        .iter()
        .filter(|line| line.is_sound())
        .map(|line| (line.tick, line.kind, line.data.clone()))
        .collect();
    let alone = standalone_log();
    assert_eq!(from_ecs.len(), alone.len());
    for (ecs, alone) in from_ecs.iter().zip(&alone) {
        assert_eq!(ecs, alone);
    }
    // Every sound line belongs to the tick of its record.
    for (tick, _, data) in &from_ecs {
        assert_eq!(data["tick"], *tick);
    }
}

/// The lines of `lines` that are not sounds.
fn world_lines(lines: &[EventLine]) -> Vec<EventLine> {
    lines
        .iter()
        .filter(|line| !line.is_sound())
        .cloned()
        .collect()
}

#[test]
fn audio_never_changes_the_simulated_state() {
    let mut with_audio = range(true);
    let mut without = range(false);
    let mut sound_lines = 0;
    for _ in 0..TICKS {
        let audio_lines = with_audio.tick();
        let plain_lines = without.tick();
        sound_lines += audio_lines.iter().filter(|line| line.is_sound()).count();
        // The same world events, `seq` included: the sound lines take no sequence number.
        assert_eq!(world_lines(&audio_lines), plain_lines);
        // Components, registered resources, allocator and event counter: the whole snapshot.
        let snapshot = with_audio.world.snapshot().expect("snapshot");
        assert_eq!(snapshot, without.world.snapshot().expect("snapshot"));
        assert_eq!(with_audio.hash(), without.hash());
    }
    assert_eq!(sound_lines, 22);
    let snapshot = with_audio.world.snapshot().expect("snapshot");
    let resources: Vec<&str> = snapshot.resources.keys().map(String::as_str).collect();
    assert_eq!(
        resources,
        ["Shots", "SimTime", "WorldRng"],
        "no audio resource is registered"
    );
}

/// A fresh engine with the range's sounds, as a reloaded or restarted app would insert.
fn fresh_engine(world: &World) -> AudioEngine {
    let mut engine = AudioEngine::null(AudioSettings::for_world(world));
    engine.load_clips(&library(), clips()).expect("load");
    engine
}

#[test]
fn equal_hashes_stay_equal_whatever_happens_to_the_engine() {
    // Four runs with the same history up to tick 40, then: nothing; a fresh engine (a world
    // reloaded from a snapshot, or another machine); the music bus at half volume from a menu
    // between two ticks; an engine without sounds (content missing, e.g. no Git LFS).
    let mut runs: Vec<Run> = (0..4).map(|_| range(true)).collect();
    let mut lines: Vec<Vec<EventLine>> = vec![Vec::new(); runs.len()];
    for tick in 0..TICKS {
        if tick == 40 {
            let world = &mut runs[1].world;
            let engine = fresh_engine(world);
            world.insert_resource(engine);
            let mut engine = runs[2].world.resource_mut::<AudioEngine>();
            engine.set_bus_volume(Bus::Music, 0.5).expect("volume");
            drop(engine);
            let world = &mut runs[3].world;
            world.insert_resource(AudioEngine::null(AudioSettings::for_world(world)));
        }
        for (run, lines) in runs.iter_mut().zip(&mut lines) {
            lines.extend(run.tick());
        }
        let hash = runs[0].hash();
        for (index, run) in runs.iter().enumerate() {
            assert_eq!(run.hash(), hash, "run {index} at tick {tick}");
        }
    }
    // The world events are the same; what is heard is not.
    for other in &lines[1..] {
        assert_eq!(world_lines(other), world_lines(&lines[0]));
        assert_ne!(other, &lines[0]);
    }
    let at_40 = |lines: &[EventLine]| -> Vec<(&str, Option<String>)> {
        lines
            .iter()
            .filter(|line| line.tick == 40 && line.is_sound())
            .map(|line| (line.kind, line.entity.clone()))
            .collect()
    };
    assert!(at_40(&lines[0]).is_empty());
    let restarted = [("SoundPlayed", Some("target".to_owned()))];
    assert_eq!(
        at_40(&lines[1]),
        restarted,
        "the new engine restarts the hum"
    );
    assert_eq!(at_40(&lines[2]), [("BusVolumeChanged", None)]);
    let silent = lines[3]
        .iter()
        .filter(|line| line.tick >= 40 && line.is_sound());
    assert_eq!(silent.count(), 0, "nothing plays without sounds");
}

#[test]
fn without_an_engine_the_audio_systems_leave_the_world_as_without_them() {
    let mut idle_audio = range(false);
    idle_audio
        .systems
        .extend(SYSTEMS.iter().map(|system| (system.phase, system.run)));
    let mut without = range(false);
    for _ in 0..TICKS {
        assert_eq!(idle_audio.tick(), without.tick());
        assert_eq!(
            idle_audio.world.state_hash().expect("hash"),
            without.world.state_hash().expect("hash")
        );
    }
}

/// A bot at 10 m on the +X axis fires a test shot every 10 ticks while the listener turns and
/// steps back.
fn listener_transform(tick: u64) -> Transform {
    match tick {
        0..10 => Transform::IDENTITY,
        10..20 => Transform::from_yaw_degrees(180.0), // facing +Z: the bot is on the left
        20..30 => Transform::from_yaw_degrees(90.0),  // facing -X: the bot is behind
        _ => Transform::from_translation(Vec3::new(-10.0, 0.0, 0.0)), // 20 m away
    }
}

fn place_listener(world: &mut World) {
    let tick = tick_of(world);
    let player = named(world, "player");
    *world.get_mut::<Transform>(player).expect("transform") = listener_transform(tick);
}

fn fire_every_ten_ticks(world: &mut World) {
    if tick_of(world).is_multiple_of(10) {
        let bot = named(world, "bot");
        world.send_event(PlaySound::new(SHOT).with_emitter(bot));
    }
}

#[test]
fn a_moving_listener_changes_pan_and_attenuation_in_the_records() {
    let mut world = world(true);
    let player = (Name::new("player"), Transform::IDENTITY, AudioListener {});
    world.spawn(player).expect("spawn");
    let bot = (
        Name::new("bot"),
        Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
    );
    world.spawn(bot).expect("spawn");
    let game: [System; 2] = [
        ("Gameplay", place_listener),
        ("Gameplay", fire_every_ten_ticks),
    ];
    let mut run = Run::new(world, &game, true);
    let shots: Vec<Value> = (0..31)
        .flat_map(|_| run.tick())
        .filter(|line| line.kind == "SoundPlayed")
        .map(|line| line.data)
        .collect();
    let heard: Vec<[f64; 3]> = shots
        .iter()
        .map(|shot| {
            let number = |key: &str| shot[key].as_f64().expect("a number");
            [number("distance"), number("pan"), number("attenuation")]
        })
        .collect();
    // Linear rolloff from 2 to 42 m: 0.8 at 10 m, 0.55 at 20 m.
    let expected = [
        [10.0, 1.0, 0.8],
        [10.0, -1.0, 0.8],
        [10.0, 0.0, 0.8],
        [20.0, 1.0, 0.55],
    ];
    assert_eq!(heard.len(), expected.len(), "{shots:?}");
    for (shot, (heard, expected)) in heard.iter().zip(expected).enumerate() {
        for (value, wanted) in heard.iter().zip(expected) {
            assert!(
                (value - wanted).abs() < 1e-5,
                "shot {shot}: {heard:?} != {expected:?}"
            );
        }
    }
    // Same shot, same distance: only where the listener looks changed the pan.
    assert_eq!(shots[0]["volume"], shots[1]["volume"]);
    assert_eq!(shots[0]["tick"], json!(0));
    assert_eq!(shots[3]["tick"], json!(30));
}
