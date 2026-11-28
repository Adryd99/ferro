//! End-to-end headless run through the public API: a content folder with `sounds/*.ron` and
//! audio files, 200 ticks on the null backend, `out/events.jsonl` written and checked — "the
//! shot was played at tick 120" verified without hearing it (design §8, §9).

use std::fs;
use std::io::Write;
use std::path::Path;

use ferro_audio::SoundLibrary;
use ferro_audio::{AudioEngine, AudioSettings, Bus, EmitterId, NullBackend, PlayParams};
use ferro_core::math::Vec3;
use ferro_core::{Tick, Transform};
use serde_json::{Value, json};

const BOT: EmitterId = EmitterId(2);

/// A mono 16-bit PCM WAV file with a quiet sawtooth.
fn wav(sample_rate: u32, samples: u32) -> Vec<u8> {
    let data = samples * 2;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // size of the fmt chunk
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // bytes per second
    bytes.extend_from_slice(&2u16.to_le_bytes()); // bytes per frame
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for i in 0..samples {
        let sample = i16::try_from(i % 200).expect("small") * 10 - 1000;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

fn write(root: &Path, file: &str, bytes: &[u8]) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("parent")).expect("create folders");
    fs::write(path, bytes).expect("write");
}

/// The content folder of a tiny game: a 3D rifle shot with two variations, a hit marker on the
/// voice bus and a looping ambience on the music bus.
fn content(root: &Path) {
    write(
        root,
        "sounds/weapons/rifle_shot.ron",
        br#"// Bot rifle: heard in 3D, never twice the same.
SoundDef(
    files: ["sounds/weapons/rifle_01.wav", "sounds/weapons/rifle_02.wav"],
    volume: (0.85, 1.0),
    pitch: (0.95, 1.05),
    spatial: (min_distance: 2.0, max_distance: 60.0, rolloff: Inverse),
)
"#,
    );
    write(
        root,
        "sounds/hit.ron",
        br#"SoundDef(files: ["sounds/hit.wav"], bus: Voice)"#,
    );
    write(
        root,
        "sounds/ambience.ron",
        br#"SoundDef(files: ["sounds/ambience.wav"], bus: Music, volume: (0.3, 0.3), looping: true)"#,
    );
    // 0.5 s and 0.6 s at 22.05 kHz, 0.1 s, 2 s at 8 kHz.
    write(root, "sounds/weapons/rifle_01.wav", &wav(22_050, 11_025));
    write(root, "sounds/weapons/rifle_02.wav", &wav(22_050, 13_230));
    write(root, "sounds/hit.wav", &wav(22_050, 2_205));
    write(root, "sounds/ambience.wav", &wav(8_000, 16_000));
}

/// Runs the scenario and writes `out/events.jsonl`; returns its text and the engine.
fn run(content_root: &Path, out: &Path) -> (String, AudioEngine<NullBackend>) {
    let library = SoundLibrary::load_dir(content_root).expect("valid sound definitions");
    let settings = AudioSettings {
        seed: 7,
        ..AudioSettings::default()
    };
    let mut engine = AudioEngine::new(NullBackend::new(), settings);
    engine
        .load(&library, content_root)
        .expect("audio files decode");

    let player = Transform::from_translation(Vec3::new(0.0, 1.7, 0.0));
    let bot = Vec3::new(6.0, 1.7, -8.0); // 10 m away, ahead and to the right
    fs::create_dir_all(out).expect("out folder");
    let mut log = fs::File::create(out.join("events.jsonl")).expect("events.jsonl");
    let mut ambience = None;
    for tick in 0..200 {
        engine.update(Tick(tick));
        engine.set_listener(&player).expect("listener");
        match tick {
            0 => {
                engine.set_bus_volume(Bus::Music, 0.5).expect("volume");
                let id = "sounds/ambience.ron";
                ambience = Some(engine.play(id, PlayParams::default()).expect("ambience"));
            }
            120 => {
                let shot = PlayParams::at(bot).with_emitter(BOT);
                engine
                    .play("sounds/weapons/rifle_shot.ron", shot)
                    .expect("shot");
            }
            122 => {
                engine
                    .play("sounds/hit.ron", PlayParams::default())
                    .expect("hit");
            }
            190 => assert!(engine.stop(ambience.expect("ambience handle"))),
            _ => {}
        }
        for event in engine.take_events() {
            let line = serde_json::to_string(&event).expect("serializable event");
            writeln!(log, "{line}").expect("write events.jsonl");
        }
    }
    drop(log);
    let text = fs::read_to_string(out.join("events.jsonl")).expect("read events.jsonl");
    (text, engine)
}

