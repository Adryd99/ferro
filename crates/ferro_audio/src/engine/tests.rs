//! Tests of the audio engine on the null backend: logged values, determinism, lifetimes, 3D
//! updates, buses, validation and loading.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use ferro_core::math::{Quat, Vec3};
use ferro_core::{AssetPath, Tick, TickRate, Transform};

use super::{AudioEngine, AudioSettings, PlayParams};
use crate::backend::{AudioBackend, BackendError, device_or_null};
use crate::bus::Bus;
use crate::clip::Clip;
use crate::definition::{Rolloff, SoundDef, Spatial, ValueRange};
use crate::error::AudioError;
use crate::event::{
    BusVolumeChanged, EmitterId, SoundEvent, SoundHandle, SoundPlayed, SoundStopped,
};
use crate::library::SoundLibrary;
use crate::null::NullBackend;
use crate::variation::{Variation, VariationKey, sound_key};

const SHOT: &str = "sounds/shot.ron";
const STEP: &str = "sounds/step.ron";
const MUSIC: &str = "sounds/music.ron";
const FILES: [&str; 4] = [
    "sounds/music.wav",
    "sounds/shot_a.wav",
    "sounds/shot_b.wav",
    "sounds/step.wav",
];

fn path(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid path")
}

/// A varied 3D shot with two files, a 2D footstep and looping music.
fn library() -> SoundLibrary {
    let mut library = SoundLibrary::new();
    library.insert(
        path(SHOT),
        SoundDef {
            files: vec![path("sounds/shot_a.wav"), path("sounds/shot_b.wav")],
            volume: ValueRange { min: 0.8, max: 1.0 },
            pitch: ValueRange { min: 0.9, max: 1.1 },
            spatial: Some(Spatial {
                min_distance: 2.0,
                max_distance: 42.0,
                rolloff: Rolloff::Linear,
            }),
            ..SoundDef::new(path("sounds/shot_a.wav"))
        },
    );
    library.insert(
        path(STEP),
        SoundDef {
            volume: ValueRange { min: 0.4, max: 0.6 },
            ..SoundDef::new(path("sounds/step.wav"))
        },
    );
    library.insert(
        path(MUSIC),
        SoundDef {
            bus: Bus::Music,
            looping: true,
            ..SoundDef::new(path("sounds/music.wav"))
        },
    );
    library
}

/// Half a second of silence per file: 64 ticks at 128 Hz.
fn clips() -> BTreeMap<AssetPath, Clip> {
    FILES
        .into_iter()
        .map(|file| (path(file), Clip::from_mono(8000, &[0.0; 4000])))
        .collect()
}

fn engine(seed: u64) -> AudioEngine<NullBackend> {
    let settings = AudioSettings {
        seed,
        tick_rate: TickRate::DEFAULT,
    };
    let mut engine = AudioEngine::new(NullBackend::new(), settings);
    engine.load_clips(&library(), clips()).expect("load");
    engine
}

fn played(events: &[SoundEvent]) -> Vec<SoundPlayed> {
    events
        .iter()
        .filter_map(|event| match event {
            SoundEvent::SoundPlayed(played) => Some(played.clone()),
            _ => None,
        })
        .collect()
}

fn last_played<B: AudioBackend>(engine: &AudioEngine<B>) -> SoundPlayed {
    played(engine.events()).pop().expect("a sound_played event")
}

fn expected_variation(seed: u64, tick: u64, emitter: Option<u64>, index: u32) -> Variation {
    let library = library();
    let def = library.get(SHOT).expect("shot");
    let key = VariationKey {
        tick: Tick(tick),
        emitter: emitter.map(EmitterId),
        sound: sound_key(SHOT),
        play_index: index,
    };
    Variation::draw(def, seed, &key)
}

