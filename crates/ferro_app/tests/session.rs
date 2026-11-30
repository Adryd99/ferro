//! The window session without a window (ADR-0112): a fake clock, fake input events and a fake
//! GPU drive [`Session`] through ticks, pauses, menus, settings, the HUD, recording, run files
//! and hot reload. No test opens a window.

use std::fs;
use std::num::NonZeroU64;
use std::path::Path;
use std::time::Duration;

use ferro_app::gameplay::Shot;
use ferro_app::render::{CameraChoice, ExtractError, RenderBackend};
use ferro_app::session::{
    FrameTimings, PlayerSettings, Session, SessionError, SessionInput, SessionOptions,
    default_recording,
};
use ferro_app::{
    EngineInput, EngineOptions, Game, MetricsEntry, Replay, RunOptions, TickHash, run_headless,
};
use ferro_assets::{MeshData, TextureData};
use ferro_audio::{AudioEngine, Bus};
use ferro_core::{AssetPath, ContentRoot, Tick};
use ferro_input::{
    InputFrame, InputRecording, Key, LookSettings, MouseButton, RawInput, Sensitivity,
    SensitivitySetting,
};
use ferro_render::{
    EnvironmentHandle, Lut3d, LutHandle, MaterialDesc, MaterialHandle, MeshHandle, ParticleAssets,
    ParticleEffect, ParticleEffectHandle, ProbeGrid, ProbeGridHandle, RenderError, RenderSettings,
    TextureHandle, Tonemapper,
};
use ferro_ui::ScreenSize;

/// A game with no components or systems of its own.
const GAME: Game = Game {
    name: "session_test",
    description: "the engine's content and subsystems alone",
    content_dir: "unused: the tests pass their own content root",
    setup: |_| {},
};

/// A floor, a player whose eye is the primary camera, and an overview camera.
const RANGE: &str = r#"Scene(
    seed: 5,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0), scale: (20, 1, 20)),
         components: {
             "Collider": (shape: Box(half_extents: (10, 0.5, 10))),
             "MeshRenderer": (primitive: Cube, material: "materials/grey.ron"),
         }),
        (name: "player", prefab: "prefabs/player.ron"),
        (name: "cam_overview", components: { "Camera": () },
         transform: (pos: (0, 10, 10), pitch_deg: -45)),
    ],
)
"#;

const PLAYER: &str = r#"Prefab(
    components: {
        "CharacterController": (),
        "InputControlled": (),
        "ViewAngles": (yaw: 0, pitch: 0),
    },
    children: [
        (name: "eye", transform: (pos: (0, 1.6, 0)), components: { "Camera": (primary: true) }),
    ],
)
"#;

const GREY: &str = "Material(model: StandardPbr, albedo_tint: (0.5, 0.5, 0.5))\n";

/// A player that shoots from its eye (the gameplay of ADR-0120, ADR-0121), on a floor.
const SHOOTER: &str = r#"Prefab(
    components: {
        "CharacterController": (),
        "InputControlled": (),
        "ViewAngles": (yaw: 0, pitch: 0),
        "Hitscan": (range_m: 100.0, eye_height: 1.6),
    },
    children: [
        (name: "eye", transform: (pos: (0, 1.6, 0)),
         components: { "Eye": (), "Camera": (primary: true) }),
    ],
)
"#;

const SHOOTING: &str = r#"Scene(
    seed: 5,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0), scale: (40, 1, 40)),
         components: { "Collider": (shape: Box(half_extents: (20, 0.5, 20))) }),
        (name: "player", prefab: "prefabs/shooter.ron"),
    ],
)
"#;

const HUD: &str = r#"Screen(nodes: [
    Text(id: "tick", text: Bind(key: "SimTime.tick", format: "tick {}")),
    Text(id: "yaw", text: Bind(key: "player.ViewAngles.yaw", format: "yaw {:.1}")),
    Text(id: "fov", text: Bind(key: "settings.fov", format: "fov {:.0}")),
    Text(id: "paused", text: Literal("PAUSED"), visible: "run.paused"),
    Text(id: "missing", text: Bind(key: "player.Health.max")),
])
"#;

/// One tick at 128 Hz.
const TICK_NS: u64 = 7_812_500;

/// The clock time of `ticks` ticks (fractions allowed) after `start`.
fn at(start: Duration, ticks: f64) -> Duration {
    start + Duration::from_nanos((ticks * TICK_NS as f64).round() as u64)
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn path(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("a content path")
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    fs::write(path, text).expect("write");
}

/// The test range in a temporary content folder.
fn content() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("folder");
    for (file, text) in [
        ("scenes/range.ron", RANGE),
        ("prefabs/player.ron", PLAYER),
        ("materials/grey.ron", GREY),
        ("ui/hud.ron", HUD),
    ] {
        write(dir.path(), file, text);
    }
    dir
}

fn options() -> SessionOptions {
    SessionOptions::new(path("scenes/range.ron"))
}

fn start(dir: &Path, options: SessionOptions) -> Session {
    Session::start(GAME, ContentRoot::new(dir), options).unwrap_or_else(|error| panic!("{error}"))
}

/// The frames of a session one after the other: advance, extract, overlay, presented.
fn frame(session: &mut Session, gpu: &mut FakeGpu, now: Duration) -> u32 {
    let advance = session.advance(now).expect("advance");
    session.extract(gpu).expect("a frame");
    session.overlay(ScreenSize::new(1280, 720));
    session
        .presented(FrameTimings::default(), None)
        .expect("metrics");
    advance.ticks
}

