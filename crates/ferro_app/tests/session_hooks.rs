//! The game's hooks in the window session without a window (ADR-0176, ADR-0177): live settings
//! under the player's file and the command line, the game's HUD values between the runner's and
//! the world's, the start menu with its scene and choices (and hot reload of the files they
//! name), the results screen with the files the game writes (kept through hot reload, not
//! skipped by a press of the last moment), the way back to the start, the player's settings file
//! and the crosshair. A fake clock drives the session; no test opens a window or touches the
//! user's real settings file.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ferro_app::render::RenderBackend;
use ferro_app::session::{
    PlayerSettings, RESULTS_GRACE, Session, SessionInput, SessionOptions, SettingsOverrides,
    UserSettings,
};
use ferro_app::{AppBuilder, Game, GameFile, GameHooks, LiveSettings, OutputReason, Phase};
use ferro_assets::{MeshData, TextureData};
use ferro_core::{AssetPath, ContentRoot, Diagnostic, SimTime, Tick};
use ferro_ecs::{Event, Name, World};
use ferro_input::{Key, LookSettings, MouseButton, RawInput, Sensitivity, SensitivitySetting};
use ferro_render::{
    EnvironmentHandle, Lut3d, LutHandle, MaterialDesc, MaterialHandle, MeshHandle, ParticleAssets,
    ParticleEffect, ParticleEffectHandle, ProbeGrid, ProbeGridHandle, RenderError, TextureHandle,
};
use ferro_ui::{Color, CrosshairStyle, DrawItem, DrawList, ScreenSize, Value, Values};
use schemars::JsonSchema;
use serde::Serialize;

/// The game's session ends in this tick.
const LAST_TICK: u64 = 4;

/// The end of the test game's session.
#[derive(Event, Serialize, JsonSchema, Clone, Debug, PartialEq)]
struct Done {
    tick: u64,
}

/// Sends [`Done`] in tick [`LAST_TICK`].
fn finish(world: &mut World) {
    let tick = world.resource::<SimTime>().tick;
    if tick.0 == LAST_TICK {
        world.send_event(Done { tick: tick.0 });
    }
}

fn live(_root: &ContentRoot) -> Result<LiveSettings, Vec<Diagnostic>> {
    Ok(LiveSettings {
        sensitivity: SensitivitySetting::Cs2(1.25),
        invert_y: true,
        fov_y_degrees: Some(73.74),
        crosshair: Some(CrosshairStyle {
            color: Color::rgb(255, 0, 255),
            ..CrosshairStyle::default()
        }),
    })
}

fn hud(world: &World) -> Values {
    Values::new()
        .with("game.tick", world.resource::<SimTime>().tick.0 as f64)
        .with("SimTime.rate", "the game's")
        .with("frame.fps", "the game's")
}

fn ended(world: &World) -> bool {
    !world.events::<Done>().is_empty()
}

fn output(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    Ok(vec![GameFile {
        folder: "sessions".to_owned(),
        extension: "txt".to_owned(),
        bytes: format!("{reason:?} at {}\n", world.resource::<SimTime>().tick.0).into_bytes(),
    }])
}

/// The test game's launch: `broken` fails, a preset file (`presets/*.ron`) is read and spawns
/// `launched_<its text>` (its text `broken` fails), any other text spawns `launched_<text>`.
fn launch(world: &mut World, root: &ContentRoot, choices: &Values) -> Result<(), String> {
    let name = match choices.get("start.difficulty") {
        Some(Value::Text(text)) if text == "broken" => return Err("the broken preset".to_owned()),
        Some(Value::Text(text)) if text.ends_with(".ron") => {
            let file = AssetPath::parse(text).map_err(|error| error.to_string())?;
            let read = root
                .read_to_string(&file)
                .map_err(|error| error.to_string())?;
            match read.trim() {
                "broken" => return Err(format!("{text} is broken")),
                preset => preset.to_owned(),
            }
        }
        Some(Value::Text(text)) if !text.is_empty() => text.clone(),
        _ => return Ok(()),
    };
    world
        .spawn(Name::new(format!("launched_{name}")))
        .map(drop)
        .map_err(|error| error.to_string())
}

