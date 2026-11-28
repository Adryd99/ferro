//! Tests of the audio systems on worlds driven by hand with the tick protocol of ADR-0013 and
//! the null backend: setup, requests, listener, emitters and the event log.

use std::cell::Ref;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use ferro_core::math::Vec3;
use ferro_core::{AssetPath, SimTime, TickRate, Transform, WorldRng};
use ferro_ecs::{Despawned, Entity, EventRecord, Name, Spawned, World};
use serde_json::{Value, json};

use super::state::AudioState;
use super::{
    AudioEmitter, AudioListener, PlaySound, SYSTEMS, SoundLog, StopSound, event_records,
    process_requests, register,
};
use crate::{AudioEngine, AudioSettings, Bus, Clip, EmitterId, PlayParams, SoundDef};
use crate::{SoundHandle, SoundLibrary};

const SHOT: &str = "sounds/shot.ron";
const HUM: &str = "sounds/hum.ron";
const BEEP: &str = "sounds/beep.ron";
const MUSIC: &str = "sounds/music.ron";
/// Kinds of the sound lines of the event log.
const SOUND_KINDS: [&str; 3] = ["SoundPlayed", "SoundStopped", "BusVolumeChanged"];

/// The phases of `ferro_app` in execution order (ADR-0013); `Commands` is reserved.
const APP_PHASES: [&str; 7] = [
    "Input",
    "PreUpdate",
    "Gameplay",
    "Physics",
    "PostUpdate",
    "Commands",
    "Extract",
];

fn path(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid path")
}

/// A 3D shot (linear rolloff from 2 to 42 m), a looping 3D hum (linear from 1 to 21 m), a short
/// 3D beep and looping 2D music.
fn library() -> SoundLibrary {
    let definitions = [
        (
            SHOT,
            r#"SoundDef(files: ["sounds/shot.wav"], volume: (0.8, 1.0),
                spatial: (min_distance: 2.0, max_distance: 42.0, rolloff: Linear))"#,
        ),
        (
            HUM,
            r#"SoundDef(files: ["sounds/hum.wav"], looping: true,
                spatial: (min_distance: 1.0, max_distance: 21.0, rolloff: Linear))"#,
        ),
        (BEEP, r#"SoundDef(files: ["sounds/beep.wav"], spatial: ())"#),
        (
            MUSIC,
            r#"SoundDef(files: ["sounds/music.wav"], bus: Music, looping: true)"#,
        ),
    ];
    let mut library = SoundLibrary::new();
    for (id, text) in definitions {
        let def = SoundDef::from_ron(text, id).expect("valid definition");
        library.insert(path(id), def);
    }
    library
}

/// Half a second of audio per file (64 ticks at 128 Hz), a tenth for the beep (13 ticks).
fn clips() -> BTreeMap<AssetPath, Clip> {
    [
        ("sounds/shot.wav", 4000),
        ("sounds/hum.wav", 4000),
        ("sounds/beep.wav", 800),
        ("sounds/music.wav", 4000),
    ]
    .into_iter()
    .map(|(file, samples)| (path(file), Clip::from_mono(8000, &vec![0.0; samples])))
    .collect()
}

/// A world driven by hand like `ferro_app` drives it, with the audio systems of [`SYSTEMS`]
/// in their phases.
struct Tester {
    world: World,
    /// `World::event_seq` at the end of the last tick.
    mark: u64,
}

impl Tester {
    /// A world with the audio types registered and an engine on the null backend.
    fn new() -> Self {
        let mut tester = Self::without_engine();
        let mut engine = AudioEngine::null(AudioSettings::for_world(&tester.world));
        engine.load_clips(&library(), clips()).expect("load");
        tester.world.insert_resource(engine);
        tester
    }

    /// The same world without an engine.
    fn without_engine() -> Self {
        let mut world = World::new();
        world.register::<Transform>().expect("register");
        world.register_event::<Spawned>().expect("register");
        world.register_event::<Despawned>().expect("register");
        register(&mut world).expect("register audio");
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        world.insert_resource(WorldRng::new(7));
        Self { world, mark: 0 }
    }

    /// One tick: the audio systems of `Input`, `gameplay`, the audio systems of `PostUpdate`,
    /// the commands, then `SimTime` advances. Returns the lines of the tick's event log.
    fn tick(&mut self, gameplay: impl FnOnce(&mut World)) -> Vec<EventRecord> {
        self.tick_with(gameplay, |_| {})
    }

