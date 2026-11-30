//! The trainer in a window session, without a window (ADR-0176, ADR-0178, ADR-0179): its
//! settings as the base of the player's, the start menu with a drill and a preset, the HUD bound
//! to the trainer's keys, the results with the JSON history of the session, the sounds of the
//! events in `events.jsonl`, and the settings saved in the player's file. A fake clock drives the
//! session; no test opens a window or touches the user's real settings file.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use angle_trainer::play::load_preset;
use angle_trainer::{Difficulty, GAME, PeekWeights, SessionSummary, sounds};
use ferro_app::EventLine;
use ferro_app::session::{PlayerSettings, Session, SessionInput, SessionOptions, UserSettings};
use ferro_core::{AssetPath, Tick};
use ferro_input::{Key, RawInput, SensitivitySetting};
use ferro_ui::{DrawList, MenuItem, Node, Screen, ScreenSize, TextSource};

/// One frame of eight ticks at 128 Hz (the catch-up limit), in nanoseconds.
const FRAME_NS: u64 = 8 * 7_812_500;

/// 2026-11-29 12:00:00 UTC.
fn noon() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_795_953_600)
}

/// A session of the training map as `ferro run` starts it: the trainer's settings, the start
/// menu, run files in `out` and the wall clock at noon.
fn options(out: &Path) -> SessionOptions {
    let root = GAME.content_root();
    SessionOptions {
        settings: PlayerSettings::for_game(&GAME, &root).expect("the trainer's settings"),
        start_menu: true,
        out_dir: Some(out.to_path_buf()),
        started_at: Some(noon()),
        ..SessionOptions::new(AssetPath::parse("scenes/trainer_map.ron").expect("a path"))
    }
}

fn start(options: SessionOptions) -> Session {
    Session::start(GAME, GAME.content_root(), options).unwrap_or_else(|error| panic!("{error}"))
}

/// Presses `keys` one millisecond apart from `millis`.
fn press(session: &mut Session, millis: u64, keys: &[Key]) {
    for (step, key) in keys.iter().enumerate() {
        session.input(
            Duration::from_millis(millis + step as u64),
            SessionInput::Raw(RawInput::key_down(*key)),
        );
    }
}

/// Frames of eight ticks from `from` until `done` or `frames` frames; the clock time after.
fn play(
    session: &mut Session,
    from: Duration,
    frames: u64,
    done: impl Fn(&Session) -> bool,
) -> Duration {
    let mut now = from;
    for _ in 0..frames {
        if done(session) {
            break;
        }
        now += Duration::from_nanos(FRAME_NS);
        session.advance(now).expect("advance");
    }
    now
}

fn texts(draw: &DrawList) -> Vec<String> {
    draw.texts().map(|text| text.text.clone()).collect()
}

/// The texts of the node `id`, once each: a text with a shadow is drawn twice, the shadow first.
fn text_of(draw: &DrawList, id: &str) -> Vec<String> {
    let mut texts: Vec<String> = draw.texts_of(id).map(|text| text.text.clone()).collect();
    texts.dedup();
    texts
}

/// From the start menu: the drill of the duel (the last scene), the preset `presses` steps to
/// the left of the scene's own (0: the scene's), then PLAY.
fn choose_duel(session: &mut Session, presses: usize, at: u64) {
    let mut keys = vec![Key::ArrowLeft, Key::ArrowDown];
    keys.extend(std::iter::repeat_n(Key::ArrowLeft, presses));
    keys.extend([Key::ArrowDown, Key::Enter]);
    press(session, at, &keys);
}

/// The keys `screen` reads: bound texts and bars, visibility flags, menu rows.
fn keys_of(screen: &Screen) -> Vec<String> {
    let mut keys = Vec::new();
    for node in &screen.nodes {
        match node {
            Node::Text {
                text: TextSource::Bind { key, .. },
                ..
            } => keys.push(key.clone()),
            Node::Bar { value, .. } => keys.push(value.clone()),
            _ => {}
        }
        keys.extend(node.visible_key().map(str::to_owned));
    }
    for item in screen.menu.iter().flat_map(|menu| &menu.items) {
        if let MenuItem::Slider { key, .. } | MenuItem::Choice { key, .. } = item {
            keys.push(key.clone());
        }
    }
    keys
}