fn setup(builder: &mut AppBuilder) {
    builder
        .register_event::<Done>()
        .add_system(Phase::Gameplay, "finish", finish);
    *builder.hooks_mut() = GameHooks {
        live_settings: Some(live),
        hud_values: Some(hud),
        session_ended: Some(ended),
        output: Some(output),
        launch: Some(launch),
    };
}

/// A game with every hook.
const GAME: Game = Game {
    name: "hooks_test",
    description: "a game with every hook of ADR-0176",
    content_dir: "unused: the tests pass their own content root",
    setup,
};

const RANGE: &str = r#"Scene(
    seed: 5,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0)),
         components: { "Collider": (shape: Box(half_extents: (10, 0.5, 10))) }),
        (name: "player", prefab: "prefabs/player.ron"),
    ],
)
"#;

const OTHER: &str = r#"Scene(
    seed: 6,
    entities: [
        (name: "other_floor", transform: (pos: (0, -0.5, 0)),
         components: { "Collider": (shape: Box(half_extents: (10, 0.5, 10))) }),
        (name: "player", prefab: "prefabs/player.ron"),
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

const HUD: &str = r##"Screen(nodes: [
    Text(id: "game_tick", text: Bind(key: "game.tick", format: "game {}")),
    Text(id: "rate", text: Bind(key: "SimTime.rate", format: "{}")),
    Text(id: "fps", text: Bind(key: "frame.fps", format: "{}")),
    Text(id: "tick", text: Bind(key: "SimTime.tick", format: "tick {}")),
    Crosshair(id: "crosshair", style: (color: "#00FFFF", gap: 4)),
])
"##;

const START: &str = r#"Screen(menu: (items: [
    Choice(id: "scene", label: "SCENE", key: "start.scene", options: [
        (label: "RANGE", value: Text("scenes/range.ron")),
        (label: "OTHER", value: Text("scenes/other.ron")),
    ]),
    Choice(id: "difficulty", label: "DIFFICULTY", key: "start.difficulty", options: [
        (label: "THE SCENE'S", value: Text("")),
        (label: "HARD", value: Text("hard")),
        (label: "FAST", value: Text("presets/fast.ron")),
        (label: "BROKEN", value: Text("broken")),
    ]),
    Button(id: "play", label: "PLAY", action: Play),
    Button(id: "settings", label: "SETTINGS", action: Open("settings")),
    Button(id: "quit", label: "QUIT", action: Quit),
]))
"#;

const RESULTS: &str = r#"Screen(
    nodes: [Text(id: "saved", text: Bind(key: "run.saved_file", format: "{}"), visible: "run.saved")],
    menu: (items: [
        Button(id: "again", label: "AGAIN", action: Play),
        Button(id: "start", label: "START", action: Custom("start")),
        Button(id: "quit", label: "QUIT", action: Quit),
    ]),
)
"#;

const PAUSE: &str = r#"Screen(menu: (items: [
    Button(id: "resume", label: "RESUME", action: Resume),
    Button(id: "start", label: "START", action: Custom("start")),
    Button(id: "quit", label: "QUIT", action: Quit),
]))
"#;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    fs::write(path, text).expect("write");
}

/// The content folder of the test game: two scenes, a HUD, the start menu, the results, the
/// pause menu, a preset file of the start menu.
fn content() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("folder");
    for (file, text) in [
        ("scenes/range.ron", RANGE),
        ("scenes/other.ron", OTHER),
        ("prefabs/player.ron", PLAYER),
        ("ui/hud.ron", HUD),
        ("ui/start.ron", START),
        ("ui/results.ron", RESULTS),
        ("ui/pause.ron", PAUSE),
        ("presets/fast.ron", "fast1"),
    ] {
        write(dir.path(), file, text);
    }
    dir
}

/// A GPU that takes every upload (hot reload needs one).
struct NoGpu;

/// A handle with index 0 (handles serialize as plain integers, ADR-0020).
fn handle<T: serde::de::DeserializeOwned>() -> T {
    serde_json::from_value(serde_json::json!(0)).expect("handles are integers")
}