    /// Like [`Tester::tick`], with `late` run after the audio systems of `PostUpdate`, as a
    /// game system added after them would.
    fn tick_with(
        &mut self,
        gameplay: impl FnOnce(&mut World),
        late: impl FnOnce(&mut World),
    ) -> Vec<EventRecord> {
        let world = &mut self.world;
        world.clear_events_before(self.mark);
        run_phase(world, "Input");
        gameplay(world);
        run_phase(world, "PostUpdate");
        late(world);
        let report = world.apply_commands();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        world.resource_mut::<SimTime>().advance();
        self.mark = world.event_seq();
        event_records(world).expect("records")
    }

    /// Runs `ticks` ticks without gameplay.
    fn idle(&mut self, ticks: u64) {
        for _ in 0..ticks {
            self.tick(|_| {});
        }
    }

    fn engine(&self) -> Ref<'_, AudioEngine> {
        self.world.resource::<AudioEngine>()
    }

    /// Spawns a named entity at `position`.
    fn spawn(&mut self, name: &str, position: Vec3) -> Entity {
        let bundle = (Name::new(name), Transform::from_translation(position));
        self.world.spawn(bundle).expect("spawn")
    }
}

fn run_phase(world: &mut World, phase: &str) {
    for system in SYSTEMS.iter().filter(|system| system.phase == phase) {
        (system.run)(world);
    }
}

/// The sound lines among `records`.
fn sounds(records: &[EventRecord]) -> Vec<&EventRecord> {
    records
        .iter()
        .filter(|record| SOUND_KINDS.contains(&record.kind))
        .collect()
}

/// The kinds of `records`.
fn kinds(records: &[EventRecord]) -> Vec<&'static str> {
    records.iter().map(|record| record.kind).collect()
}

/// The kinds of the sound events among `records`.
fn sound_kinds(records: &[EventRecord]) -> Vec<&'static str> {
    sounds(records).iter().map(|record| record.kind).collect()
}

/// Voice handle and emitter name of every sound event among `records`.
fn handles_and_names(records: &[EventRecord]) -> Vec<(u64, Option<&str>)> {
    sounds(records)
        .iter()
        .map(|record| {
            let handle = record.data["handle"].as_u64().expect("a handle");
            (handle, record.entity_name.as_deref())
        })
        .collect()
}

fn number(data: &Value, key: &str) -> f64 {
    data[key]
        .as_f64()
        .unwrap_or_else(|| panic!("no number `{key}` in {data}"))
}

/// A `tracing` subscriber that counts the warnings logged on this thread while it is the
/// default.
#[derive(Clone, Default)]
struct WarningCounter(Arc<AtomicUsize>);

impl tracing::Subscriber for WarningCounter {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::WARN {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// Runs `f` and returns the number of warnings it logged on this thread.
fn warnings(f: impl FnOnce()) -> usize {
    // With a single registered dispatcher `tracing` caches the interest of a callsite from the
    // thread that hits it first (another test, without subscriber): a second dispatcher that
    // lives forever makes it ask every dispatcher, so no warning of `f` is filtered out.
    static SECOND: OnceLock<tracing::Dispatch> = OnceLock::new();
    SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new()));
    let counter = WarningCounter::default();
    tracing::subscriber::with_default(counter.clone(), f);
    counter.0.load(Ordering::SeqCst)
}

#[test]
fn systems_are_listed_in_execution_order_with_their_phases() {
    let listed: Vec<(&str, &str)> = SYSTEMS
        .iter()
        .map(|system| (system.name, system.phase))
        .collect();
    assert_eq!(
        listed,
        [
            ("audio_begin_tick", "Input"),
            ("audio_listener", "PostUpdate"),
            ("audio_requests", "PostUpdate"),
            ("audio_emitters", "PostUpdate"),
            ("audio_log", "PostUpdate"),
        ]
    );
    // Names as `ferro_app` checks them; phases of the app, in order, that may send events.
    let mut names = BTreeSet::new();
    let mut previous = 0;
    for system in SYSTEMS {
        assert!(names.insert(system.name), "`{}` twice", system.name);
        let mut chars = system.name.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        assert!(valid && system.name != "apply_commands", "{}", system.name);
        let phase = APP_PHASES
            .iter()
            .position(|phase| *phase == system.phase)
            .expect("a phase of ferro_app");
        assert!(phase >= previous, "{} runs out of order", system.name);
        assert!(!["Commands", "Extract"].contains(&system.phase));
        previous = phase;
    }
}

