//! Built-in screens in RON, shipped with the engine and validated by its tests: a sample HUD and
//! the v1 menus (start, pause, settings). They are engine samples with English labels, used by
//! tests and tools and as templates: a game ships its own copies in its `content/ui/` folder
//! with its player-facing texts (in Italian for the angle trainer, ADR-0004).

use crate::model::Screen;
use crate::validate::{ScreenError, parse_screen};

/// RON source of the sample HUD (`content/ui/hud.ron`).
pub const HUD: &str = include_str!("../content/ui/hud.ron");
/// RON source of the start menu (`content/ui/start.ron`).
pub const START_MENU: &str = include_str!("../content/ui/start.ron");
/// RON source of the pause menu (`content/ui/pause.ron`).
pub const PAUSE_MENU: &str = include_str!("../content/ui/pause.ron");
/// RON source of the settings menu (`content/ui/settings.ron`).
pub const SETTINGS_MENU: &str = include_str!("../content/ui/settings.ron");

/// Every built-in screen as `(name, file, RON source)`; the name is the one used by
/// `MenuAction::Open`.
pub const ALL: [(&str, &str, &str); 4] = [
    ("hud", "ui/hud.ron", HUD),
    ("start", "ui/start.ron", START_MENU),
    ("pause", "ui/pause.ron", PAUSE_MENU),
    ("settings", "ui/settings.ron", SETTINGS_MENU),
];

/// Parses the built-in screen called `name` (`hud`, `start`, `pause` or `settings`).
pub fn screen(name: &str) -> Option<Result<Screen, ScreenError>> {
    ALL.iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, file, text)| parse_screen(text, file))
}

#[cfg(test)]
mod tests {
    use super::{ALL, screen};
    use crate::layout::{ScreenSize, layout};
    use crate::menu::{MenuAction, MenuItem, MenuStack, MenuState};
    use crate::value::{Value, Values};

    #[test]
    fn every_builtin_screen_is_valid() {
        for (name, _, _) in ALL {
            let parsed = screen(name).expect("known name");
            assert!(
                parsed.is_ok(),
                "{name}: {}",
                parsed.err().map(|e| e.to_string()).unwrap_or_default()
            );
        }
        assert!(screen("nope").is_none());
    }

    #[test]
    fn sample_hud_binds_the_trainer_stats() {
        let hud = screen("hud").and_then(Result::ok).expect("hud");
        let values = Values::new()
            .with("stats.accuracy", 72.4)
            .with("stats.reaction_ms", 213.0)
            .with("session.time_left", 42.5)
            .with("stats.kills", 17)
            .with("stats.headshot_rate", 41.0)
            .with("player.health", 100)
            .with("weapon.ammo", 25)
            .with("weapon.reserve", 90)
            .with("fx.headshot", false);
        let list = layout(&hud, ScreenSize::new(1920, 1080), &values, None);
        assert!(list.missing_values.is_empty(), "{:?}", list.missing_values);
        let texts: Vec<_> = list.texts().map(|t| t.text.as_str()).collect();
        for expected in [
            "72%",
            "213 ms",
            "42.5",
            "17 KILLS",
            "41% HEADSHOTS",
            "100",
            "25",
            "/ 90",
        ] {
            assert!(texts.contains(&expected), "{expected} in {texts:?}");
        }
        assert!(
            !texts.contains(&"HEADSHOT"),
            "marker hidden while fx.headshot is false"
        );
        assert!(list.quads_of("crosshair").count() > 0);
    }

    #[test]
    fn settings_menu_edits_the_v1_settings() {
        let settings = screen("settings").and_then(Result::ok).expect("settings");
        let menu = settings.menu.expect("menu");
        let keys: Vec<_> = menu
            .items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Slider { key, .. } | MenuItem::Choice { key, .. } => Some(key.as_str()),
                MenuItem::Button { .. } => None,
            })
            .collect();
        assert_eq!(
            keys,
            [
                "settings.sensitivity",
                "settings.fov",
                "settings.volume",
                "settings.resolution",
                "settings.frame_cap"
            ]
        );
        let size = ScreenSize::new(1920, 1080);
        let values = Values::new().with("settings.sensitivity", 0.4);
        let mut state = MenuState::default();
        let event = state.handle(&menu, crate::MenuInput::Right, &values, size);
        assert_eq!(
            event,
            Some(crate::MenuEvent::Changed {
                key: "settings.sensitivity".into(),
                value: Value::Number(0.41)
            })
        );
    }

    #[test]
    fn start_to_settings_and_back() {
        let start = screen("start").and_then(Result::ok).expect("start");
        let start_menu = start.menu.expect("menu");
        let mut stack = MenuStack::new();
        stack.open("start");
        let size = ScreenSize::new(1920, 1080);
        let values = Values::new();
        let state = stack.state_mut().expect("open");
        state.handle(&start_menu, crate::MenuInput::Down, &values, size);
        let event = state.handle(&start_menu, crate::MenuInput::Confirm, &values, size);
        assert_eq!(
            event,
            Some(crate::MenuEvent::Action(MenuAction::Open(
                "settings".into()
            )))
        );
        assert_eq!(event.and_then(|e| stack.apply(e)), None);
        assert_eq!(stack.current(), Some("settings"));
        assert!(screen(stack.current().unwrap_or_default()).is_some());
        stack.apply(crate::MenuEvent::Back);
        assert_eq!(
            (stack.current(), stack.state().map(|s| s.focus)),
            (Some("start"), Some(1))
        );
    }
}