impl RenderBackend for NoGpu {
    fn add_mesh(&mut self, _label: &str, _mesh: &MeshData) -> Result<MeshHandle, RenderError> {
        Ok(handle())
    }

    fn add_texture(
        &mut self,
        _label: &str,
        _texture: &TextureData,
    ) -> Result<TextureHandle, RenderError> {
        Ok(handle())
    }

    fn add_material(
        &mut self,
        _label: &str,
        _desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        Ok(handle())
    }

    fn update_material(
        &mut self,
        _handle: MaterialHandle,
        _desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        Ok(())
    }

    fn add_environment(
        &mut self,
        _label: &str,
        _image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError> {
        Ok(handle())
    }

    fn add_lut(&mut self, _label: &str, _lut: &Lut3d) -> Result<LutHandle, RenderError> {
        Ok(handle())
    }

    fn add_particle_effect(
        &mut self,
        _label: &str,
        _effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError> {
        Ok(handle())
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
        Ok(handle())
    }
}

/// The clock time, in milliseconds, at which the results opened at `opened` take presses.
fn after_grace(opened: u64) -> u64 {
    opened + u64::try_from(RESULTS_GRACE.as_millis()).expect("short")
}

fn path(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("a content path")
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// 2026-11-29 12:00:00 UTC.
fn noon() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_795_953_600)
}

/// A session of the range with the start menu, run files in `out/` and the wall clock at noon.
fn options(dir: &Path) -> SessionOptions {
    SessionOptions {
        start_menu: true,
        out_dir: Some(dir.join("out")),
        started_at: Some(noon()),
        ..SessionOptions::new(path("scenes/range.ron"))
    }
}

fn start(dir: &Path, options: SessionOptions) -> Session {
    Session::start(GAME, ContentRoot::new(dir), options).unwrap_or_else(|error| panic!("{error}"))
}

/// Presses `keys` one millisecond apart from `from`.
fn press(session: &mut Session, from: u64, keys: &[Key]) {
    for (step, name) in keys.iter().enumerate() {
        session.input(
            ms(from + step as u64),
            SessionInput::Raw(RawInput::key_down(*name)),
        );
    }
}

fn texts_of(draw: &DrawList, id: &str) -> Vec<String> {
    draw.texts_of(id).map(|text| text.text.clone()).collect()
}

/// Where the last item drawn by the node `id` is in the paint order of `draw`.
fn last_index_of(draw: &DrawList, id: &str) -> Option<usize> {
    draw.items.iter().rposition(|item| {
        let item_id = match item {
            DrawItem::Quad(quad) => quad.id.as_deref(),
            DrawItem::Text(text) => text.id.as_deref(),
        };
        item_id == Some(id)
    })
}

/// Where the first item drawn by the node `id` is in the paint order of `draw`.
fn first_index_of(draw: &DrawList, id: &str) -> Option<usize> {
    draw.items.iter().position(|item| {
        let item_id = match item {
            DrawItem::Quad(quad) => quad.id.as_deref(),
            DrawItem::Text(text) => text.id.as_deref(),
        };
        item_id == Some(id)
    })
}

#[test]
fn hooks_are_read_without_an_app_and_kept_by_it() {
    let hooks = GAME.hooks();
    assert!(hooks.live_settings.is_some() && hooks.launch.is_some());
    let root = ContentRoot::new("unused");
    let live = GAME
        .live_settings(&root)
        .expect("a hook")
        .expect("settings");
    assert_eq!(live.sensitivity, SensitivitySetting::Cs2(1.25));
    let built = GAME.builder().build().expect("the game builds");
    assert!(built.hooks().session_ended.is_some(), "the app keeps them");
    let plain = Game {
        setup: |_| {},
        ..GAME
    };
    assert!(plain.live_settings(&root).is_none());
    assert!(plain.hooks().hud_values.is_none());
}

#[test]
fn the_games_settings_are_under_the_players_file_and_the_command_line() {
    let dir = content();
    let root = ContentRoot::new(dir.path());
    let base = PlayerSettings::for_game(&GAME, &root).expect("the game's settings");
    assert_eq!(base.sensitivity, SensitivitySetting::Cs2(1.25));
    assert!(base.invert_y);
    assert_eq!(base.fov, Some(73.74));
    let file = dir.path().join("user/settings.ron");
    write(
        dir.path(),
        "user/settings.ron",
        "PlayerSettings(sensitivity: Valorant(0.35), volume: 40, frame_cap: 144)",
    );
    let session = start(
        dir.path(),
        SessionOptions {
            settings: base,
            settings_file: Some(file.clone()),
            overrides: SettingsOverrides {
                volume: Some(70.0),
                ..SettingsOverrides::default()
            },
            ..options(dir.path())
        },
    );
    let settings = session.settings();
    assert_eq!(
        settings.sensitivity,
        SensitivitySetting::Valorant(0.35),
        "the file's"
    );
    assert!(settings.invert_y, "the game's");
    assert_eq!(settings.frame_cap, 144, "the file's");
    assert_eq!(settings.volume, 70.0, "the command line's");
    let look = session.world().resource::<LookSettings>();
    assert_eq!(
        look.sensitivity,
        Sensitivity::valorant(0.35).expect("valid")
    );
    assert!(look.invert_y, "the world is built with them");
}

#[test]
fn the_hud_reads_the_runner_then_the_game_then_the_world() {
    let dir = content();
    let mut session = start(
        dir.path(),
        SessionOptions {
            start_menu: false,
            ..options(dir.path())
        },
    );
    session.advance(ms(0)).expect("advance");
    session.advance(ms(20)).expect("two ticks");
    let draw = session.overlay(ScreenSize::new(1920, 1080));
    assert_eq!(texts_of(&draw, "game_tick"), ["game 2"]);
    assert_eq!(
        texts_of(&draw, "rate"),
        ["the game's"],
        "the game's before the world's"
    );
    assert_eq!(
        texts_of(&draw, "fps"),
        ["0"],
        "the runner's before the game's"
    );
    assert_eq!(texts_of(&draw, "tick"), ["tick 2"], "the world's");
}

#[test]
fn the_start_menu_waits_then_plays_the_chosen_scene_with_the_games_choices() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    assert_eq!(session.menus().current(), Some("start"));
    assert!(session.is_paused() && !session.wants_cursor_grab());
    assert_eq!(
        session.launch_choices().values().get("start.difficulty"),
        Some(&Value::Text(String::new())),
        "the first option"
    );
    // Seconds on the start menu: no tick.
    session.advance(ms(0)).expect("advance");
    session.advance(ms(5_000)).expect("advance");
    assert_eq!(session.app().current_tick(), Tick(0));
    let draw = session.overlay(ScreenSize::new(1920, 1080));
    let shown: Vec<&str> = draw.texts().map(|text| text.text.as_str()).collect();
    assert!(shown.contains(&"< RANGE >"), "{shown:?}");
    assert!(shown.contains(&"< THE SCENE'S >"), "{shown:?}");
    // Esc does nothing on the start menu.
    press(&mut session, 5_001, &[Key::Escape]);
    assert_eq!(session.menus().current(), Some("start"));
    // OTHER and HARD, then PLAY.
    press(
        &mut session,
        5_010,
        &[
            Key::ArrowRight,
            Key::ArrowDown,
            Key::ArrowRight,
            Key::ArrowDown,
            Key::Enter,
        ],
    );
    assert!(!session.is_paused(), "playing");
    assert_eq!(session.scene().to_string(), "scenes/other.ron");
    assert!(session.world().find_by_name("other_floor").is_some());
    assert!(
        session.world().find_by_name("launched_hard").is_some(),
        "the game's launch ran"
    );
    // The clock starts at the press of PLAY (5014 ms): no catch-up of the time on the menu.
    session.advance(ms(5_020)).expect("advance");
    assert_eq!(session.app().current_tick(), Tick(0), "the open tick");
    session.advance(ms(5_024)).expect("advance");
    assert_eq!(session.app().current_tick(), Tick(1));
}