#[test]
fn register_adds_components_and_requests_but_no_registered_resource() {
    let mut world = World::new();
    register(&mut world).expect("register");
    register(&mut world).expect("twice changes nothing");
    assert_eq!(
        world.registry().names(),
        ["AudioEmitter", "AudioListener", "Name"]
    );
    assert_eq!(
        world.registry().event_names(),
        ["PlaySound", "StopSound"],
        "the sound records are lines of the log, never world events"
    );
    assert!(
        world.registry().resource_names().is_empty(),
        "the audio state is never registered"
    );
    assert!(world.contains_resource::<AudioState>() && world.contains_resource::<SoundLog>());
    let schema = world.registry().event_schema("PlaySound").expect("schema");
    assert!(schema.as_value()["properties"]["sound"].is_object());
}

#[test]
fn settings_come_from_the_world_seed_and_tick_rate() {
    let mut world = World::new();
    assert_eq!(AudioSettings::for_world(&world), AudioSettings::default());
    world.insert_resource(WorldRng::new(99));
    world.insert_resource(SimTime::new(TickRate::new(64).expect("valid rate")));
    let settings = AudioSettings::for_world(&world);
    assert_eq!((settings.seed, settings.tick_rate.hz()), (99, 64));
}

#[test]
fn the_engine_takes_the_world_seed_and_tick_rate_at_every_tick() {
    let mut tester = Tester::new();
    let other = AudioSettings {
        seed: 1,
        tick_rate: TickRate::new(64).expect("valid rate"),
    };
    tester
        .world
        .resource_mut::<AudioEngine>()
        .set_settings(other);
    tester.idle(1);
    let settings = *tester.engine().settings();
    assert_eq!((settings.seed, settings.tick_rate), (7, TickRate::DEFAULT));
}

#[test]
fn sound_lines_take_no_sequence_number_and_come_before_later_events() {
    let mut tester = Tester::new();
    let drone = tester.spawn("drone", Vec3::new(0.0, 0.0, -5.0));
    tester
        .world
        .insert(drone, AudioEmitter::new(HUM))
        .expect("emitter");
    // The first tick: the spawn (sent before it), a request, the two plays and the despawn
    // that the commands apply after the audio systems.
    let records = tester.tick(|world| {
        world.send_event(PlaySound::new(SHOT));
        world.commands().despawn(drone);
    });
    let seqs: Vec<(u64, &str)> = records
        .iter()
        .map(|record| (record.seq, record.kind))
        .collect();
    assert_eq!(
        seqs,
        [
            (0, "Spawned"),
            (1, "PlaySound"),
            (2, "SoundPlayed"),
            (2, "SoundPlayed"),
            (2, "Despawned")
        ]
    );
    assert_eq!(tester.world.event_seq(), 3, "only the world events count");
    assert_eq!(records[3].entity_name.as_deref(), Some("drone"));
    let lines = tester.world.resource::<SoundLog>().lines().to_vec();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].to_record().expect("record"), records[3]);
}

#[test]
fn plays_are_stamped_with_the_tick_and_heard_from_the_emitter() {
    let mut tester = Tester::new();
    let player = tester.spawn("player", Vec3::ZERO);
    tester
        .world
        .insert(player, AudioListener {})
        .expect("listener");
    let bot = tester.spawn("bot", Vec3::new(12.0, 0.0, 0.0));
    tester.idle(3);
    let records = tester.tick(|world| world.send_event(PlaySound::new(SHOT).with_emitter(bot)));
    let [request, played] = records.as_slice() else {
        panic!("a request and its play: {records:?}");
    };
    assert_eq!((request.kind, played.kind), ("PlaySound", "SoundPlayed"));
    assert!(request.seq < played.seq);
    // The line names the emitter, decoded from the record's `emitter`.
    assert_eq!(
        (played.entity, played.entity_name.as_deref()),
        (Some(bot), Some("bot"))
    );
    let data = &played.data;
    assert!(data.get("kind").is_none(), "data is the record: {data}");
    assert_eq!(data["tick"], 3);
    assert_eq!(data["emitter"], EmitterId::from(bot).0);
    assert_eq!(data["position"], json!([12.0, 0.0, 0.0]));
    let heard = (
        number(data, "distance"),
        number(data, "pan"),
        number(data, "attenuation"),
    );
    assert_eq!(heard, (12.0, 1.0, 0.75), "linear rolloff: (42 - 12) / 40");
}

