//! The trainer's UI screens in a window session (ADR-0112), without a window: every key of its
//! HUD has a value and its pause and settings menus drive the session.

use std::time::Duration;

use angle_trainer::GAME;
use ferro_app::session::{Session, SessionInput, SessionOptions};
use ferro_core::AssetPath;
use ferro_input::{Key, RawInput};
use ferro_ui::{DrawList, ScreenSize};

fn texts(draw: &DrawList) -> Vec<String> {
    draw.texts().map(|text| text.text.clone()).collect()
}

fn press(session: &mut Session, millis: u64, key: Key) {
    session.input(
        Duration::from_millis(millis),
        SessionInput::Raw(RawInput::key_down(key)),
    );
}

#[test]
fn the_trainer_hud_and_menus_work_in_a_session() {
    let scene = AssetPath::parse("scenes/range_a.ron").expect("path");
    let mut session = Session::start(GAME, GAME.content_root(), SessionOptions::new(scene))
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        session.notices().is_empty(),
        "{:?}",
        session.notices().keys()
    );
    session.advance(Duration::ZERO).expect("advance");
    // Two ticks at 128 Hz.
    session.advance(Duration::from_millis(20)).expect("advance");
    let size = ScreenSize::new(1920, 1080);
    let hud = session.overlay(size);
    assert!(hud.missing_values.is_empty(), "{:?}", hud.missing_values);
    let tick: Vec<&str> = hud.texts_of("tick").map(|t| t.text.as_str()).collect();
    assert_eq!(tick.last(), Some(&"2"));
    let reaction: Vec<&str> = hud
        .texts_of("bot_reaction")
        .map(|t| t.text.as_str())
        .collect();
    assert_eq!(reaction.last(), Some(&"reazione 220 ms"));
    let peek = hud
        .texts_of("bot_peek")
        .last()
        .map(|t| t.text.clone())
        .expect("the bot's peek");
    assert!(
        peek.starts_with("fuori di ") && peek.ends_with(" m"),
        "{peek}"
    );
    assert_eq!(hud.texts_of("recording").count(), 0, "not recording");
    assert!(hud.quads_of("crosshair").count() > 0);

    press(&mut session, 30, Key::Escape);
    let pause = texts(&session.overlay(size));
    for label in ["PAUSA", "RIPRENDI", "IMPOSTAZIONI", "ESCI"] {
        assert!(
            pause.iter().any(|text| text == label),
            "{label} in {pause:?}"
        );
    }
    press(&mut session, 31, Key::ArrowDown);
    press(&mut session, 32, Key::Enter);
    assert_eq!(session.menus().current(), Some("settings"));
    let settings = session.overlay(size);
    assert!(
        settings.missing_values.is_empty(),
        "{:?}",
        settings.missing_values
    );
    let shown = texts(&settings);
    for value in [
        "Sensibilità (Valorant)",
        "0.40",
        "Campo visivo",
        "70°",
        "100%",
        "< Nessuno >",
        "< Sì >",
        "INDIETRO",
    ] {
        assert!(
            shown.iter().any(|text| text == value),
            "{value} in {shown:?}"
        );
    }
    for (time, key) in [
        (33, Key::ArrowDown),
        (34, Key::ArrowDown),
        (35, Key::ArrowDown),
        (36, Key::ArrowDown),
        (37, Key::ArrowRight),
    ] {
        press(&mut session, time, key);
    }
    assert_eq!(session.take_vsync_change(), Some(false), "vsync off");
    press(&mut session, 38, Key::ArrowDown);
    press(&mut session, 39, Key::Enter);
    assert_eq!(session.menus().current(), Some("pause"), "INDIETRO");
    // The pause menu kept its focus on IMPOSTAZIONI: ESCI is the next row.
    press(&mut session, 40, Key::ArrowDown);
    press(&mut session, 41, Key::Enter);
    assert!(session.should_quit(), "ESCI");
    let report = session.finish().expect("finish");
    assert_eq!(report.run.completed_ticks, 2);
}