#[test]
fn the_shot_is_logged_at_tick_120_with_its_3d_values() {
    let dir = tempfile::tempdir().expect("temp dir");
    let content_root = dir.path().join("content");
    content(&content_root);
    let (text, engine) = run(&content_root, &dir.path().join("out"));

    let events: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
        .collect();
    let kinds: Vec<&str> = events
        .iter()
        .map(|event| event["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(
        kinds,
        [
            "bus_volume_changed",
            "sound_played",
            "sound_played",
            "sound_played",
            "sound_stopped"
        ]
    );

    let shot = &events[2];
    assert_eq!(shot["tick"], 120);
    assert_eq!(shot["sound"], "sounds/weapons/rifle_shot.ron");
    assert_eq!(shot["emitter"], BOT.0);
    assert_eq!(shot["bus"], "Sfx");
    assert_eq!(shot["position"], json!([6.0, 1.7, -8.0]));
    let number = |key: &str| {
        shot[key]
            .as_f64()
            .unwrap_or_else(|| panic!("no number `{key}` in {shot}"))
    };
    assert!((number("distance") - 10.0).abs() < 1e-6);
    assert!((number("pan") - 0.6).abs() < 1e-6, "ahead and to the right");
    // Inverse rolloff between 2 m and 60 m, at 10 m.
    let floor = 2.0 / 60.0;
    let attenuation = (0.2 - floor) / (1.0 - floor);
    assert!((number("attenuation") - attenuation).abs() < 1e-6);
    assert!((0.85..1.0).contains(&(number("volume") / attenuation)));
    // The log prints the shortest f32 text, which parses back to the same f32.
    let pitch = f64::from(number("pitch") as f32);
    assert!((0.95..1.05).contains(&pitch));
    let file = shot["file"].as_str().expect("file");
    let seconds = match file {
        "sounds/weapons/rifle_01.wav" => 0.5,
        "sounds/weapons/rifle_02.wav" => 0.6,
        other => panic!("unexpected variation {other}"),
    };
    let ticks = (seconds / pitch * 128.0).ceil();
    assert_eq!(shot["end_tick"].as_f64(), Some(120.0 + ticks));

    let hit = &events[3];
    assert_eq!(
        (hit["tick"].as_u64(), hit["bus"].as_str()),
        (Some(122), Some("Voice"))
    );
    assert!(hit.get("position").is_none() && hit.get("distance").is_none());
    let ambience = &events[1];
    assert_eq!(ambience["looping"], true);
    assert!(ambience.get("end_tick").is_none());
    assert_eq!(events[4]["tick"], 190);
    assert_eq!(events[4]["handle"], ambience["handle"]);

    // The null backend received exactly the records the log holds.
    let received: Vec<String> = engine
        .backend()
        .events()
        .iter()
        .map(|event| serde_json::to_string(event).expect("json"))
        .collect();
    assert_eq!(received.join("\n") + "\n", text);
}

#[test]
fn two_runs_write_byte_identical_logs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let content_root = dir.path().join("content");
    content(&content_root);
    let (first, _) = run(&content_root, &dir.path().join("out_a"));
    let (second, _) = run(&content_root, &dir.path().join("out_b"));
    assert_eq!(first, second);
}

#[test]
fn broken_content_is_reported_with_files_and_lines() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "sounds/bad.ron",
        b"SoundDef(\n    files: [\"sounds/missing.wav\"],\n    pitch: (-2.0, 2.0),\n)",
    );
    let err = SoundLibrary::load_dir(root).expect_err("invalid pitch");
    let problem = &err.diagnostics()[0];
    assert_eq!(problem.file.as_deref(), Some("sounds/bad.ron"));
    assert_eq!(
        (problem.line, problem.field.as_deref()),
        (Some(3), Some("pitch"))
    );
    let json = serde_json::to_value(problem).expect("diagnostics are JSON for the CLI");
    assert_eq!(json["severity"], "error");

    write(
        root,
        "sounds/bad.ron",
        br#"SoundDef(files: ["sounds/missing.wav"])"#,
    );
    let library = SoundLibrary::load_dir(root).expect("valid definitions");
    let mut engine = AudioEngine::new(NullBackend::new(), AudioSettings::default());
    let err = engine.load(&library, root).expect_err("missing file");
    let problem = &err.diagnostics()[0];
    assert_eq!(problem.file.as_deref(), Some("sounds/bad.ron"));
    assert_eq!(problem.field.as_deref(), Some("files[0]"));
    // The string `"sounds/missing.wav"` starts at line 1, column 18 of the definition.
    assert_eq!((problem.line, problem.column), (Some(1), Some(18)));
    assert!(err.to_string().contains("sounds/missing.wav"), "{err}");
}