#[test]
fn a_given_position_wins_and_an_emitter_without_transform_is_heard_at_the_listener() {
    let mut tester = Tester::new();
    let bot = tester.spawn("bot", Vec3::new(12.0, 0.0, 0.0));
    let ghost = tester.world.spawn(Name::new("ghost")).expect("spawn");
    let records = tester.tick(|world| {
        let ahead = Vec3::new(0.0, 0.0, -22.0);
        world.send_event(PlaySound::new(SHOT).with_emitter(bot).at(ahead));
        world.send_event(PlaySound::new(SHOT).with_emitter(ghost));
        world.send_event(PlaySound::new(SHOT));
    });
    let played = sounds(&records);
    assert_eq!(played.len(), 3);
    assert_eq!(played[0].data["position"], json!([0.0, 0.0, -22.0]));
    assert_eq!(number(&played[0].data, "attenuation"), 0.5);
    for record in &played[1..] {
        let data = &record.data;
        assert!(data.get("position").is_none() && data.get("distance").is_none());
        assert_eq!(number(data, "attenuation"), 1.0);
    }
    assert_eq!(played[1].entity_name.as_deref(), Some("ghost"));
    assert_eq!(played[2].entity, None);
}

#[test]
fn requests_run_in_the_order_they_were_sent() {
    let mut tester = Tester::new();
    // A stop sent after a play of the same tick stops it.
    let records = tester.tick(|world| {
        world.send_event(PlaySound::new(MUSIC));
        world.send_event(StopSound::all().with_sound(MUSIC));
    });
    assert_eq!(sound_kinds(&records), ["SoundPlayed", "SoundStopped"]);
    assert_eq!(tester.engine().active_voices(), 0);

    // A stop sent before a play stops only the older voice: the music restarts.
    tester.tick(|world| world.send_event(PlaySound::new(MUSIC)));
    let old = tester
        .engine()
        .voices()
        .next()
        .map(|voice| voice.handle)
        .expect("the music plays");
    let records = tester.tick(|world| {
        world.send_event(StopSound::all().with_sound(MUSIC));
        world.send_event(PlaySound::new(MUSIC));
    });
    assert_eq!(sound_kinds(&records), ["SoundStopped", "SoundPlayed"]);
    assert_eq!(sounds(&records)[0].data["handle"], old.0);
    let playing: Vec<SoundHandle> = tester.engine().voices().map(|voice| voice.handle).collect();
    assert_eq!(playing.len(), 1);
    assert_ne!(playing[0], old);
}

#[test]
fn stop_requests_filter_by_emitter_and_sound() {
    let mut tester = Tester::new();
    let a = tester.spawn("bot_a", Vec3::new(5.0, 0.0, 0.0));
    let b = tester.spawn("bot_b", Vec3::new(-5.0, 0.0, 0.0));
    tester.tick(|world| {
        world.send_event(PlaySound::new(SHOT).with_emitter(a)); // handle 1
        world.send_event(PlaySound::new(MUSIC).with_emitter(a)); // handle 2
        world.send_event(PlaySound::new(SHOT).with_emitter(b)); // handle 3
        world.send_event(PlaySound::new(MUSIC)); // handle 4
    });
    let records = tester.tick(|world| world.send_event(StopSound::all().with_emitter(a)));
    assert_eq!(
        handles_and_names(&records),
        [(1, Some("bot_a")), (2, Some("bot_a"))]
    );
    let records = tester.tick(|world| world.send_event(StopSound::all().with_sound(SHOT)));
    assert_eq!(handles_and_names(&records), [(3, Some("bot_b"))]);
    let records = tester.tick(|world| world.send_event(StopSound::all()));
    assert_eq!(handles_and_names(&records), [(4, None)]);
    assert_eq!(tester.engine().active_voices(), 0);
}

