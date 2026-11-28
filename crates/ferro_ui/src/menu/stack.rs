//! The stack of open menu screens (start → settings → back), each with its own focus.

use serde::{Deserialize, Serialize};

use super::{MenuAction, MenuEvent, MenuState};

/// One open menu screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuEntry {
    /// Name of the screen (as used in `Open("settings")`).
    pub screen: String,
    /// Its focus.
    pub state: MenuState,
}

/// The menu screens currently open, the last one on top. Empty while the player is in game.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MenuStack {
    entries: Vec<MenuEntry>,
}

impl MenuStack {
    /// No menu open.
    pub fn new() -> Self {
        Self::default()
    }

    /// True if at least one menu screen is open.
    pub fn is_open(&self) -> bool {
        !self.entries.is_empty()
    }

    /// Number of open screens.
    pub fn depth(&self) -> usize {
        self.entries.len()
    }

    /// The open screens, bottom first.
    pub fn entries(&self) -> &[MenuEntry] {
        &self.entries
    }

    /// The screen on top, if any.
    pub fn current(&self) -> Option<&str> {
        self.entries.last().map(|entry| entry.screen.as_str())
    }

    /// The focus of the screen on top.
    pub fn state(&self) -> Option<&MenuState> {
        self.entries.last().map(|entry| &entry.state)
    }

    /// The focus of the screen on top, to pass to [`MenuState::handle`].
    pub fn state_mut(&mut self) -> Option<&mut MenuState> {
        self.entries.last_mut().map(|entry| &mut entry.state)
    }

    /// Opens `screen` on top, focused on its first item.
    pub fn open(&mut self, screen: impl Into<String>) {
        self.entries.push(MenuEntry {
            screen: screen.into(),
            state: MenuState::default(),
        });
    }

    /// Closes the screen on top; false if no screen was open.
    pub fn back(&mut self) -> bool {
        self.entries.pop().is_some()
    }

    /// Closes every screen.
    pub fn close_all(&mut self) {
        self.entries.clear();
    }

    /// Applies the navigation part of `event`: `Open` pushes a screen, `Back` (event or action)
    /// closes the top screen while another one is below it, and `Resume` closes all. Returns the
    /// event when the game still has to handle it: `Changed`, `Play`, `Quit`, `Custom`, and
    /// `Back` (as [`MenuEvent::Back`]) on the only open screen or with none open, which the game
    /// resolves itself (resume from the pause menu, nothing on the start menu).
    pub fn apply(&mut self, event: MenuEvent) -> Option<MenuEvent> {
        match event {
            MenuEvent::Action(MenuAction::Open(screen)) => {
                self.open(screen);
                None
            }
            MenuEvent::Back | MenuEvent::Action(MenuAction::Back) => {
                if self.depth() > 1 {
                    self.back();
                    None
                } else {
                    Some(MenuEvent::Back)
                }
            }
            MenuEvent::Action(MenuAction::Resume) => {
                self.close_all();
                None
            }
            other => Some(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MenuStack;
    use crate::menu::{MenuAction, MenuEvent};
    use crate::value::Value;

    #[test]
    fn open_back_and_resume() {
        let mut stack = MenuStack::new();
        assert!(!stack.is_open());
        stack.open("pause");
        if let Some(state) = stack.state_mut() {
            state.focus = 2;
        }
        assert_eq!(
            stack.apply(MenuEvent::Action(MenuAction::Open("settings".into()))),
            None
        );
        assert_eq!((stack.current(), stack.depth()), (Some("settings"), 2));
        assert_eq!(stack.state().map(|s| s.focus), Some(0));
        assert_eq!(stack.apply(MenuEvent::Back), None);
        assert_eq!(stack.current(), Some("pause"));
        assert_eq!(stack.state().map(|s| s.focus), Some(2), "focus is kept");
        stack.open("settings");
        assert_eq!(stack.apply(MenuEvent::Action(MenuAction::Resume)), None);
        assert!(!stack.is_open());
        assert!(!stack.back());
    }

    #[test]
    fn back_on_the_root_screen_is_left_to_the_game() {
        for root in ["start", "pause"] {
            let mut stack = MenuStack::new();
            stack.open(root);
            for back in [MenuEvent::Back, MenuEvent::Action(MenuAction::Back)] {
                assert_eq!(stack.apply(back), Some(MenuEvent::Back), "{root}");
                assert_eq!((stack.current(), stack.depth()), (Some(root), 1));
            }
            stack.open("settings");
            assert_eq!(stack.apply(MenuEvent::Back), None, "a nested screen closes");
            assert_eq!(stack.current(), Some(root));
        }
        let mut closed = MenuStack::new();
        assert_eq!(closed.apply(MenuEvent::Back), Some(MenuEvent::Back));
        assert!(!closed.is_open());
    }

    #[test]
    fn game_events_pass_through() {
        let mut stack = MenuStack::new();
        stack.open("start");
        for event in [
            MenuEvent::Action(MenuAction::Play),
            MenuEvent::Action(MenuAction::Quit),
            MenuEvent::Action(MenuAction::Custom("main_menu".into())),
            MenuEvent::Changed {
                key: "settings.fov".into(),
                value: Value::Number(90.0),
            },
        ] {
            assert_eq!(stack.apply(event.clone()), Some(event));
        }
        assert_eq!(stack.current(), Some("start"));
    }
}