fn raw(input: RawInput) -> SessionInput {
    SessionInput::Raw(input)
}

fn key(name: Key) -> SessionInput {
    raw(RawInput::key_down(name))
}

/// Records uploads; materials are kept to check hot reload.
#[derive(Debug, Default)]
struct FakeGpu {
    meshes: usize,
    textures: usize,
    materials: Vec<MaterialDesc>,
    updates: Vec<(MaterialHandle, MaterialDesc)>,
    environments: usize,
    luts: usize,
    effects: usize,
    probe_grids: usize,
}

/// A handle with index `index` (handles serialize as plain integers, ADR-0020).
fn handle<T: serde::de::DeserializeOwned>(index: usize) -> T {
    serde_json::from_value(serde_json::json!(index)).expect("handles are integers")
}

impl RenderBackend for FakeGpu {
    fn add_mesh(&mut self, _label: &str, _mesh: &MeshData) -> Result<MeshHandle, RenderError> {
        self.meshes += 1;
        Ok(handle(self.meshes - 1))
    }

    fn add_texture(
        &mut self,
        _label: &str,
        _texture: &TextureData,
    ) -> Result<TextureHandle, RenderError> {
        self.textures += 1;
        Ok(handle(self.textures - 1))
    }

    fn add_material(
        &mut self,
        _label: &str,
        desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        self.materials.push(desc.clone());
        Ok(handle(self.materials.len() - 1))
    }

    fn update_material(
        &mut self,
        handle: MaterialHandle,
        desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        self.updates.push((handle, desc.clone()));
        Ok(())
    }