#[test]
fn play_keeps_a_fresh_world_and_a_launch_that_fails_keeps_the_menu() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    session.advance(ms(0)).expect("advance");
    // BROKEN: the launch fails, the start menu stays with the notice.
    press(&mut session, 1, &[Key::ArrowDown, Key::ArrowLeft]);
    assert_eq!(
        session.launch_choices().values().get("start.difficulty"),
        Some(&Value::Text("broken".into()))
    );
    press(&mut session, 3, &[Key::ArrowDown, Key::Enter]);
    assert_eq!(session.menus().current(), Some("start"));
    assert!(session.notices().contains("launch"));
    assert!(
        session.notices().text().contains("the broken preset"),
        "{}",
        session.notices().text()
    );
    // The scene's own: a new world of the same scene (the failed launch touched the old one).
    press(
        &mut session,
        5,
        &[Key::ArrowUp, Key::ArrowRight, Key::ArrowDown, Key::Enter],
    );
    assert!(!session.is_paused());
    assert!(!session.notices().contains("launch"), "solved");
    assert_eq!(session.scene().to_string(), "scenes/range.ron");
    assert!(session.world().find_by_name("floor").is_some());
}

#[test]
fn the_results_open_at_the_session_end_and_the_game_files_get_unique_names() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    session.advance(ms(0)).expect("advance");
    press(
        &mut session,
        1,
        &[Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    assert!(!session.is_paused());
    // Ten ticks of time: the session ends in tick 4 and the rest of the frame does not run.
    session.advance(ms(100)).expect("advance");
    assert_eq!(session.app().current_tick(), Tick(LAST_TICK + 1));
    assert_eq!(session.menus().current(), Some("results"));
    let first = dir.path().join("out/sessions/2026-11-29_12-00-00.txt");
    assert_eq!(session.game_files(), std::slice::from_ref(&first));
    assert_eq!(
        fs::read_to_string(&first).expect("written"),
        "SessionEnded at 5\n",
        "after the tick of the end"
    );
    let draw = session.overlay(ScreenSize::new(1920, 1080));
    let saved = texts_of(&draw, "saved");
    assert_eq!(saved.len(), 1);
    assert!(
        saved[0].ends_with("out/sessions/2026-11-29_12-00-00.txt"),
        "{saved:?}"
    );
    // No tick while the results are open; Esc does nothing.
    session.advance(ms(1_000)).expect("advance");
    press(&mut session, 1_001, &[Key::Escape]);
    assert_eq!(session.menus().current(), Some("results"));
    assert_eq!(session.app().current_tick(), Tick(LAST_TICK + 1));
    // AGAIN: a new world, which writes what was open in the old one.
    press(&mut session, 1_002, &[Key::Enter]);
    assert!(!session.is_paused());
    assert_eq!(session.app().current_tick(), Tick(0));
    let ended = dir.path().join("out/sessions/2026-11-29_12-00-01.txt");
    assert_eq!(session.game_files()[1], ended);
    assert_eq!(
        fs::read_to_string(&ended).expect("written"),
        "RunEnded at 5\n"
    );
    // The same second twice: the second file gets `-2`.
    session.advance(ms(1_010)).expect("advance");
    session.advance(ms(1_090)).expect("the session ends again");
    assert_eq!(session.menus().current(), Some("results"));
    assert_eq!(
        session.game_files()[2],
        dir.path().join("out/sessions/2026-11-29_12-00-01-2.txt")
    );
    // QUIT once the results take presses, then the end of the run: one more file.
    press(
        &mut session,
        after_grace(1_090),
        &[Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    assert!(session.should_quit());
    let report = session.finish().expect("finish");
    assert_eq!(report.game_files.len(), 4);
    assert!(report.run.completed);
    // `run.json` of the last world lists the files the game wrote in it, after the run files.
    let listed: Vec<&str> = report
        .run
        .files
        .iter()
        .map(String::as_str)
        .filter(|file| file.starts_with("sessions/"))
        .collect();
    assert_eq!(
        listed,
        [
            "sessions/2026-11-29_12-00-01-2.txt",
            "sessions/2026-11-29_12-00-01-3.txt"
        ]
    );
    let run: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir.path().join("out/run.json")).expect("run.json"),
    )
    .expect("JSON");
    assert!(
        run["files"].as_array().is_some_and(|files| files
            .iter()
            .any(|f| f == "sessions/2026-11-29_12-00-01-3.txt")),
        "{run}"
    );
}

#[test]
fn back_to_the_start_from_the_pause_and_play_again_builds_a_new_world() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    session.advance(ms(0)).expect("advance");
    press(
        &mut session,
        1,
        &[Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    session.advance(ms(20)).expect("two ticks");
    assert_eq!(session.app().current_tick(), Tick(2));
    press(&mut session, 21, &[Key::Escape, Key::ArrowDown, Key::Enter]);
    assert_eq!(
        session.menus().current(),
        Some("start"),
        "START of the pause menu"
    );
    assert_eq!(session.app().current_tick(), Tick(2), "the world waits");
    press(
        &mut session,
        30,
        &[Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    assert!(!session.is_paused());
    assert_eq!(session.app().current_tick(), Tick(0), "a new world");
}

#[test]
fn a_recorded_session_has_no_start_menu_and_plays_one_world() {
    let dir = content();
    let file = dir.path().join("rec.input.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            record: Some(file.clone()),
            ..options(dir.path())
        },
    );
    assert!(!session.is_paused(), "playing at once");
    session.advance(ms(0)).expect("advance");
    session.advance(ms(100)).expect("the session ends");
    assert_eq!(session.menus().current(), Some("results"));
    let at = after_grace(100);
    press(&mut session, at, &[Key::Enter]);
    assert_eq!(
        session.menus().current(),
        Some("results"),
        "AGAIN is refused"
    );
    assert!(
        session
            .notices()
            .text()
            .contains("a recorded session plays one world")
    );
    // The notice is painted over the results, not under them (ADR-0176).
    let draw = session.overlay(ScreenSize::new(1920, 1080));
    let notice = first_index_of(&draw, "notice_panel").expect("the notice");
    assert!(
        last_index_of(&draw, "quit").is_some_and(|row| row < notice),
        "{:?}",
        draw.items
    );
    press(&mut session, at + 1, &[Key::ArrowDown, Key::Enter]);
    assert_eq!(
        session.menus().current(),
        Some("results"),
        "START is refused"
    );
    let report = session.finish().expect("finish");
    assert_eq!(report.recording.expect("saved").ticks, LAST_TICK + 1);
}

#[test]
fn menu_changes_are_saved_in_the_players_file_and_a_broken_file_is_kept() {
    let dir = content();
    let file = dir.path().join("user/settings.ron");
    let mut session = start(
        dir.path(),
        SessionOptions {
            settings_file: Some(file.clone()),
            overrides: SettingsOverrides {
                volume: Some(30.0),
                ..SettingsOverrides::default()
            },
            ..options(dir.path())
        },
    );
    session.advance(ms(0)).expect("advance");
    // SETTINGS of the start menu: the engine's (sensitivity first), one step up.
    press(&mut session, 1, &[Key::ArrowUp, Key::ArrowUp, Key::Enter]);
    assert_eq!(session.menus().current(), Some("settings"));
    press(&mut session, 5, &[Key::ArrowRight]);
    let saved = UserSettings::load(&file).expect("valid").expect("written");
    assert_eq!(saved.sensitivity, Some(SensitivitySetting::Valorant(0.41)));
    assert_eq!(
        saved.volume, None,
        "the command line's volume is not the player's"
    );
    let look = session.world().resource::<LookSettings>().sensitivity;
    assert_eq!(look, Sensitivity::default(), "from the next world");
    // Back (the start menu kept its focus on SETTINGS) and PLAY: a world with the new
    // sensitivity, even if the one of the start menu never ran a tick.
    press(&mut session, 10, &[Key::Escape, Key::ArrowUp, Key::Enter]);
    assert!(!session.is_paused());
    assert_eq!(
        session.world().resource::<LookSettings>().sensitivity,
        Sensitivity::valorant(0.41).expect("valid"),
        "PLAY builds the world with the settings of now"
    );
    session.finish().expect("finish");

    // A new session reads the file.
    let again = start(
        dir.path(),
        SessionOptions {
            settings_file: Some(file.clone()),
            ..options(dir.path())
        },
    );
    assert_eq!(
        again.settings().sensitivity,
        SensitivitySetting::Valorant(0.41)
    );
    drop(again);

    // A file the player broke: a notice, the game's settings, and the file stays as it is.
    fs::write(&file, "PlayerSettings(volme: 40)").expect("write");
    let mut broken = start(
        dir.path(),
        SessionOptions {
            settings_file: Some(file.clone()),
            ..options(dir.path())
        },
    );
    assert!(broken.notices().contains("settings-file"));
    assert!(
        broken.notices().text().contains("volme"),
        "{}",
        broken.notices().text()
    );
    broken.advance(ms(0)).expect("advance");
    press(
        &mut broken,
        1,
        &[Key::ArrowUp, Key::ArrowUp, Key::Enter, Key::ArrowRight],
    );
    assert_eq!(
        fs::read_to_string(&file).expect("kept"),
        "PlayerSettings(volme: 40)",
        "never overwritten"
    );
}

#[test]
fn the_players_crosshair_replaces_the_huds() {
    let dir = content();
    let root = ContentRoot::new(dir.path());
    let mut session = start(
        dir.path(),
        SessionOptions {
            settings: PlayerSettings::for_game(&GAME, &root).expect("the game's"),
            start_menu: false,
            ..options(dir.path())
        },
    );
    session.advance(ms(0)).expect("advance");
    let draw = session.overlay(ScreenSize::new(1920, 1080));
    let quads: Vec<_> = draw.quads_of("crosshair").collect();
    assert!(!quads.is_empty());
    let magenta = ferro_ui::Color::rgb(255, 0, 255);
    assert!(
        quads.iter().any(|quad| quad.color == magenta),
        "the game's crosshair, not the HUD file's cyan: {quads:?}"
    );
    assert!(
        quads
            .iter()
            .all(|quad| quad.color != ferro_ui::Color::rgb(0, 255, 255)),
        "{quads:?}"
    );
    assert_eq!(
        session
            .settings()
            .crosshair
            .as_ref()
            .map(|style| style.color),
        Some(magenta)
    );
}

#[test]
fn a_change_of_the_chosen_file_rebuilds_the_world_and_launches_it_again() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    let mut gpu = NoGpu;
    session.advance(ms(0)).expect("advance");
    // Before PLAY the preset is not the world's: a change is only read by PLAY.
    write(dir.path(), "presets/fast.ron", "fast0");
    session.apply_changes(ms(1), &[path("presets/fast.ron")], &mut gpu);
    assert_eq!(session.menus().current(), Some("start"));
    // FAST (two to the right of THE SCENE'S), then PLAY.
    press(
        &mut session,
        2,
        &[
            Key::ArrowDown,
            Key::ArrowRight,
            Key::ArrowRight,
            Key::ArrowDown,
            Key::Enter,
        ],
    );
    assert!(!session.is_paused());
    assert!(session.world().find_by_name("launched_fast0").is_some());
    session.advance(ms(30)).expect("two ticks");
    assert!(session.app().current_tick() > Tick(0));

    // The preset changes while playing: a new world, launched again with it.
    write(dir.path(), "presets/fast.ron", "fast2");
    session.apply_changes(ms(31), &[path("presets/fast.ron")], &mut gpu);
    assert_eq!(session.app().current_tick(), Tick(0), "rebuilt");
    assert!(session.world().find_by_name("launched_fast2").is_some());
    assert!(session.world().find_by_name("launched_fast0").is_none());
    assert!(!session.is_paused(), "the game goes on");

    // A preset that no longer works: the world without it and a notice; still watched, so the
    // fix launches again and clears the notice.
    write(dir.path(), "presets/fast.ron", "broken");
    session.apply_changes(ms(40), &[path("presets/fast.ron")], &mut gpu);
    assert!(session.notices().contains("launch"));
    assert!(
        session
            .notices()
            .text()
            .contains("presets/fast.ron is broken"),
        "{}",
        session.notices().text()
    );
    write(dir.path(), "presets/fast.ron", "fast3");
    session.apply_changes(ms(50), &[path("presets/fast.ron")], &mut gpu);
    assert!(!session.notices().contains("launch"), "solved");
    assert!(session.world().find_by_name("launched_fast3").is_some());
}

#[test]
fn play_again_keeps_the_choices_of_the_start_menu() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    session.advance(ms(0)).expect("advance");
    // HARD, then PLAY; the session ends in tick 4 and the results open.
    press(
        &mut session,
        1,
        &[Key::ArrowDown, Key::ArrowRight, Key::ArrowDown, Key::Enter],
    );
    session.advance(ms(100)).expect("the session ends");
    assert_eq!(session.menus().current(), Some("results"));
    press(&mut session, after_grace(100), &[Key::Enter]);
    assert!(!session.is_paused(), "AGAIN");
    assert_eq!(session.app().current_tick(), Tick(0), "a new world");
    assert!(
        session.world().find_by_name("launched_hard").is_some(),
        "launched again with HARD"
    );
}

#[test]
fn the_results_keep_the_finished_world_through_a_hot_reload() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    let mut gpu = NoGpu;
    session.advance(ms(0)).expect("advance");
    press(
        &mut session,
        1,
        &[Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    session.advance(ms(100)).expect("the session ends");
    assert_eq!(session.menus().current(), Some("results"));
    let size = ScreenSize::new(1920, 1080);
    let before = session.overlay(size);

    // The scene changes while the results are open: the summary stays the finished session's.
    write(
        dir.path(),
        "scenes/range.ron",
        &RANGE.replace("\"floor\"", "\"new_floor\""),
    );
    session.apply_changes(ms(200), &[path("scenes/range.ron")], &mut gpu);
    assert_eq!(session.menus().current(), Some("results"));
    assert_eq!(session.app().current_tick(), Tick(LAST_TICK + 1));
    assert!(session.world().find_by_name("floor").is_some());
    assert_eq!(session.game_files().len(), 1, "no world ended");
    let after = session.overlay(size);
    for id in ["saved", "game_tick", "tick"] {
        assert_eq!(texts_of(&after, id), texts_of(&before, id), "{id}");
    }

    // AGAIN builds the world from the scene as it is now.
    press(&mut session, after_grace(100), &[Key::Enter]);
    assert!(!session.is_paused());
    assert!(session.world().find_by_name("new_floor").is_some());
}

#[test]
fn a_press_right_after_the_session_ended_does_not_skip_the_results() {
    let dir = content();
    let mut session = start(dir.path(), options(dir.path()));
    session.advance(ms(0)).expect("advance");
    press(
        &mut session,
        1,
        &[Key::ArrowDown, Key::ArrowDown, Key::Enter],
    );
    session.advance(ms(100)).expect("the session ends");
    assert_eq!(session.menus().current(), Some("results"));
    let size = ScreenSize::new(1920, 1080);
    session.overlay(size);
    let results = ferro_ui::parse_screen(RESULTS, "ui/results.ron").expect("valid");
    let again = results.menu.as_ref().expect("a menu").geometry(size).rows[0];
    let (x, y) = (
        (again.x0 + again.x1) as f32 / 2.0,
        (again.y0 + again.y1) as f32 / 2.0,
    );

    // The jump and the shot of the last moment, on AGAIN: the results stay.
    press(&mut session, 101, &[Key::Space, Key::Enter]);
    session.input(ms(103), SessionInput::Pointer { x, y });
    session.input(
        ms(104),
        SessionInput::Raw(RawInput::mouse_down(MouseButton::Left)),
    );
    assert_eq!(session.menus().current(), Some("results"));
    assert_eq!(session.app().current_tick(), Tick(LAST_TICK + 1));

    // Then a click on AGAIN plays again.
    session.input(
        ms(after_grace(100)),
        SessionInput::Raw(RawInput::mouse_down(MouseButton::Left)),
    );
    assert!(!session.is_paused(), "AGAIN");
    assert_eq!(session.app().current_tick(), Tick(0));
}