#[test]
fn emitters_play_from_their_entity_follow_it_and_repeat() {
    let mut tester = Tester::new();
    let player = tester.spawn("player", Vec3::ZERO);
    tester
        .world
        .insert(player, AudioListener {})
        .expect("listener");
    let drone = tester.spawn("drone", Vec3::new(0.0, 0.0, -5.0));
    tester
        .world
        .insert(drone, AudioEmitter::new(HUM))
        .expect("emitter");
    let beeper = tester.spawn("beeper", Vec3::new(0.0, 0.0, -1.0));
    tester
        .world
        .insert(beeper, AudioEmitter::new(BEEP))
        .expect("emitter");

    let records = tester.tick(|_| {});
    assert_eq!(
        handles_and_names(&records),
        [(1, Some("drone")), (2, Some("beeper"))]
    );
    let hum = sounds(&records)[0].data.clone();
    assert_eq!(hum["looping"], true);
    assert_eq!(hum["position"], json!([0.0, 0.0, -5.0]));

    // The drone flies to the right of the listener: its voice follows, without events.
    let records = tester.tick(|world| {
        let transform = world.get_mut::<Transform>(drone).expect("transform");
        transform.translation = Vec3::new(10.0, 0.0, 0.0);
    });
    assert!(sounds(&records).is_empty(), "{records:?}");
    tester.tick(|_| {}); // heard from the next update
    {
        let engine = tester.engine();
        let voice = engine.voice(SoundHandle(1)).expect("the hum plays");
        assert_eq!(voice.position, Some(Vec3::new(10.0, 0.0, 0.0)));
        assert_eq!(voice.pan, 1.0);
        assert!(
            (voice.volume - 0.55).abs() < 1e-6,
            "(21 - 10) / 20: {}",
            voice.volume
        );
    }

    // The beep lasts 13 ticks and starts again when it ends.
    let mut beeps = vec![0];
    for tick in 3..40 {
        if !sounds(&tester.tick(|_| {})).is_empty() {
            beeps.push(tick);
        }
    }
    assert_eq!(beeps, [0, 13, 26, 39]);
}

#[test]
fn emitters_restart_when_changed_and_stop_when_gone() {
    let mut tester = Tester::new();
    let drone = tester.spawn("drone", Vec3::new(0.0, 0.0, -5.0));
    tester
        .world
        .insert(drone, AudioEmitter::new(HUM))
        .expect("emitter");
    tester.tick(|_| {});

    let records = tester.tick(|world| {
        let quieter = AudioEmitter::new(HUM).with_volume(0.5);
        world.insert(drone, quieter).expect("insert");
    });
    assert_eq!(sound_kinds(&records), ["SoundStopped", "SoundPlayed"]);
    let volume = number(&sounds(&records)[1].data, "volume");
    assert!((volume - 0.4).abs() < 1e-6, "0.5 × (21 - 5) / 20: {volume}");

    let records = tester.tick(|world| {
        world.remove::<AudioEmitter>(drone);
    });
    assert_eq!(sound_kinds(&records), ["SoundStopped"]);
    assert_eq!(handles_and_names(&records), [(2, Some("drone"))]);

    // A despawn is applied in `Commands`: the voice stops in the next tick, when the entity has
    // no name any more.
    tester.tick(|world| {
        world.insert(drone, AudioEmitter::new(HUM)).expect("insert");
    });
    let records = tester.tick(|world| {
        world.commands().despawn(drone);
    });
    assert!(sounds(&records).is_empty());
    let records = tester.tick(|_| {});
    let [stopped] = sounds(&records)[..] else {
        panic!("one stop: {records:?}");
    };
    assert_eq!(stopped.kind, "SoundStopped");
    assert_eq!(
        (stopped.entity, stopped.entity_name.as_deref()),
        (Some(drone), None)
    );
    assert_eq!(tester.engine().active_voices(), 0);
}

#[test]
fn stop_requests_leave_emitters_alone() {
    let mut tester = Tester::new();
    let drone = tester.spawn("drone", Vec3::ZERO);
    tester
        .world
        .insert(drone, AudioEmitter::new(HUM))
        .expect("emitter");
    tester.tick(|_| {});
    let records = tester.tick(|world| {
        world.send_event(StopSound::all());
        world.send_event(StopSound::all().with_emitter(drone));
    });
    assert!(sounds(&records).is_empty(), "{records:?}");
    assert_eq!(tester.engine().active_voices(), 1);
}