    fn add_environment(
        &mut self,
        _label: &str,
        _image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError> {
        self.environments += 1;
        Ok(handle(self.environments - 1))
    }

    fn add_lut(&mut self, _label: &str, _lut: &Lut3d) -> Result<LutHandle, RenderError> {
        self.luts += 1;
        Ok(handle(self.luts - 1))
    }

    fn add_particle_effect(
        &mut self,
        _label: &str,
        _effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError> {
        self.effects += 1;
        Ok(handle(self.effects - 1))
    }

    fn update_particle_effect(
        &mut self,
        _handle: ParticleEffectHandle,
        _effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<(), RenderError> {
        Ok(())
    }

    fn add_probe_grid(
        &mut self,
        _label: &str,
        _grid: &ProbeGrid,
    ) -> Result<ProbeGridHandle, RenderError> {
        self.probe_grids += 1;
        Ok(handle(self.probe_grids - 1))
    }
}

#[test]
fn ticks_follow_the_clock_with_the_catch_up_limit() {
    let dir = content();
    let mut session = start(dir.path(), options());
    let mut gpu = FakeGpu::default();
    let t0 = ms(1_500);
    assert_eq!(
        frame(&mut session, &mut gpu, t0),
        0,
        "the first frame starts the clock"
    );
    assert_eq!(frame(&mut session, &mut gpu, at(t0, 0.5)), 0);
    assert!((session.request().alpha - 0.5).abs() < 1e-6);
    assert_eq!(frame(&mut session, &mut gpu, at(t0, 3.25)), 3);
    assert_eq!(session.app().current_tick(), Tick(3));
    // A 100 ms hitch: 12.8 ticks more than the 0.25 left, 8 run and 5 dropped.
    let advance = session.advance(at(t0, 3.25) + ms(100)).expect("advance");
    assert_eq!((advance.ticks, advance.dropped), (8, 5));
    assert_eq!(session.app().current_tick(), Tick(11));
    let report = session.finish().expect("finish");
    assert_eq!(report.run.completed_ticks, 11);
    assert_eq!(report.frames, 3);
}

#[test]
fn events_reach_the_tick_of_their_time_with_their_sub_tick_sample() {
    let dir = content();
    let recording = dir.path().join("out/walk.input.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(recording.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    let t0 = ms(1_000);
    frame(&mut session, &mut gpu, t0);
    // Tick 0 covers [0, 7.8125) ms of game time, tick 1 [7.8125, 15.625).
    session.input(t0 + ms(2), key(Key::KeyW));
    session.input(t0 + ms(10), raw(RawInput::motion(8.0, -2.0)));
    session.input(t0 + ms(12), raw(RawInput::mouse_down(MouseButton::Left)));
    session.input(t0 + ms(13), raw(RawInput::mouse_up(MouseButton::Left)));
    assert_eq!(frame(&mut session, &mut gpu, t0 + ms(16)), 2);
    session.input(t0 + ms(17), raw(RawInput::key_up(Key::KeyW)));
    assert_eq!(frame(&mut session, &mut gpu, t0 + ms(24)), 1);
    let report = session.finish().expect("finish");
    let saved = report.recording.expect("recorded");
    assert_eq!((saved.ticks, saved.stopped.as_deref()), (3, None));
    assert_eq!(saved.file, recording);

    let recording = InputRecording::load(&recording).expect("a valid recording");
    let frame = |tick| recording.frame(Tick(tick)).expect("a frame");
    let first: InputFrame = frame(0);
    assert_eq!(first.axis("MoveForward"), 1.0);
    let shot = frame(1);
    assert_eq!(shot.presses.len(), 1);
    let press = &shot.presses[0];
    assert_eq!(press.action, "Fire");
    assert!((press.at - 4.1875 / 7.8125).abs() < 1e-5, "{}", press.at);
    assert_eq!(press.mouse, [8.0, -2.0], "the motion before the click");
    // On screen was the frame drawn before tick 0 (alpha 0): two ticks behind tick 1.
    assert_eq!((press.ticks_behind, press.alpha), (2, 0.0));
    assert!(shot.released.contains("Fire"));
    assert_eq!(shot.mouse, [8.0, -2.0]);
    assert_eq!(frame(2).axis("MoveForward"), 0.0, "released during tick 2");
}

#[test]
fn a_recorded_session_replays_headless_with_the_same_hashes() {
    let dir = content();
    let out = dir.path().join("out/live");
    let file = dir.path().join("out/session.input.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            out_dir: Some(out.clone()),
            hash_every: NonZeroU64::new(1),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    let t0 = ms(200);
    frame(&mut session, &mut gpu, t0);
    let mut now = t0;
    for step in 0..40u64 {
        // Walk forward, turn, click now and then, at times that fall inside ticks.
        now += Duration::from_micros(4_100 + 300 * (step % 5));
        match step % 10 {
            1 => session.input(now, key(Key::KeyW)),
            3 => session.input(now, raw(RawInput::motion(-35.0, 4.0))),
            5 => session.input(now, raw(RawInput::mouse_down(MouseButton::Left))),
            6 => session.input(now, raw(RawInput::mouse_up(MouseButton::Left))),
            8 => session.input(now, raw(RawInput::key_up(Key::KeyW))),
            _ => session.input(now, raw(RawInput::motion(2.5, 0.0))),
        }
        now += ms(1);
        frame(&mut session, &mut gpu, now);
    }
    let report = session.finish().expect("finish");
    let ticks = report.run.completed_ticks;
    assert!(ticks > 20, "{ticks} ticks");
    let player_turned = report.recording.expect("recorded").ticks;
    assert_eq!(player_turned, ticks);

    let text = fs::read_to_string(&file).expect("the recording");
    let replay = Replay::parse(text, "session.input.ron").expect("valid");
    let mut app = GAME
        .scene_app_with(
            &ContentRoot::new(dir.path()),
            &path("scenes/range.ron"),
            None,
            EngineOptions {
                input: EngineInput::Replay(replay),
                ..EngineOptions::default()
            },
        )
        .expect("the replay app")
        .app;
    let replayed = run_headless(
        &mut app,
        &RunOptions {
            ticks,
            hash_every: NonZeroU64::new(1),
            out_dir: Some(dir.path().join("out/replay")),
            ..RunOptions::default()
        },
    )
    .expect("replay");
    let hashes = |dir: &Path| -> Vec<TickHash> {
        fs::read_to_string(dir.join("hashes.jsonl"))
            .expect("hashes")
            .lines()
            .map(|line| serde_json::from_str(line).expect("a hash line"))
            .collect()
    };
    let live = hashes(&out);
    assert_eq!(live.len() as u64, ticks);
    assert_eq!(live, hashes(&dir.path().join("out/replay")), "tick by tick");
    assert_eq!(replayed.final_hash, report.run.final_hash);
    // The player really moved and turned.
    let world = app.world();
    let player = world.find_by_name("player").expect("player");
    let view = world.get::<ferro_input::ViewAngles>(player).expect("view");
    assert!(view.yaw != 0.0, "turned: {view:?}");
}

#[test]
fn the_run_files_have_tick_lines_then_frame_lines() {
    let dir = content();
    let out = dir.path().join("out");
    let mut session = start(
        dir.path(),
        SessionOptions {
            out_dir: Some(out.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    let t0 = ms(10);
    frame(&mut session, &mut gpu, t0);
    frame(&mut session, &mut gpu, at(t0, 2.5));
    frame(&mut session, &mut gpu, at(t0, 2.75));
    let report = session.finish().expect("finish");
    assert_eq!(report.run.ticks, 2, "the ticks that ran");
    assert!(report.run.completed);
    assert_eq!(report.run.hashes.len(), 1, "the last tick, at the end");
    assert_eq!(report.run.hashes[0].tick, Tick(1));
    let entries: Vec<MetricsEntry> = fs::read_to_string(out.join("metrics.jsonl"))
        .expect("metrics")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a metrics line"))
        .collect();
    let kinds: Vec<String> = entries
        .iter()
        .map(|entry| match entry {
            MetricsEntry::Frame(frame) => format!("frame {} (tick {})", frame.frame, frame.tick.0),
            MetricsEntry::Tick(tick) => format!("tick {}", tick.tick.0),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "frame 0 (tick 0)",
            "tick 0",
            "tick 1",
            "frame 1 (tick 2)",
            "frame 2 (tick 2)"
        ]
    );
    let MetricsEntry::Frame(second) = &entries[3] else {
        panic!("a frame line");
    };
    assert_eq!((second.ticks, second.dropped), (2, 0));
    assert!((second.alpha - 0.5).abs() < 1e-6);
    for file in ["events.jsonl", "hashes.jsonl", "run.json", "snapshot.json"] {
        assert!(out.join(file).is_file(), "{file}");
    }
    assert!(
        fs::read_to_string(out.join("events.jsonl"))
            .expect("events")
            .starts_with(r#"{"tick":0,"#)
    );
}

#[test]
fn esc_pauses_without_ticks_or_catch_up_and_releases_what_was_held() {
    let dir = content();
    let mut session = start(dir.path(), options());
    let mut gpu = FakeGpu::default();
    let t0 = ms(0);
    frame(&mut session, &mut gpu, t0);
    session.input(at(t0, 0.2), key(Key::KeyW));
    frame(&mut session, &mut gpu, at(t0, 1.5));
    assert_eq!(
        session.world().resource::<InputFrame>().axis("MoveForward"),
        1.0
    );
    assert!(session.wants_cursor_grab());
    session.input(at(t0, 1.6), key(Key::Escape));
    assert!(session.is_paused());
    assert!(!session.wants_cursor_grab(), "the cursor is free in menus");
    assert_eq!(session.menus().current(), Some("pause"));
    let draw = session.overlay(ScreenSize::new(1280, 720));
    let texts: Vec<&str> = draw.texts().map(|text| text.text.as_str()).collect();
    assert!(texts.contains(&"RESUME"), "{texts:?}");
    assert!(texts.contains(&"PAUSED"), "{texts:?}");
    // Ten seconds in the menu: nothing runs.
    for second in 1..=10 {
        assert_eq!(
            frame(&mut session, &mut gpu, at(t0, 1.6) + ms(second * 1_000)),
            0
        );
    }
    // W released while paused, then RESUME (the focused first button).
    session.input(at(t0, 1.6) + ms(10_000), raw(RawInput::key_up(Key::KeyW)));
    session.input(at(t0, 1.6) + ms(10_001), key(Key::Enter));
    assert!(!session.is_paused());
    let resumed = at(t0, 1.6) + ms(10_001);
    // The open tick (from 1.0) had 0.6 of a tick: 0.4 more runs exactly one tick.
    assert_eq!(frame(&mut session, &mut gpu, at(resumed, 0.4)), 1);
    assert_eq!(
        session.world().resource::<InputFrame>().axis("MoveForward"),
        0.0,
        "the pause released W"
    );
    assert_eq!(session.app().current_tick(), Tick(2));
}

#[test]
fn a_focus_loss_pauses_and_focus_alone_does_not_resume() {
    let dir = content();
    let mut session = start(dir.path(), options());
    let t0 = ms(0);
    session.advance(t0).expect("advance");
    session.input(ms(3), SessionInput::Focus(false));
    assert!(session.is_paused() && !session.wants_cursor_grab());
    session.input(ms(4), SessionInput::Focus(true));
    assert!(session.is_paused(), "the player resumes from the menu");
    session.input(ms(5), key(Key::Escape));
    assert!(!session.is_paused(), "Esc on the pause menu resumes");
    assert!(session.wants_cursor_grab());
    session.input(ms(6), SessionInput::Close);
    assert!(session.should_quit() && !session.wants_cursor_grab());
}

#[test]
fn the_settings_menu_changes_what_the_session_uses() {
    let dir = content();
    let mut session = start(dir.path(), options());
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    let mut now = ms(1);
    let mut press = |session: &mut Session, name: Key| {
        now += ms(1);
        session.input(now, key(name));
    };
    press(&mut session, Key::Escape);
    press(&mut session, Key::ArrowDown); // SETTINGS
    press(&mut session, Key::Enter);
    assert_eq!(session.menus().current(), Some("settings"));
    // The engine's settings menu: sensitivity, fov, volume, resolution, frame cap, back.
    press(&mut session, Key::ArrowRight);
    assert_eq!(
        session.settings().sensitivity,
        SensitivitySetting::Valorant(0.41),
        "one step up from Valorant 0.4"
    );
    assert_eq!(
        session.world().resource::<LookSettings>().sensitivity,
        Sensitivity::default(),
        "the world plays on with its look settings: they change from the next world (ADR-0176)"
    );
    press(&mut session, Key::ArrowDown);
    press(&mut session, Key::ArrowRight);
    assert_eq!(
        session.request().fov_y_degrees,
        Some(71.0),
        "from the camera's 70"
    );
    press(&mut session, Key::ArrowDown);
    press(&mut session, Key::ArrowLeft);
    let volume = session
        .world()
        .resource::<AudioEngine>()
        .bus_volume(Bus::Master);
    assert!((volume - 0.95).abs() < 1e-6, "{volume}");
    press(&mut session, Key::ArrowDown);
    press(&mut session, Key::ArrowRight);
    assert!(
        session.notices().contains("settings"),
        "the resolution is not a setting of the runner"
    );
    press(&mut session, Key::ArrowDown);
    press(&mut session, Key::ArrowRight);
    assert_eq!(session.frame_limiter().cap(), 60);
    assert!(
        !session.notices().contains("settings"),
        "solved by a valid change"
    );
    press(&mut session, Key::ArrowDown); // BACK
    press(&mut session, Key::Enter);
    assert_eq!(session.menus().current(), Some("pause"));
    press(&mut session, Key::Escape);
    assert!(!session.is_paused());
    let draw = session.overlay(ScreenSize::new(1280, 720));
    let fov: Vec<&str> = draw
        .texts_of("fov")
        .map(|text| text.text.as_str())
        .collect();
    assert_eq!(fov, ["fov 71"]);
}

#[test]
fn vsync_changes_reach_the_window_once() {
    let dir = content();
    write(
        dir.path(),
        "ui/settings.ron",
        r#"Screen(menu: (items: [
            Choice(id: "vsync", label: "VSYNC", key: "settings.vsync",
                   options: [(label: "ON", value: Bool(true)), (label: "OFF", value: Bool(false))]),
        ]))"#,
    );
    let mut session = start(dir.path(), options());
    session.advance(ms(0)).expect("advance");
    assert_eq!(session.take_vsync_change(), None);
    for (time, name) in [
        (1, Key::Escape),
        (2, Key::ArrowDown),
        (3, Key::Enter),
        (4, Key::Enter),
    ] {
        session.input(ms(time), key(name));
    }
    assert_eq!(session.menus().current(), Some("settings"));
    assert_eq!(session.take_vsync_change(), Some(false));
    assert_eq!(session.take_vsync_change(), None, "once");
    assert!(!session.settings().vsync);
}

#[test]
fn the_hud_reads_the_world_and_the_runner() {
    let dir = content();
    let mut session = start(dir.path(), options());
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    frame(&mut session, &mut gpu, at(ms(0), 3.5));
    let draw = session.overlay(ScreenSize::new(1920, 1080));
    let text = |id: &str| -> Vec<String> { draw.texts_of(id).map(|t| t.text.clone()).collect() };
    assert_eq!(text("tick"), ["tick 3"]);
    assert_eq!(text("yaw"), ["yaw 0.0"]);
    assert_eq!(
        text("fov"),
        ["fov 70"],
        "the camera's own without the setting"
    );
    assert!(text("paused").is_empty(), "visible only while paused");
    assert_eq!(text("missing"), ["--"]);
    assert_eq!(draw.missing_values, ["player.Health.max"]);
}

#[test]
fn the_camera_on_the_player_follows_the_mouse_between_ticks() {
    let dir = content();
    let mut session = start(
        dir.path(),
        SessionOptions {
            settings: PlayerSettings {
                fov: Some(90.0),
                ..PlayerSettings::default()
            },
            ..options()
        },
    );
    session.advance(ms(0)).expect("advance");
    // 1000 counts to the right at 0.028 degrees per count: 28 degrees, before any tick.
    session.input(ms(2), raw(RawInput::motion(1000.0, 0.0)));
    session.advance(ms(3)).expect("advance");
    assert_eq!(session.app().current_tick(), Tick(0));
    let request = session.request();
    assert_eq!(request.fov_y_degrees, Some(90.0));
    let rotation = request.rotation.expect("the eye is attached to the player");
    let expected = ferro_input::ViewAngles::new(360.0 - 28.0, 0.0).rotation();
    assert!(
        rotation.abs_diff_eq(expected, 1e-4),
        "{rotation} vs {expected}"
    );

    let mut overview = start(
        dir.path(),
        SessionOptions {
            camera: CameraChoice::from_name(Some("cam_overview")),
            ..options()
        },
    );
    overview.advance(ms(0)).expect("advance");
    assert_eq!(overview.request().rotation, None, "not the player's camera");
}

#[test]
fn a_shot_starts_where_the_camera_of_the_frame_on_screen_was() {
    let dir = content();
    write(dir.path(), "prefabs/shooter.ron", SHOOTER);
    write(dir.path(), "scenes/shooting.ron", SHOOTING);
    let mut session = start(dir.path(), SessionOptions::new(path("scenes/shooting.ron")));
    let mut gpu = FakeGpu::default();
    // Run forward while turning: the eye moves a few centimeters per tick.
    let t0 = ms(1_000);
    frame(&mut session, &mut gpu, t0);
    session.input(t0 + ms(1), key(Key::KeyW));
    session.input(t0 + ms(1), raw(RawInput::motion(400.0, -120.0)));
    // Frames at 144 Hz: their alpha changes from frame to frame.
    let frame_time = Duration::from_nanos(6_944_444);
    let mut now = t0;
    let mut shown = None;
    for _ in 0..40 {
        now += frame_time;
        session.advance(now).expect("advance");
        let extracted = session.extract(&mut gpu).expect("a frame");
        shown = Some((extracted.scene.camera.transform, session.request().alpha));
        session
            .presented(FrameTimings::default(), None)
            .expect("metrics");
    }
    let (camera, alpha) = shown.expect("frames");
    assert!(alpha > 0.0 && alpha < 1.0, "between two ticks: {alpha}");
    assert!(
        camera.translation.z < -0.3,
        "the player ran forward: {}",
        camera.translation
    );
    // A click right after that frame: the shot of its tick starts at the eye on screen.
    session.input(
        now + Duration::from_micros(100),
        raw(RawInput::mouse_down(MouseButton::Left)),
    );
    let mut shot = None;
    for _ in 0..3 {
        now += frame_time;
        session.advance(now).expect("advance");
        if let Some(fired) = session.world().events::<Shot>().first() {
            shot = Some(fired.clone());
            break;
        }
        session.extract(&mut gpu).expect("a frame");
        session
            .presented(FrameTimings::default(), None)
            .expect("metrics");
    }
    let shot = shot.expect("the click fired");
    assert!(
        shot.origin.abs_diff_eq(camera.translation, 1e-5),
        "shot from {} but the camera was at {}",
        shot.origin,
        camera.translation
    );
    assert!(
        shot.direction.abs_diff_eq(camera.forward(), 1e-5),
        "shot along {} but the camera looked along {}",
        shot.direction,
        camera.forward()
    );
}

#[test]
fn limits_end_the_session() {
    let dir = content();
    let mut ticks = start(
        dir.path(),
        SessionOptions {
            ticks: Some(3),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    frame(&mut ticks, &mut gpu, ms(0));
    assert!(!ticks.should_quit());
    assert_eq!(frame(&mut ticks, &mut gpu, ms(1_000)), 3, "exactly three");
    assert!(ticks.should_quit());
    assert_eq!(ticks.finish().expect("finish").run.completed_ticks, 3);

    let mut frames = start(
        dir.path(),
        SessionOptions {
            frames: Some(2),
            ..options()
        },
    );
    frame(&mut frames, &mut gpu, ms(0));
    assert!(!frames.should_quit());
    frame(&mut frames, &mut gpu, ms(5));
    assert!(frames.should_quit());
    let report = frames.finish().expect("finish");
    assert_eq!((report.frames, report.skipped_frames), (2, 0));
}

#[test]
fn a_missing_camera_stops_the_session_before_it_starts() {
    let dir = content();
    let error = Session::start(
        GAME,
        ContentRoot::new(dir.path()),
        SessionOptions {
            camera: CameraChoice::from_name(Some("cam_ovreview")),
            ..options()
        },
    )
    .expect_err("no such camera");
    let SessionError::Camera(ExtractError::UnknownCamera { cameras, .. }) = error else {
        panic!("{error}");
    };
    assert_eq!(cameras, ["player/eye", "cam_overview"]);
    write(
        dir.path(),
        "scenes/broken.ron",
        "Scene(entities: [(name: \"x\", prefab: \"nope.ron\")])",
    );
    let error = Session::start(
        GAME,
        ContentRoot::new(dir.path()),
        SessionOptions::new(path("scenes/broken.ron")),
    )
    .expect_err("broken");
    assert!(matches!(error, SessionError::Scene(_)), "{error}");
    assert!(error.diagnostics()[0].line.is_some());
}

#[test]
fn materials_reload_in_place_and_a_broken_file_keeps_the_last_good_one() {
    let dir = content();
    let mut session = start(dir.path(), options());
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    assert_eq!(gpu.materials.len(), 1);
    let grey = path("materials/grey.ron");

    write(
        dir.path(),
        "materials/grey.ron",
        "Material(model: StandardPbr, albdo_tint: (1, 0, 0))",
    );
    session.apply_changes(ms(1), std::slice::from_ref(&grey), &mut gpu);
    assert!(gpu.updates.is_empty(), "the broken file is not uploaded");
    assert!(session.notices().contains("reload:materials/grey.ron"));
    let draw = session.overlay(ScreenSize::new(1280, 720));
    let notice: Vec<&str> = draw
        .texts_of("notice_text")
        .map(|t| t.text.as_str())
        .collect();
    assert!(
        notice[0].contains("materials/grey.ron no longer loads")
            && notice[0].contains("albdo_tint"),
        "{notice:?}"
    );

    write(
        dir.path(),
        "materials/grey.ron",
        "Material(model: StandardPbr, albedo_tint: (1, 0, 0))",
    );
    session.apply_changes(ms(2), std::slice::from_ref(&grey), &mut gpu);
    assert_eq!(gpu.updates.len(), 1, "updated in place");
    assert!(!session.notices().contains("reload:materials/grey.ron"));
    assert_eq!(gpu.materials.len(), 1, "same handle");
}

#[test]
fn the_style_of_the_scene_sets_the_render_settings_and_reloads() {
    let dir = content();
    let styled = RANGE.replacen("seed: 5,", "seed: 5,\n    style: \"style/look.ron\",", 1);
    write(dir.path(), "scenes/styled.ron", &styled);
    write(dir.path(), "style/look.ron", "Style(exposure_ev: -1.0)");
    let mut session = start(dir.path(), SessionOptions::new(path("scenes/styled.ron")));
    let mut gpu = FakeGpu::default();
    assert_eq!(
        session.render_settings(),
        RenderSettings::default(),
        "no frame extracted yet"
    );
    frame(&mut session, &mut gpu, ms(0));
    assert_eq!(session.render_settings().exposure_ev, -1.0);

    // The style changed: the next frame has its look.
    let style = path("style/look.ron");
    write(
        dir.path(),
        "style/look.ron",
        "Style(exposure_ev: 2.0, tonemapper: aces_fitted)",
    );
    session.apply_changes(ms(1), std::slice::from_ref(&style), &mut gpu);
    frame(&mut session, &mut gpu, ms(2));
    let settings = session.render_settings();
    assert_eq!(
        (settings.exposure_ev, settings.tonemapper),
        (2.0, Tonemapper::AcesFitted)
    );

    // A broken save keeps the last good look and shows the problem.
    write(dir.path(), "style/look.ron", "Style(exposure_ev: 99.0)");
    session.apply_changes(ms(3), std::slice::from_ref(&style), &mut gpu);
    frame(&mut session, &mut gpu, ms(4));
    assert_eq!(session.render_settings().exposure_ev, 2.0);
    assert!(session.notices().contains("reload:style/look.ron"));
}

#[test]
fn a_changed_scene_rebuilds_the_world_and_a_broken_one_keeps_it() {
    let dir = content();
    let out = dir.path().join("out");
    let mut session = start(
        dir.path(),
        SessionOptions {
            out_dir: Some(out.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    let t0 = ms(0);
    frame(&mut session, &mut gpu, t0);
    frame(&mut session, &mut gpu, at(t0, 5.5));
    assert_eq!(session.app().current_tick(), Tick(5));
    let scene = path("scenes/range.ron");

    write(
        dir.path(),
        "scenes/range.ron",
        &RANGE.replace("\"floor\"", "\"flor\", oops"),
    );
    session.apply_changes(at(t0, 5.6), std::slice::from_ref(&scene), &mut gpu);
    assert!(session.notices().contains("scene"));
    assert_eq!(
        session.app().current_tick(),
        Tick(5),
        "the old world goes on"
    );
    frame(&mut session, &mut gpu, at(t0, 6.5));
    assert_eq!(session.app().current_tick(), Tick(6));

    write(
        dir.path(),
        "scenes/range.ron",
        &RANGE.replace("pos: (0, 10, 10)", "pos: (0, 12, 10)"),
    );
    // After a failed load any change retries the scene.
    session.apply_changes(at(t0, 6.6), &[path("materials/grey.ron")], &mut gpu);
    assert!(!session.notices().contains("scene"));
    assert_eq!(session.app().current_tick(), Tick(0), "rebuilt at tick 0");
    let camera = session
        .world()
        .find_by_name("cam_overview")
        .expect("camera");
    let y = session
        .world()
        .get::<ferro_core::Transform>(camera)
        .expect("t")
        .translation
        .y;
    assert_eq!(y, 12.0);
    assert_eq!(
        frame(&mut session, &mut gpu, at(t0, 7.6)),
        1,
        "no catch-up after a rebuild"
    );
    let report = session.finish().expect("finish");
    assert_eq!(report.reloads.world, 1);
    assert_eq!(report.reloads.failed, 1);
    assert_eq!(
        report.run.completed_ticks, 1,
        "the run files describe the new world"
    );
    let events = fs::read_to_string(out.join("events.jsonl")).expect("events");
    assert!(
        events.lines().all(|line| line.starts_with(r#"{"tick":0,"#)),
        "{events}"
    );
}

#[test]
fn the_world_is_not_rebuilt_while_recording() {
    let dir = content();
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(dir.path().join("rec.input.ron")),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    frame(&mut session, &mut gpu, at(ms(0), 2.5));
    assert!(session.is_recording());
    session.apply_changes(at(ms(0), 2.6), &[path("prefabs/player.ron")], &mut gpu);
    assert!(session.notices().contains("scene"));
    assert_eq!(
        session.app().current_tick(),
        Tick(2),
        "still the recorded world"
    );
    let report = session.finish().expect("finish");
    assert_eq!(report.recording.expect("saved").ticks, 2);
}

#[test]
fn a_look_change_in_the_world_ends_the_recording_and_keeps_the_ticks_before() {
    let dir = content();
    let file = dir.path().join("rec.input.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    frame(&mut session, &mut gpu, at(ms(0), 3.5));
    change_look(&mut session);
    frame(&mut session, &mut gpu, ms(60));
    assert!(session.notices().contains("recording"));
    assert!(!session.is_recording());
    let report = session.finish().expect("finish");
    let saved = report.recording.expect("saved");
    assert_eq!(saved.ticks, 3, "the ticks before the change");
    assert!(saved.stopped.is_some());
    assert!(InputRecording::load(&file).is_ok());
}

/// Changes the world's look settings between two ticks (as a game or a tool could): the
/// recorder of a recorded session stops at the next tick (ADR-0052).
fn change_look(session: &mut Session) {
    let look = LookSettings::new(Sensitivity::valorant(0.41).expect("valid"));
    session.world_mut().insert_resource(look);
}

/// Opens the settings from the pause menu and raises the sensitivity one step, then plays on.
fn change_sensitivity(session: &mut Session, from: Duration) {
    for (step, name) in [
        Key::Escape,
        Key::ArrowDown,
        Key::Enter,
        Key::ArrowRight,
        Key::Escape,
        Key::Escape,
    ]
    .into_iter()
    .enumerate()
    {
        session.input(from + ms(step as u64), key(name));
    }
    assert!(!session.is_paused());
}

#[test]
fn a_sensitivity_change_in_the_menu_never_stops_a_recording() {
    let dir = content();
    let file = dir.path().join("rec.input.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    frame(&mut session, &mut gpu, at(ms(0), 3.5));
    change_sensitivity(&mut session, ms(30));
    frame(&mut session, &mut gpu, ms(60));
    assert!(session.is_recording(), "the world keeps its look settings");
    assert!(!session.notices().contains("recording"));
    assert_eq!(
        session.settings().sensitivity,
        SensitivitySetting::Valorant(0.41)
    );
    let report = session.finish().expect("finish");
    let saved = report.recording.expect("saved");
    assert_eq!(saved.stopped, None);
    assert_eq!(saved.ticks, report.run.completed_ticks, "every tick");
    let recording = InputRecording::load(&file).expect("valid");
    assert_eq!(recording.look.sensitivity, Sensitivity::default());
}

#[test]
fn a_stopped_recording_survives_a_scene_change() {
    let dir = content();
    let file = dir.path().join("rec.input.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    frame(&mut session, &mut gpu, at(ms(0), 3.5));
    change_look(&mut session);
    frame(&mut session, &mut gpu, ms(60));
    assert!(!session.is_recording(), "the recorder stopped");
    let tick = session.app().current_tick();
    assert!(tick > Tick(3), "the session plays on: {tick:?}");

    // The recorder stopped, but its ticks are still in the world: no rebuild.
    session.apply_changes(ms(61), &[path("prefabs/player.ron")], &mut gpu);
    assert!(session.notices().contains("scene"));
    assert_eq!(
        session.app().current_tick(),
        tick,
        "the world played goes on"
    );
    frame(&mut session, &mut gpu, ms(70));
    let report = session.finish().expect("finish");
    assert_eq!(report.reloads.world, 0);
    let saved = report.recording.expect("saved");
    assert_eq!(saved.ticks, 3, "the ticks before the change");
    assert!(saved.stopped.is_some());
    let recording = InputRecording::load(&file).expect("saved and valid");
    assert_eq!(recording.ticks, 3);
}

#[test]
fn a_session_without_ticks_saves_no_recording() {
    let dir = content();
    // The window never opened: no frame, no tick.
    let file = dir.path().join("recordings/range-001.input.ron");
    let session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            out_dir: Some(dir.path().join("out")),
            ..options()
        },
    );
    let report = session.finish().expect("finish");
    assert_eq!(report.recording, None);
    assert!(!file.exists(), "no empty recording in the content folder");
    assert!(
        dir.path().join("out/run.json").is_file(),
        "the run files are written"
    );

    // A frame that runs no tick (the first one starts the clock) records nothing either.
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    assert_eq!(frame(&mut session, &mut gpu, ms(5)), 0);
    let report = session.finish().expect("finish");
    assert_eq!(report.frames, 1);
    assert_eq!(report.recording, None);
    assert!(!file.exists());
}

#[test]
fn a_recorder_stopped_before_the_first_tick_saves_nothing() {
    let dir = content();
    let file = dir.path().join("rec.input.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            ..options()
        },
    );
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    change_look(&mut session);
    frame(&mut session, &mut gpu, ms(30));
    let text = session.notices().text();
    assert!(
        text.contains("the recording stopped before its first tick: nothing will be saved"),
        "{text}"
    );
    let report = session.finish().expect("finish");
    assert!(report.run.completed_ticks > 0, "the session played");
    assert_eq!(report.recording, None);
    assert!(!file.exists());
}

#[test]
fn ui_screens_reload_and_show_their_problems() {
    let dir = content();
    let mut session = start(dir.path(), options());
    let mut gpu = FakeGpu::default();
    frame(&mut session, &mut gpu, ms(0));
    let hud = path("ui/hud.ron");
    write(
        dir.path(),
        "ui/hud.ron",
        "Screen(nodes: [Text(txt: Literal(\"x\"))])",
    );
    session.apply_changes(ms(1), std::slice::from_ref(&hud), &mut gpu);
    assert!(session.notices().contains("ui:ui/hud.ron"));
    let draw = session.overlay(ScreenSize::new(1280, 720));
    assert_eq!(draw.texts_of("tick").count(), 1, "the last good HUD stays");
    write(
        dir.path(),
        "ui/hud.ron",
        "Screen(nodes: [Text(id: \"new\", text: Literal(\"NEW\"))])",
    );
    session.apply_changes(ms(2), std::slice::from_ref(&hud), &mut gpu);
    assert!(!session.notices().contains("ui:ui/hud.ron"));
    let draw = session.overlay(ScreenSize::new(1280, 720));
    assert_eq!(draw.texts_of("new").count(), 1);
}

#[test]
fn entities_the_extract_leaves_out_are_shown() {
    let dir = content();
    write(dir.path(), "materials/crate.ron", GREY);
    write(
        dir.path(),
        "scenes/range.ron",
        &RANGE.replace(
            "(name: \"player\"",
            "(name: \"crate\", components: { \"MeshRenderer\": (primitive: Cube, material: \
             \"materials/crate.ron\") }),\n        (name: \"player\"",
        ),
    );
    let mut session = start(dir.path(), options());
    // Broken after the scene loaded, before the first frame reads it.
    write(
        dir.path(),
        "materials/crate.ron",
        "Material(model: StandardPbr, albdo: 1)",
    );
    let mut gpu = FakeGpu::default();
    session.advance(ms(0)).expect("advance");
    let frame = session.extract(&mut gpu).expect("the rest is drawn");
    assert_eq!(frame.scene.instances.len(), 1, "the floor");
    assert!(session.notices().contains("extract"));
    let draw = session.overlay(ScreenSize::new(1280, 720));
    let notice: Vec<&str> = draw
        .texts_of("notice_text")
        .map(|t| t.text.as_str())
        .collect();
    assert!(
        notice[0].starts_with("1 problem in the scene") && notice[0].contains("crate:MeshRenderer"),
        "{notice:?}"
    );
}

#[test]
fn recordings_are_numbered_in_the_content_folder() {
    let dir = tempfile::tempdir().expect("folder");
    let root = ContentRoot::new(dir.path());
    let scene = path("scenes/range_a.ron");
    let first = default_recording(&root, &scene);
    assert_eq!(
        first,
        dir.path().join("recordings").join("range_a-001.input.ron")
    );
    write(dir.path(), "recordings/range_a-001.input.ron", "");
    assert_eq!(
        default_recording(&root, &scene),
        dir.path().join("recordings").join("range_a-002.input.ron")
    );
}

#[test]
fn a_menu_screen_without_rows_can_still_be_left() {
    let dir = content();
    write(
        dir.path(),
        "ui/pause.ron",
        "Screen(nodes: [Text(text: Literal(\"PAUSED\"))])",
    );
    let mut session = start(dir.path(), options());
    session.advance(ms(0)).expect("advance");
    session.input(ms(1), key(Key::Escape));
    assert!(session.is_paused());
    session.input(ms(2), key(Key::Enter));
    assert!(session.is_paused(), "nothing to confirm");
    session.input(ms(3), key(Key::Escape));
    assert!(!session.is_paused(), "Esc leaves it");
}