/// A mixed session: footsteps, pairs of shots in one tick, a turning listener, a bus change,
/// music started and stopped. Returns the event log as JSON lines.
fn session<B: AudioBackend>(engine: &mut AudioEngine<B>) -> String {
    let mut music = None;
    for tick in 0..300u64 {
        engine.update(Tick(tick));
        if tick % 7 == 0 {
            let step = PlayParams::default().with_emitter(EmitterId(1));
            engine.play(STEP, step).expect("step");
        }
        if tick % 50 == 10 {
            let yaw = tick as f32;
            engine
                .set_listener(&Transform::from_yaw_degrees(yaw))
                .expect("listener");
            let shot = PlayParams::at(Vec3::new(5.0, 0.0, -3.0)).with_emitter(EmitterId(2));
            engine.play(SHOT, shot).expect("shot");
            engine
                .play(SHOT, shot)
                .expect("second shot in the same tick");
        }
        match tick {
            100 => engine.set_bus_volume(Bus::Sfx, 0.5).expect("volume"),
            200 => music = Some(engine.play(MUSIC, PlayParams::default()).expect("music")),
            250 => assert!(engine.stop(music.expect("music handle"))),
            _ => {}
        }
    }
    engine
        .take_events()
        .iter()
        .map(|event| serde_json::to_string(event).expect("json"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn play_logs_every_computed_value() {
    let mut engine = engine(42);
    engine.update(Tick(120));
    let listener = Transform::from_translation(Vec3::new(0.0, 1.5, 0.0));
    engine.set_listener(&listener).expect("listener");
    let position = Vec3::new(12.0, 1.5, 0.0);
    let params = PlayParams::at(position)
        .with_emitter(EmitterId(7))
        .with_volume(0.5);
    let handle = engine.play(SHOT, params).expect("play");

    let event = last_played(&engine);
    let variation = expected_variation(42, 120, Some(7), 0);
    let files = library().get(SHOT).expect("shot").files.clone();
    assert_eq!(handle, SoundHandle(1));
    assert_eq!(event.handle, handle);
    assert_eq!(event.tick, Tick(120));
    assert_eq!(event.sound, SHOT);
    assert_eq!(event.file, files[variation.file]);
    assert_eq!(event.emitter, Some(EmitterId(7)));
    assert_eq!(event.position, Some(position));
    assert_eq!(event.distance, Some(12.0));
    // Linear rolloff between 2 m and 42 m: (42 - 12) / 40.
    assert_eq!(event.attenuation, 0.75);
    assert_eq!(event.pan, 1.0, "straight to the right");
    assert_eq!(event.volume, variation.volume * 0.5 * 0.75);
    assert_eq!(event.pitch, variation.pitch);
    assert_eq!(event.bus, Bus::Sfx);
    assert!(!event.looping);
    let ticks = (0.5 / f64::from(variation.pitch) * 128.0).ceil() as u64;
    assert_eq!(event.end_tick, Some(Tick(120 + ticks)));
    assert!(engine.is_playing(handle));
}

#[test]
fn same_seed_and_inputs_give_byte_identical_logs() {
    let first = session(&mut engine(42));
    let second = session(&mut engine(42));
    assert_eq!(first, second);
    assert!(first.lines().count() > 50, "{first}");
    assert_ne!(first, session(&mut engine(43)), "the seed matters");
}

#[test]
fn the_null_backend_receives_exactly_the_logged_events() {
    let mut engine = engine(5);
    let log = session(&mut engine);
    let received: Vec<String> = engine
        .backend()
        .events()
        .iter()
        .map(|event| serde_json::to_string(event).expect("json"))
        .collect();
    assert_eq!(received.join("\n"), log);
}

#[test]
fn play_index_counts_repeated_plays_of_a_tick() {
    let mut engine = engine(9);
    let params = PlayParams::at(Vec3::new(3.0, 0.0, 0.0)).with_emitter(EmitterId(3));
    engine.update(Tick(5));
    engine.play(SHOT, params).expect("first");
    engine.update(Tick(5)); // the same tick again does not reset the count
    engine.play(SHOT, params).expect("second");
    engine.update(Tick(6));
    engine.play(SHOT, params).expect("next tick");
    let pitches: Vec<f32> = played(engine.events()).iter().map(|p| p.pitch).collect();
    let expected: Vec<f32> = [(5, 0), (5, 1), (6, 0)]
        .into_iter()
        .map(|(tick, index)| expected_variation(9, tick, Some(3), index).pitch)
        .collect();
    assert_eq!(pitches, expected);
    assert_ne!(pitches[0], pitches[1], "two shots of one tick differ");
}

#[test]
fn unrelated_sounds_do_not_change_a_variation() {
    let shot = PlayParams::at(Vec3::new(0.0, 0.0, -4.0)).with_emitter(EmitterId(9));
    let mut quiet = engine(1);
    quiet.update(Tick(10));
    quiet.play(SHOT, shot).expect("shot");

    let mut busy = engine(1);
    for tick in 0..=10 {
        busy.update(Tick(tick));
        let step = PlayParams::default().with_emitter(EmitterId(2));
        busy.play(STEP, step).expect("step");
        busy.play(STEP, step).expect("step");
    }
    busy.play(SHOT, shot).expect("shot");

    let (a, b) = (last_played(&quiet), last_played(&busy));
    assert_eq!((&a.file, a.volume, a.pitch), (&b.file, b.volume, b.pitch));
    assert_ne!(a.handle, b.handle, "handles count every play");
}

#[test]
fn voices_end_at_their_end_tick_and_loops_last_until_stopped() {
    let mut engine = engine(0);
    engine.update(Tick(10));
    let step = engine.play(STEP, PlayParams::default()).expect("step");
    let fast = engine
        .play(STEP, PlayParams::default().with_pitch(2.0))
        .expect("fast step");
    let music = engine.play(MUSIC, PlayParams::default()).expect("music");
    let ends: Vec<Option<Tick>> = played(engine.events()).iter().map(|p| p.end_tick).collect();
    assert_eq!(ends, [Some(Tick(74)), Some(Tick(42)), None]);
    assert!(played(engine.events())[2].looping);

    engine.update(Tick(41));
    assert!(engine.is_playing(fast));
    engine.update(Tick(42));
    assert!(!engine.is_playing(fast));
    assert!(
        engine.backend().voice(fast).is_none(),
        "released in the backend"
    );
    assert!(engine.is_playing(step));
    engine.update(Tick(74));
    assert!(!engine.is_playing(step));
    engine.update(Tick(100_000));
    assert!(engine.is_playing(music));
    assert_eq!(engine.active_voices(), 1);
    assert_eq!(engine.events().len(), 3, "ending by itself is not an event");
}

#[test]
fn stop_logs_once_and_ignores_ended_voices() {
    let mut engine = engine(0);
    let music = engine.play(MUSIC, PlayParams::default()).expect("music");
    engine.update(Tick(3));
    assert!(engine.stop(music));
    assert!(!engine.stop(music), "already stopped");
    assert!(!engine.stop(SoundHandle(999)), "never existed");
    assert_eq!(
        engine.events().last(),
        Some(&SoundEvent::SoundStopped(SoundStopped {
            tick: Tick(3),
            handle: music,
            sound: MUSIC.into(),
            emitter: None,
        }))
    );
    assert!(engine.backend().voice(music).is_none());

    let step = engine.play(STEP, PlayParams::default()).expect("step");
    engine.update(Tick(1000));
    assert!(!engine.stop(step), "it ended long ago");
    assert_eq!(engine.events().len(), 3);
}

#[test]
fn stops_name_the_emitter_of_their_voice() {
    let mut engine = engine(0);
    let bot = EmitterId::from_entity(4, 1);
    let shot = engine
        .play(SHOT, PlayParams::at(Vec3::X).with_emitter(bot))
        .expect("shot");
    assert!(engine.stop(shot));
    let Some(SoundEvent::SoundStopped(stopped)) = engine.events().last() else {
        panic!("a stop was logged: {:?}", engine.events());
    };
    assert_eq!(stopped.emitter, Some(bot));
    assert_eq!(
        engine.events().last().and_then(SoundEvent::emitter),
        Some(bot)
    );
}

#[test]
fn voices_lists_the_playing_sounds_in_play_order() {
    let mut engine = engine(3);
    engine.update(Tick(10));
    let bot = EmitterId(2);
    let music = engine.play(MUSIC, PlayParams::default()).expect("music");
    let shot = engine
        .play(
            SHOT,
            PlayParams::at(Vec3::new(12.0, 0.0, 0.0)).with_emitter(bot),
        )
        .expect("shot");
    let listed: Vec<(SoundHandle, &str, Option<EmitterId>)> = engine
        .voices()
        .map(|voice| (voice.handle, voice.sound, voice.emitter))
        .collect();
    assert_eq!(listed, [(music, MUSIC, None), (shot, SHOT, Some(bot))]);

    let record = last_played(&engine);
    let voice = engine.voice(shot).expect("playing");
    assert_eq!(voice.position, Some(Vec3::new(12.0, 0.0, 0.0)));
    assert_eq!((voice.volume, voice.pan), (record.volume, record.pan));
    assert_eq!(voice.end_tick, record.end_tick);
    assert_eq!(engine.voice(music).map(|voice| voice.end_tick), Some(None));

    // A move is stored at once and heard from the next update.
    engine
        .set_position(shot, Vec3::new(-12.0, 0.0, 0.0))
        .expect("move");
    let moved = engine.voice(shot).expect("playing");
    assert_eq!(
        (moved.position, moved.pan),
        (Some(Vec3::new(-12.0, 0.0, 0.0)), 1.0)
    );
    engine.update(Tick(11));
    assert_eq!(engine.voice(shot).map(|voice| voice.pan), Some(-1.0));

    assert!(engine.stop(music));
    assert!(engine.voice(music).is_none());
    assert_eq!(engine.voices().count(), 1);
}

#[test]
fn playing_3d_voices_follow_the_listener_without_logging() {
    let mut engine = engine(0);
    let shot = engine
        .play(SHOT, PlayParams::at(Vec3::new(10.0, 0.0, 0.0)))
        .expect("shot");
    let before = engine.backend().voice(shot).expect("voice").clone();
    assert_eq!(before.pan, 1.0);

    // Facing +Z, the listener's right is -X: the source is now on the left.
    engine
        .set_listener(&Transform::from_yaw_degrees(180.0))
        .expect("turn");
    engine.update(Tick(1));
    let after = engine.backend().voice(shot).expect("voice");
    assert!((after.pan + 1.0).abs() < 1e-5, "{}", after.pan);
    assert_eq!(after.volume, before.volume, "same distance, same gain");
    assert_eq!(engine.backend().voice_updates(), 1);
    engine.update(Tick(2));
    assert_eq!(
        engine.backend().voice_updates(),
        1,
        "nothing moved, nothing sent"
    );
    assert_eq!(engine.events().len(), 1, "re-spatialization is not logged");
}

#[test]
fn moving_an_emitter_changes_its_gain_from_the_next_update() {
    let mut engine = engine(0);
    let shot = engine
        .play(SHOT, PlayParams::at(Vec3::new(0.0, 0.0, -2.0)))
        .expect("shot");
    let near = engine.backend().voice(shot).expect("voice").volume;
    assert!(
        engine
            .set_position(shot, Vec3::new(0.0, 0.0, -22.0))
            .expect("move")
    );
    assert_eq!(engine.backend().voice(shot).expect("voice").volume, near);
    engine.update(Tick(1));
    let far = engine.backend().voice(shot).expect("voice").volume;
    assert!((far - near * 0.5).abs() < 1e-6, "{near} -> {far}");
    assert!(
        !engine
            .set_position(SoundHandle(77), Vec3::ZERO)
            .expect("valid")
    );
    assert!(engine.set_position(shot, Vec3::NAN).is_err());
}

#[test]
fn sounds_without_3d_settings_ignore_the_position_except_in_the_log() {
    let mut engine = engine(0);
    let position = Vec3::new(30.0, 0.0, 0.0);
    engine.play(STEP, PlayParams::at(position)).expect("step");
    let event = last_played(&engine);
    assert_eq!(event.position, Some(position));
    assert_eq!(
        (event.distance, event.attenuation, event.pan),
        (None, 1.0, 0.0)
    );

    // A 3D sound without a position is heard at the listener.
    engine.play(SHOT, PlayParams::default()).expect("shot");
    let event = last_played(&engine);
    assert_eq!(
        (event.distance, event.attenuation, event.pan),
        (None, 1.0, 0.0)
    );
}

#[test]
fn bus_volume_changes_are_logged_once_and_validated() {
    let mut engine = engine(0);
    engine.update(Tick(4));
    engine.set_bus_volume(Bus::Music, 0.25).expect("volume");
    engine
        .set_bus_volume(Bus::Music, 0.25)
        .expect("unchanged volume");
    assert_eq!(
        engine.events(),
        [SoundEvent::BusVolumeChanged(BusVolumeChanged {
            tick: Tick(4),
            bus: Bus::Music,
            volume: 0.25,
        })]
    );
    assert_eq!(engine.bus_volume(Bus::Music), 0.25);
    assert_eq!(engine.backend().bus_volume(Bus::Music), 0.25);
    assert_eq!(engine.bus_volumes().sfx, 1.0);
    for bad in [-0.1, 4.5, f32::NAN, f32::INFINITY] {
        let err = engine.set_bus_volume(Bus::Sfx, bad).expect_err("invalid");
        assert!(
            matches!(
                err,
                AudioError::InvalidValue {
                    what: "bus volume",
                    ..
                }
            ),
            "{err}"
        );
    }
    assert_eq!(engine.events().len(), 1);
}

#[test]
fn invalid_calls_are_rejected_and_leave_no_trace() {
    let mut engine = engine(0);
    let unknown = engine
        .play("sounds/nope.ron", PlayParams::default())
        .expect_err("unknown");
    assert!(matches!(&unknown, AudioError::UnknownSound(id) if id == "sounds/nope.ron"));
    assert!(
        unknown.to_string().contains("sounds/rifle_shot.ron"),
        "{unknown}"
    );
    let bad_params = [
        ("play volume", PlayParams::default().with_volume(f32::NAN)),
        ("play volume", PlayParams::default().with_volume(-1.0)),
        ("play pitch", PlayParams::default().with_pitch(0.0)),
        (
            "play position",
            PlayParams::at(Vec3::new(f32::NAN, 0.0, 0.0)),
        ),
    ];
    for (what, params) in bad_params {
        let err = engine.play(STEP, params).expect_err("invalid");
        assert!(
            matches!(err, AudioError::InvalidValue { what: w, .. } if w == what),
            "{err}"
        );
    }
    let zero = Transform {
        rotation: Quat::from_xyzw(0.0, 0.0, 0.0, 0.0),
        ..Transform::IDENTITY
    };
    assert!(engine.set_listener(&zero).is_err());
    let nowhere = Transform::from_translation(Vec3::new(0.0, f32::INFINITY, 0.0));
    assert!(engine.set_listener(&nowhere).is_err());
    assert!(engine.events().is_empty());
    assert_eq!(engine.active_voices(), 0);
    // Rejected plays use no handle and no play index: after four rejected STEP plays in tick 0,
    // the valid one still draws with play index 0.
    let handle = engine.play(STEP, PlayParams::default()).expect("play");
    assert_eq!(handle, SoundHandle(1));
    let library = library();
    let step = library.get(STEP).expect("step");
    let volume = |play_index| {
        let key = VariationKey {
            tick: Tick(0),
            emitter: None,
            sound: sound_key(STEP),
            play_index,
        };
        Variation::draw(step, 0, &key).volume
    };
    assert_eq!(last_played(&engine).volume, volume(0));
    assert_ne!(volume(0), volume(4), "the play index changes the draw");
}

#[test]
fn the_listener_is_normalized() {
    let mut engine = engine(0);
    let scaled = Transform {
        rotation: Quat::from_xyzw(0.0, 0.0, 0.0, 2.0),
        scale: Vec3::splat(3.0),
        ..Transform::IDENTITY
    };
    engine.set_listener(&scaled).expect("listener");
    assert_eq!(engine.listener().rotation, Quat::IDENTITY);
    assert_eq!(engine.listener().scale, Vec3::ONE);
}

/// A backend that refuses everything, like a device with no free voice.
struct Refusing;

impl AudioBackend for Refusing {
    fn name(&self) -> &'static str {
        "refusing"
    }

    fn set_clips(&mut self, _: &BTreeMap<AssetPath, Clip>) -> Result<(), BackendError> {
        Ok(())
    }

    fn play(&mut self, sound: &SoundPlayed) -> Result<(), BackendError> {
        Err(BackendError::SoundLimit(sound.bus))
    }

    fn update_voice(&mut self, _: SoundHandle, _: f32, _: f32) -> Result<(), BackendError> {
        Err(BackendError::Rejected("no".into()))
    }

    fn stop(&mut self, _: &SoundStopped) -> Result<(), BackendError> {
        Err(BackendError::Rejected("no".into()))
    }

    fn release(&mut self, _: SoundHandle) {}

    fn set_bus_volume(&mut self, _: &BusVolumeChanged) -> Result<(), BackendError> {
        Err(BackendError::Rejected("no".into()))
    }
}

/// A backend that accepts everything and whose output reports `pending` once, like a device
/// unplugged during the run.
struct Unplugged {
    pending: Vec<BackendError>,
}

impl AudioBackend for Unplugged {
    fn name(&self) -> &'static str {
        "unplugged"
    }

    fn set_clips(&mut self, _: &BTreeMap<AssetPath, Clip>) -> Result<(), BackendError> {
        Ok(())
    }

    fn play(&mut self, _: &SoundPlayed) -> Result<(), BackendError> {
        Ok(())
    }

    fn update_voice(&mut self, _: SoundHandle, _: f32, _: f32) -> Result<(), BackendError> {
        Ok(())
    }

    fn stop(&mut self, _: &SoundStopped) -> Result<(), BackendError> {
        Ok(())
    }

    fn release(&mut self, _: SoundHandle) {}

    fn set_bus_volume(&mut self, _: &BusVolumeChanged) -> Result<(), BackendError> {
        Ok(())
    }

    fn take_errors(&mut self) -> Vec<BackendError> {
        std::mem::take(&mut self.pending)
    }
}

fn unplugged() -> Unplugged {
    Unplugged {
        pending: vec![
            BackendError::Stream("device unplugged".into()),
            BackendError::Stream("stream invalidated".into()),
        ],
    }
}

#[test]
fn stream_errors_are_drained_and_counted_by_update() {
    let mut unplugged_engine = AudioEngine::new(unplugged(), AudioSettings::default());
    unplugged_engine
        .load_clips(&library(), clips())
        .expect("load");
    assert_eq!(unplugged_engine.backend_errors(), 0, "read only by update");
    let log = session(&mut unplugged_engine);
    assert_eq!(unplugged_engine.backend_errors(), 2);
    assert!(unplugged_engine.backend().pending.is_empty(), "drained");
    assert_eq!(
        log,
        session(&mut engine(0)),
        "the log does not depend on the output"
    );

    let mut boxed: Box<dyn AudioBackend> = Box::new(unplugged());
    assert_eq!(boxed.take_errors().len(), 2, "boxed backends forward");
    assert!(
        NullBackend::new().take_errors().is_empty(),
        "none by default"
    );
}

#[test]
fn backend_failures_are_counted_but_change_nothing_else() {
    let mut refusing = AudioEngine::new(Refusing, AudioSettings::default());
    refusing.load_clips(&library(), clips()).expect("load");
    let log = session(&mut refusing);
    assert!(
        refusing.backend_errors() > 50,
        "{}",
        refusing.backend_errors()
    );
    assert_eq!(
        log,
        session(&mut engine(0)),
        "the log does not depend on the backend"
    );
}

fn wav(sample_rate: u32, samples: usize) -> Vec<u8> {
    let data = u32::try_from(samples * 2).expect("small");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for i in 0..samples {
        let sample = i16::try_from(i % 2000).expect("small") - 1000;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

fn write(root: &Path, file: &str, bytes: &[u8]) {
    let full = path(file).to_fs_path(root);
    fs::create_dir_all(full.parent().expect("parent")).expect("dirs");
    fs::write(full, bytes).expect("write");
}

#[test]
fn load_decodes_files_and_reports_missing_or_corrupt_ones() {
    let root = tempfile::tempdir().expect("temp dir");
    for file in ["sounds/music.wav", "sounds/shot_a.wav", "sounds/step.wav"] {
        // 2000 samples at 8 kHz: a quarter of a second, 32 ticks.
        write(root.path(), file, &wav(8000, 2000));
    }
    let mut engine = AudioEngine::new(NullBackend::new(), AudioSettings::default());

    let err = engine
        .load(&library(), root.path())
        .expect_err("shot_b is missing");
    let problems = err.diagnostics();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].file.as_deref(), Some(SHOT));
    assert_eq!(problems[0].field.as_deref(), Some("files[1]"));
    let missing = "`sounds/shot_b.wav` does not exist in the content folder; did you mean \
                   `sounds/shot_a.wav`?";
    assert_eq!(problems[0].found.as_deref(), Some(missing));
    assert!(problems[0].message.contains("sounds/shot_b.wav"));
    assert_eq!(engine.sound_ids().count(), 0, "nothing loaded");

    write(
        root.path(),
        "sounds/shot_b.wav",
        b"RIFF but not really a wave file",
    );
    let err = engine
        .load(&library(), root.path())
        .expect_err("shot_b is corrupt");
    assert_eq!(err.diagnostics()[0].field.as_deref(), Some("files[1]"));
    assert_ne!(err.diagnostics()[0].found.as_deref(), Some(missing));

    write(root.path(), "sounds/shot_b.wav", &wav(8000, 2000));
    engine
        .load(&library(), root.path())
        .expect("everything decodes");
    let ids: Vec<&str> = engine.sound_ids().collect();
    assert_eq!(ids, [MUSIC, SHOT, STEP]);
    assert!(
        FILES
            .iter()
            .all(|file| engine.backend().has_clip(&path(file)))
    );
    engine.play(STEP, PlayParams::default()).expect("play");
    assert_eq!(
        last_played(&engine).end_tick,
        Some(Tick(32)),
        "decoded duration"
    );
}

#[test]
fn file_problems_point_at_the_line_of_the_file_name() {
    let root = tempfile::tempdir().expect("temp dir");
    write(root.path(), "sounds/hit.wav", &wav(8000, 800));
    write(root.path(), "sounds/Shot.wav", &wav(8000, 800));
    write(
        root.path(),
        "sounds/shot.ron",
        b"SoundDef(\n    files: [\n        \"sounds/hit.wav\",\n        \"sounds/shot.wav\",\n    ],\n)",
    );
    let library = SoundLibrary::load_dir(root.path()).expect("valid definitions");
    let mut engine = AudioEngine::new(NullBackend::new(), AudioSettings::default());
    let err = engine
        .load(&library, root.path())
        .expect_err("the case differs");
    let [problem] = err.diagnostics() else {
        panic!("one problem expected: {err:?}");
    };
    assert_eq!(problem.file.as_deref(), Some("sounds/shot.ron"));
    assert_eq!(problem.field.as_deref(), Some("files[1]"));
    assert_eq!((problem.line, problem.column), (Some(4), Some(9)));
    let found = problem.found.as_deref().unwrap_or_default();
    assert!(
        found
            .starts_with("`sounds/shot.wav` differs in letter case from `sounds/Shot.wav` on disk"),
        "{found}"
    );

    // Decoded clips missing from `load_clips` are placed the same way.
    let err = engine
        .load_clips(&library, BTreeMap::new())
        .expect_err("no clips");
    let lines: Vec<Option<u32>> = err.diagnostics().iter().map(|d| d.line).collect();
    assert_eq!(lines, [Some(3), Some(4)]);
}

#[test]
fn a_failed_load_keeps_the_previous_sounds() {
    let mut engine = engine(0);
    let mut broken = library();
    broken.insert(
        path("sounds/broken.ron"),
        SoundDef {
            volume: ValueRange { min: 2.0, max: 1.0 },
            ..SoundDef::new(path("sounds/step.wav"))
        },
    );
    let err = engine.load_clips(&broken, clips()).expect_err("invalid");
    assert_eq!(
        err.diagnostics()[0].file.as_deref(),
        Some("sounds/broken.ron")
    );
    assert_eq!(err.diagnostics()[0].field.as_deref(), Some("volume"));
    let root = tempfile::tempdir().expect("temp dir");
    assert!(
        engine.load(&broken, root.path()).is_err(),
        "validated before decoding"
    );
    assert_eq!(engine.sound_ids().count(), 3);
    engine
        .play(STEP, PlayParams::default())
        .expect("still playable");
}

#[test]
fn load_clips_needs_every_used_file_with_audio() {
    let mut engine = AudioEngine::new(NullBackend::new(), AudioSettings::default());
    let mut clips = clips();
    clips.remove(&path("sounds/step.wav"));
    clips.insert(path("sounds/music.wav"), Clip::from_mono(8000, &[]));
    clips.insert(path("sounds/shot_b.wav"), Clip::from_mono(0, &[0.0; 10]));
    clips.insert(path("sounds/unused.wav"), Clip::from_mono(8000, &[0.0; 10]));
    let err = engine
        .load_clips(&library(), clips)
        .expect_err("incomplete");
    let found: Vec<(&str, &str)> = err
        .diagnostics()
        .iter()
        .map(|d| {
            (
                d.file.as_deref().unwrap_or("?"),
                d.found.as_deref().unwrap_or("?"),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (MUSIC, "the file contains no audio"),
            (SHOT, "the audio has no sample rate"),
            (STEP, "no decoded audio was given for this file"),
        ]
    );

    let mut extra = self::clips();
    extra.insert(path("sounds/unused.wav"), Clip::from_mono(8000, &[0.0; 10]));
    engine.load_clips(&library(), extra).expect("load");
    assert!(
        !engine.backend().has_clip(&path("sounds/unused.wav")),
        "unused clips are dropped"
    );
}

#[test]
fn take_events_drains_the_log() {
    let mut engine = engine(0);
    engine.play(STEP, PlayParams::default()).expect("play");
    assert_eq!(engine.take_events().len(), 1);
    assert!(engine.events().is_empty());
    engine.play(STEP, PlayParams::default()).expect("play");
    assert_eq!(engine.events().len(), 1);
}

#[test]
fn boxed_engines_and_settings() {
    let mut engine = AudioEngine::null(AudioSettings::default());
    engine.load_clips(&library(), clips()).expect("load");
    engine.play(STEP, PlayParams::default()).expect("play");
    assert_eq!(engine.backend().name(), "null");
    let debug = format!("{engine:?}");
    assert!(
        debug.contains("AudioEngine") && debug.contains("null"),
        "{debug}"
    );
    assert_eq!(engine.settings().tick_rate, TickRate::DEFAULT);

    let backend = device_or_null();
    assert!(["kira", "null"].contains(&backend.name()));

    let params: PlayParams =
        serde_json::from_str(r#"{"emitter": 4, "position": [1.0, 2.0, 3.0]}"#).expect("json");
    assert_eq!(
        params,
        PlayParams::at(Vec3::new(1.0, 2.0, 3.0)).with_emitter(EmitterId(4))
    );
}

#[test]
fn new_settings_apply_from_the_next_play() {
    let mut engine = engine(1);
    engine.update(Tick(10));
    let before = engine.play(STEP, PlayParams::default()).expect("play");
    let slower = AudioSettings {
        seed: 2,
        tick_rate: TickRate::new(64).expect("valid rate"),
    };
    engine.set_settings(slower);
    assert_eq!(*engine.settings(), slower);
    engine.play(STEP, PlayParams::default()).expect("play");
    let [first, second] = &played(engine.events())[..] else {
        panic!("two plays: {:?}", engine.events());
    };
    // Half a second lasts 64 ticks at 128 Hz and 32 at 64 Hz; the first voice keeps its end.
    assert_eq!(
        (first.end_tick, second.end_tick),
        (Some(Tick(74)), Some(Tick(42)))
    );
    assert_eq!(
        engine.voice(before).and_then(|voice| voice.end_tick),
        Some(Tick(74))
    );
    let seeded = |seed: u64| {
        let mut alone = self::engine(seed);
        alone.update(Tick(10));
        alone.play(STEP, PlayParams::default()).expect("play");
        alone.play(STEP, PlayParams::default()).expect("play");
        played(alone.events())[1].volume
    };
    assert_eq!(
        second.volume,
        seeded(2),
        "the second play draws with the new seed"
    );
    assert_ne!(seeded(1), seeded(2));
}

#[test]
fn every_engine_has_its_own_instance_number() {
    let first = AudioEngine::null(AudioSettings::default());
    let second = AudioEngine::new(NullBackend::new(), AudioSettings::default());
    assert_ne!(first.instance(), second.instance());
    assert_eq!(first.instance(), first.instance());
}

#[test]
fn engines_and_backends_can_live_in_shared_resources() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<AudioEngine>();
    send_sync::<AudioEngine<NullBackend>>();
    #[cfg(feature = "audio-device")]
    send_sync::<crate::KiraBackend>();
}