#[test]
fn refused_emitters_start_as_soon_as_their_sound_exists() {
    let mut tester = Tester::new();
    let drone = tester.spawn("drone", Vec3::ZERO);
    let later = "sounds/later.ron";
    tester
        .world
        .insert(drone, AudioEmitter::new(later))
        .expect("emitter");
    for _ in 0..2 {
        assert!(sounds(&tester.tick(|_| {})).is_empty(), "unknown sound");
    }
    // The sound appears (a hot reload): the emitter starts without being touched.
    let mut library = library();
    let def = SoundDef::from_ron(
        r#"SoundDef(files: ["sounds/hum.wav"], looping: true)"#,
        later,
    )
    .expect("valid definition");
    library.insert(path(later), def);
    tester
        .world
        .resource_mut::<AudioEngine>()
        .load_clips(&library, clips())
        .expect("reload");
    let records = tester.tick(|_| {});
    assert_eq!(handles_and_names(&records), [(1, Some("drone"))]);

    // An invalid multiplier is refused the same way: the old voice stops, nothing replaces it.
    let records = tester.tick(|world| {
        let broken = AudioEmitter::new(HUM).with_pitch(10.0);
        world.insert(drone, broken).expect("insert");
    });
    assert_eq!(sound_kinds(&records), ["SoundStopped"]);
    assert_eq!(tester.engine().active_voices(), 0);
}

#[test]
fn a_replaced_engine_restarts_the_emitters_without_touching_other_voices() {
    let mut tester = Tester::new();
    let drone = tester.spawn("drone", Vec3::ZERO);
    tester
        .world
        .insert(drone, AudioEmitter::new(HUM))
        .expect("emitter");
    tester.tick(|_| {}); // the hum is voice 1 of the first engine
    let mut engine = AudioEngine::null(AudioSettings::for_world(&tester.world));
    engine.load_clips(&library(), clips()).expect("load");
    tester.world.insert_resource(engine);
    // In the new engine voices 1 and 2 are requests, one of the same entity and sound: neither
    // is taken for the hum, which starts again.
    let other = tester.spawn("other", Vec3::ZERO);
    let records = tester.tick(|world| {
        world.send_event(PlaySound::new(HUM).with_emitter(drone));
        world.send_event(PlaySound::new(HUM).with_emitter(other));
    });
    assert_eq!(
        handles_and_names(&records),
        [(1, Some("drone")), (2, Some("other")), (3, Some("drone"))]
    );
    // The requested voices stay where they started and stop on request; the emitter's follows
    // the drone and plays on.
    tester.tick(|world| {
        let transform = world.get_mut::<Transform>(drone).expect("transform");
        transform.translation = Vec3::X;
    });
    let positions: Vec<Option<Vec3>> = tester
        .engine()
        .voices()
        .map(|voice| voice.position)
        .collect();
    assert_eq!(
        positions,
        [Some(Vec3::ZERO), Some(Vec3::ZERO), Some(Vec3::X)]
    );
    let records = tester.tick(|world| world.send_event(StopSound::all()));
    assert_eq!(
        handles_and_names(&records),
        [(1, Some("drone")), (2, Some("other"))]
    );
    let playing: Vec<u64> = tester
        .engine()
        .voices()
        .map(|voice| voice.handle.0)
        .collect();
    assert_eq!(playing, [3]);
}

#[test]
fn stop_requests_leave_voices_played_directly_on_the_engine_alone() {
    let mut tester = Tester::new();
    tester.tick(|world| {
        // A menu plays its music on the engine; gameplay requests the same music.
        let mut engine = world.resource_mut::<AudioEngine>();
        engine.play(MUSIC, PlayParams::default()).expect("music");
        drop(engine);
        world.send_event(PlaySound::new(MUSIC));
    });
    let records = tester.tick(|world| world.send_event(StopSound::all().with_sound(MUSIC)));
    assert_eq!(
        handles_and_names(&records),
        [(2, None)],
        "only the request's voice"
    );
    let playing: Vec<u64> = tester
        .engine()
        .voices()
        .map(|voice| voice.handle.0)
        .collect();
    assert_eq!(playing, [1]);
}