#[test]
fn every_screen_of_the_trainer_reads_keys_that_exist() {
    let runner = [
        "frame.fps",
        "frame.ms",
        "run.tick",
        "run.paused",
        "run.recording",
        "run.saved",
        "run.saved_file",
        "game.title",
        "notice.visible",
        "notice.text",
        "start.scene",
        angle_trainer::play::DIFFICULTY_CHOICE,
    ];
    let root = GAME.content_root();
    for name in ["hud", "start", "pause", "settings", "results"] {
        let file = format!("ui/{name}.ron");
        let text = root
            .read_to_string(&AssetPath::parse(&file).expect("a path"))
            .expect("the screen");
        let screen = ferro_ui::parse_screen(&text, &file).unwrap_or_else(|error| {
            panic!(
                "{file}:\n{}",
                error
                    .diagnostics
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
        for key in keys_of(&screen) {
            assert!(
                angle_trainer::hud::kind_of(&key).is_some()
                    || runner.contains(&key.as_str())
                    || ferro_app::session::KEYS.contains(&key.as_str()),
                "{file} reads `{key}`, which neither the trainer nor the runner gives"
            );
        }
    }
}

#[test]
fn the_trainers_settings_are_the_base_of_the_players() {
    let settings = PlayerSettings::for_game(&GAME, &GAME.content_root()).expect("valid");
    assert_eq!(settings.sensitivity, SensitivitySetting::Valorant(0.4));
    assert!(!settings.invert_y);
    let fov = settings.fov.expect("Valorant's field of view");
    assert!((fov - 70.5328).abs() < 1e-3, "{fov}");
    let crosshair = settings.crosshair.expect("the settings' crosshair");
    assert_eq!(crosshair.color.to_string(), "#00FFFF");
    assert!(!crosshair.dot);
}

#[test]
fn the_start_menu_plays_a_drill_with_a_preset_that_keeps_its_peek() {
    let out = tempfile::tempdir().expect("folder");
    let mut session = start(options(out.path()));
    assert_eq!(session.menus().current(), Some("start"));
    session.advance(Duration::ZERO).expect("advance");
    let menu = session.overlay(ScreenSize::new(1920, 1080));
    let shown = texts(&menu);
    for label in [
        "TRAINER ANGOLI",
        "< Sessione standard >",
        "< Della scena >",
        "GIOCA",
    ] {
        assert!(
            shown.iter().any(|text| text == label),
            "{label} in {shown:?}"
        );
    }
    assert!(menu.missing_values.is_empty(), "{:?}", menu.missing_values);
    // The duel and Pro (one to the left of the scene's own).
    choose_duel(&mut session, 1, 1);
    assert!(
        !session.is_paused(),
        "playing: {:?}",
        session.notices().keys()
    );
    assert_eq!(session.scene().to_string(), "scenes/drills/duel.ron");
    let world = session.world();
    let difficulty = world
        .find_by_name("session/difficulty")
        .expect("the duel's bot");
    let bot = world
        .get::<Difficulty>(difficulty)
        .expect("a difficulty")
        .clone();
    let pro = load_preset(&GAME.content_root(), "difficulty/pro.ron").expect("the preset");
    assert_eq!(
        bot,
        Difficulty {
            peek_weights: PeekWeights {
                hold: 1,
                ..PeekWeights::default()
            },
            ..pro
        },
        "the preset's bot, holding as the duel does"
    );
}

#[test]
fn the_hud_shows_the_round_then_the_results_and_the_history_of_the_session() {
    let out = tempfile::tempdir().expect("folder");
    let mut session = start(options(out.path()));
    session.advance(Duration::ZERO).expect("advance");
    // The duel with the scene's own bot: it holds and kills a passive player at tick 175.
    choose_duel(&mut session, 0, 1);
    assert!(!session.is_paused());
    let size = ScreenSize::new(1920, 1080);
    let resumed = Duration::from_millis(5);
    // Into the round: tick 96.
    let now = play(&mut session, resumed, 12, |session| {
        session.app().current_tick() >= Tick(96)
    });
    let hud = session.overlay(size);
    assert_eq!(text_of(&hud, "round"), ["ROUND 1"]);
    assert_eq!(text_of(&hud, "rounds"), ["di 1"]);
    assert_eq!(
        text_of(&hud, "round_time_label"),
        ["SECONDI"],
        "a live round"
    );
    assert_eq!(text_of(&hud, "kills"), ["0 uccisi"]);
    assert_eq!(text_of(&hud, "health"), ["100"]);
    assert_eq!(text_of(&hud, "ammo"), ["25"]);
    assert_eq!(text_of(&hud, "magazine"), ["/ 25"]);
    assert_eq!(text_of(&hud, "reserve_infinite"), ["∞"]);
    assert!(text_of(&hud, "reserve").is_empty(), "an infinite reserve");
    assert!(
        text_of(&hud, "outcome_death").is_empty(),
        "no round ended yet"
    );
    let allowed = ["stats.accuracy", "stats.reaction_ms"];
    for key in &hud.missing_values {
        assert!(
            allowed.contains(&key.as_str()),
            "{key} has no value: {:?}",
            hud.missing_values
        );
    }
    // The bot fires at tick 175 and the player dies: the session ends, the results open.
    let now = play(&mut session, now, 20, Session::is_paused);
    assert_eq!(session.menus().current(), Some("results"));
    assert_eq!(session.app().current_tick(), Tick(176));
    let history = out.path().join("sessions/2026-11-29_12-00-01.json");
    assert_eq!(session.game_files(), std::slice::from_ref(&history));
    let summary: SessionSummary =
        serde_json::from_str(&fs::read_to_string(&history).expect("written")).expect("a summary");
    assert_eq!(
        (summary.deaths, summary.kills, summary.rounds.len()),
        (1, 0, 1)
    );
    assert_eq!(summary.ended, Some(Tick(175)));
    let results = session.overlay(size);
    assert_eq!(text_of(&results, "summary_title"), ["SESSIONE FINITA"]);
    assert_eq!(text_of(&results, "summary_deaths"), ["1"]);
    assert_eq!(text_of(&results, "outcome_death"), ["SEI STATO ELIMINATO"]);
    let saved = text_of(&results, "summary_history");
    assert!(
        saved[0].ends_with("sessions/2026-11-29_12-00-01.json"),
        "{saved:?}"
    );
    // ESCI: the run ends without another file (the session is over).
    let millis = u64::try_from(now.as_millis()).expect("short");
    press(&mut session, millis + 1, &[Key::ArrowUp, Key::Enter]);
    assert!(session.should_quit());
    let report = session.finish().expect("finish");
    assert_eq!(report.game_files, [history]);

    // The sounds of the round are lines of events.jsonl: requests and what the engine played.
    let lines: Vec<EventLine> = fs::read_to_string(out.path().join("events.jsonl"))
        .expect("events")
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event line"))
        .collect();
    let requested: Vec<(u64, String)> = lines
        .iter()
        .filter(|line| line.kind == "PlaySound")
        .map(|line| {
            (
                line.tick.0,
                line.data["sound"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        requested,
        [
            (64, sounds::ROUND_START.to_owned()),
            (175, sounds::BOT_SHOT.to_owned()),
            (175, sounds::ROUND_END.to_owned()),
        ]
    );
    let played = lines
        .iter()
        .filter(|line| line.kind == "SoundPlayed")
        .count();
    assert_eq!(played, 3, "the null backend plays every request");
}

#[test]
fn the_settings_menu_imports_the_sensitivity_and_saves_it_for_the_next_session() {
    let out = tempfile::tempdir().expect("folder");
    let file = out.path().join("player/settings.ron");
    let mut session = start(SessionOptions {
        settings_file: Some(file.clone()),
        ..options(out.path())
    });
    session.advance(Duration::ZERO).expect("advance");
    // IMPOSTAZIONI of the start menu.
    press(&mut session, 1, &[Key::ArrowUp, Key::ArrowUp, Key::Enter]);
    assert_eq!(session.menus().current(), Some("settings"));
    let settings = session.overlay(ScreenSize::new(1920, 1080));
    assert!(
        settings.missing_values.is_empty(),
        "{:?}",
        settings.missing_values
    );
    let shown = texts(&settings);
    for value in [
        "Sensibilità (Valorant)",
        "0.40",
        "Sensibilità (CS2)",
        "1.27",
        "Campo visivo (16:9)",
        "103°",
        "< Ciano >",
        "< No >",
        "100%",
        "< Nessuno >",
        "INDIETRO",
    ] {
        assert!(
            shown.iter().any(|text| text == value),
            "{value} in {shown:?}"
        );
    }
    // The CS2 row, two steps up: 1.29 in CS2, the same turn on the Valorant row.
    press(
        &mut session,
        10,
        &[Key::ArrowDown, Key::ArrowRight, Key::ArrowRight],
    );
    assert_eq!(
        session.settings().sensitivity,
        SensitivitySetting::Cs2(1.29)
    );
    let saved = UserSettings::load(&file).expect("valid").expect("written");
    assert_eq!(saved.sensitivity, Some(SensitivitySetting::Cs2(1.29)));
    let shown = texts(&session.overlay(ScreenSize::new(1920, 1080)));
    assert!(
        shown.iter().any(|text| text == "0.41"),
        "1.29 × 0.022 / 0.07: {shown:?}"
    );
    session.finish().expect("finish");

    let again = start(SessionOptions {
        settings_file: Some(file),
        ..options(out.path())
    });
    assert_eq!(again.settings().sensitivity, SensitivitySetting::Cs2(1.29));
}