#[test]
fn the_listener_is_the_first_marked_entity_and_stays_without_one() {
    let mut tester = Tester::new();
    let near = tester.spawn("near", Vec3::new(1.0, 0.0, 0.0));
    let far = tester.spawn("far", Vec3::new(100.0, 0.0, 0.0));
    for entity in [near, far] {
        tester
            .world
            .insert(entity, AudioListener {})
            .expect("listener");
    }
    let listener = |tester: &Tester| tester.engine().listener().translation;
    tester.tick(|_| {});
    assert_eq!(listener(&tester), Vec3::new(1.0, 0.0, 0.0));
    tester.tick(|world| {
        world.remove::<AudioListener>(near);
    });
    assert_eq!(listener(&tester), Vec3::new(100.0, 0.0, 0.0));
    tester.tick(|world| {
        world.remove::<AudioListener>(far);
        let transform = world.get_mut::<Transform>(far).expect("transform");
        transform.translation = Vec3::ZERO;
    });
    assert_eq!(
        listener(&tester),
        Vec3::new(100.0, 0.0, 0.0),
        "none: it stays"
    );
    // A broken transform is refused (reported once) and the listener stays where it was.
    for _ in 0..2 {
        tester.tick(|world| {
            world.insert(near, AudioListener {}).expect("listener");
            let transform = world.get_mut::<Transform>(near).expect("transform");
            transform.translation = Vec3::NAN;
        });
        assert_eq!(listener(&tester), Vec3::new(100.0, 0.0, 0.0));
    }
}

#[test]
fn a_listener_without_transform_is_skipped_and_reported_once() {
    let mut tester = Tester::new();
    let camera = tester
        .world
        .spawn((Name::new("camera"), AudioListener {}))
        .expect("spawn");
    let player = tester.spawn("player", Vec3::new(5.0, 0.0, 0.0));
    tester
        .world
        .insert(player, AudioListener {})
        .expect("listener");
    let count = warnings(|| tester.idle(3));
    assert_eq!(count, 1, "reported once");
    assert_eq!(
        tester.engine().listener().translation,
        Vec3::new(5.0, 0.0, 0.0)
    );
    // With a `Transform` the camera, first in entity order, is the listener.
    let count = warnings(|| {
        tester.tick(|world| {
            let transform = Transform::from_translation(Vec3::new(0.0, 2.0, 0.0));
            world.insert(camera, transform).expect("transform");
        });
    });
    assert_eq!(count, 0);
    assert_eq!(
        tester.engine().listener().translation,
        Vec3::new(0.0, 2.0, 0.0)
    );
}

#[test]
fn requests_sent_after_the_audio_systems_are_reported_once() {
    let mut tester = Tester::new();
    let late = |world: &mut World| world.send_event(PlaySound::new(SHOT));
    let count = warnings(|| {
        for _ in 0..2 {
            let records = tester.tick_with(|_| {}, late);
            assert_eq!(kinds(&records), ["PlaySound"], "logged, never played");
        }
    });
    assert_eq!(count, 1, "the first tick with late requests only");
    let count = warnings(|| {
        let records = tester.tick(|world| world.send_event(PlaySound::new(SHOT)));
        assert_eq!(kinds(&records), ["PlaySound", "SoundPlayed"]);
    });
    assert_eq!(count, 0, "requests on time are not late");

    // Without an engine nothing plays anyway: nothing to report.
    let mut silent = Tester::without_engine();
    let count = warnings(|| {
        silent.tick_with(|_| {}, |world| world.send_event(StopSound::all()));
    });
    assert_eq!(count, 0);
}

#[test]
fn bus_volume_changes_are_logged_in_the_tick_after_the_change() {
    let mut tester = Tester::new();
    tester.idle(2);
    // Between ticks 1 and 2, like a settings menu: logged in tick 2 with the engine's tick 1.
    tester
        .world
        .resource_mut::<AudioEngine>()
        .set_bus_volume(Bus::Music, 0.5)
        .expect("volume");
    let records = tester.tick(|_| {});
    let [changed] = sounds(&records)[..] else {
        panic!("one change: {records:?}");
    };
    assert_eq!((changed.kind, changed.entity), ("BusVolumeChanged", None));
    assert_eq!(
        changed.data,
        json!({"tick": 1, "bus": "Music", "volume": 0.5})
    );
    // During a tick: logged in the same tick.
    let records = tester.tick(|world| {
        let mut engine = world.resource_mut::<AudioEngine>();
        engine.set_bus_volume(Bus::Sfx, 0.25).expect("volume");
    });
    assert_eq!(sounds(&records)[0].data["tick"], 3);
}

#[test]
fn without_an_engine_requests_are_logged_and_nothing_plays() {
    let mut tester = Tester::without_engine();
    let bot = tester.spawn("bot", Vec3::ZERO);
    tester
        .world
        .insert_bundle(bot, (AudioEmitter::new(HUM), AudioListener {}))
        .expect("components");
    let records = tester.tick(|world| {
        world.send_event(PlaySound::new(SHOT).with_emitter(bot));
        world.send_event(StopSound::all());
    });
    assert_eq!(
        kinds(&records),
        ["Spawned", "PlaySound", "StopSound"],
        "no sound line"
    );
}

#[test]
#[should_panic(expected = "call ferro_audio::register(world) during setup")]
fn an_engine_without_the_audio_types_is_a_setup_error() {
    let mut world = World::new();
    world.insert_resource(SimTime::new(TickRate::DEFAULT));
    world.insert_resource(AudioEngine::null(AudioSettings::default()));
    process_requests(&mut world);
}

#[test]
fn refused_requests_are_reported_once_per_sound_and_cause_until_it_plays() {
    let mut tester = Tester::new();
    let count = warnings(|| {
        for _ in 0..3 {
            let records = tester.tick(|world| {
                world.send_event(PlaySound::new("sounds/nope.ron"));
                world.send_event(PlaySound::new(SHOT).with_volume(9.0));
            });
            assert!(sounds(&records).is_empty(), "nothing plays: {records:?}");
        }
    });
    assert_eq!(count, 2, "one warning per refused sound, not per request");
    let refuse = |tester: &mut Tester, request: PlaySound| {
        warnings(|| {
            tester.tick(|world| world.send_event(request));
        })
    };
    let low_pitch = PlaySound::new(SHOT).with_pitch(0.0);
    assert_eq!(refuse(&mut tester, low_pitch.clone()), 1, "another cause");
    assert_eq!(refuse(&mut tester, low_pitch.clone()), 0);
    assert_eq!(refuse(&mut tester, PlaySound::new(SHOT)), 0, "it plays");
    assert_eq!(
        refuse(&mut tester, low_pitch),
        1,
        "refused again after playing"
    );
}

#[test]
fn broken_emitters_and_listeners_are_reported_once_until_they_recover() {
    let mut tester = Tester::new();
    let player = tester.spawn("player", Vec3::ZERO);
    let drone = tester.spawn("drone", Vec3::new(0.0, 0.0, -5.0));
    let count = warnings(|| {
        tester.tick(|world| {
            world
                .insert_bundle(
                    player,
                    (AudioListener {}, AudioEmitter::new("sounds/nope.ron")),
                )
                .expect("components");
            world
                .insert(drone, AudioEmitter::new(HUM))
                .expect("emitter");
        });
        for _ in 0..3 {
            tester.tick(|world| {
                let nowhere = Vec3::new(f32::NAN, 0.0, 0.0);
                world
                    .get_mut::<Transform>(player)
                    .expect("transform")
                    .translation = nowhere;
                world
                    .get_mut::<Transform>(drone)
                    .expect("transform")
                    .translation = nowhere;
            });
        }
    });
    // The unknown sound once, then the listener and the drone's position once each.
    assert_eq!(count, 3);
    assert_eq!(tester.engine().listener().translation, Vec3::ZERO);
    let recovered = warnings(|| {
        tester.tick(|world| {
            world
                .get_mut::<Transform>(player)
                .expect("transform")
                .translation = Vec3::X;
            world
                .get_mut::<Transform>(drone)
                .expect("transform")
                .translation = Vec3::X;
        });
        tester.tick(|world| {
            world
                .get_mut::<Transform>(player)
                .expect("transform")
                .translation = Vec3::NAN;
        });
    });
    assert_eq!(
        recovered, 1,
        "a listener that broke again is reported again"
    );
}
