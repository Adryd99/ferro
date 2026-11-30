//! The UI screens of a session (ADR-0112): the game's `ui/hud.ron` and menus (`ui/<name>.ron`),
//! the engine's menus for those the game lacks, and the runner's own notice panel; with the
//! keys that drive the menus. The player's crosshair replaces the HUD's (ADR-0176).

use std::collections::BTreeMap;

use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic};
use ferro_input::Key;
use ferro_ui::render::LINE_HEIGHT;
use ferro_ui::{CrosshairStyle, DrawItem, DrawList, MenuInput, Node, Screen, parse_screen};

/// The runner's notice panel (a `notice.text` binding shown while `notice.visible`), drawn over
/// everything else at the bottom of the screen; the session grows it to the lines of the text.
pub const NOTICE_SCREEN: &str = include_str!("notice.ron");

/// The quads of the notice panel that grow upward with its lines.
const NOTICE_QUADS: [&str; 2] = ["notice_panel", "notice_bar"];

/// The text of the notice panel.
const NOTICE_TEXT: &str = "notice_text";

/// Name of the pause menu, opened with Esc.
pub const PAUSE: &str = "pause";

/// Name of the start menu, opened before the first tick when the game has `ui/start.ron`
/// (ADR-0176).
pub const START: &str = "start";

/// Name of the results screen, opened when one of the game's sessions ends and the game has
/// `ui/results.ron` (ADR-0176).
pub const RESULTS: &str = "results";

/// The content path of the screen `name`: `ui/<name>.ron`.
pub fn screen_path(name: &str) -> Option<AssetPath> {
    AssetPath::parse(&format!("ui/{name}.ron")).ok()
}

/// The menu input of a key pressed while a menu is open: arrows or WASD move and change
/// values, Enter or Space confirm, Esc or Backspace go back.
pub fn menu_input(key: Key) -> Option<MenuInput> {
    match key {
        Key::ArrowUp | Key::KeyW => Some(MenuInput::Up),
        Key::ArrowDown | Key::KeyS => Some(MenuInput::Down),
        Key::ArrowLeft | Key::KeyA => Some(MenuInput::Left),
        Key::ArrowRight | Key::KeyD => Some(MenuInput::Right),
        Key::Enter | Key::NumpadEnter | Key::Space => Some(MenuInput::Confirm),
        Key::Escape | Key::Backspace => Some(MenuInput::Back),
        _ => None,
    }
}

/// Fits the notice panel laid out in `draw` (for one line of text, at the bottom of the screen)
/// to a text of `lines` lines: its quads grow upward by one line height of the text
/// (`font_size × LINE_HEIGHT`) for every line after the first. Without the panel's text (no
/// notice shown) nothing changes.
pub(crate) fn fit_notice(draw: &mut DrawList, lines: usize) {
    let Some(font_size) = draw.texts_of(NOTICE_TEXT).next().map(|text| text.font_size) else {
        return;
    };
    let extra = lines.saturating_sub(1) as f32 * font_size * LINE_HEIGHT;
    let extra = extra.round() as i32;
    for item in &mut draw.items {
        if let DrawItem::Quad(quad) = item
            && quad
                .id
                .as_deref()
                .is_some_and(|id| NOTICE_QUADS.contains(&id))
        {
            quad.rect.y0 = quad.rect.y0.saturating_sub(extra);
        }
    }
}

/// Where a screen came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenSource {
    /// The game's content folder.
    Content(AssetPath),
    /// The engine's built-in screens (`ferro_ui::builtin`).
    Builtin,
}

/// A loaded screen.
#[derive(Debug, Clone)]
struct Loaded {
    screen: Screen,
    source: ScreenSource,
}

/// The screens of a session.
#[derive(Debug, Clone)]
pub struct Screens {
    root: ContentRoot,
    /// The HUD as its file holds it.
    hud: Option<Loaded>,
    /// The HUD drawn: the file's with the player's crosshair.
    shown_hud: Option<Screen>,
    /// The player's crosshair, if they chose one.
    crosshair: Option<CrosshairStyle>,
    menus: BTreeMap<String, Loaded>,
    notice: Screen,
}

/// A screen that could not be loaded, with its problems.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenProblem {
    /// The file, or the screen name when it does not exist anywhere.
    pub file: String,
    /// What is wrong (file, line, field).
    pub diagnostics: Vec<Diagnostic>,
}

impl Screens {
    /// The screens of the game whose content folder is `root`: its HUD (none without
    /// `ui/hud.ron`) and the pause menu (the engine's without `ui/pause.ron`), with the
    /// problems of the files that do not load (a broken menu falls back to the engine's).
    pub fn load(root: &ContentRoot) -> (Self, Vec<ScreenProblem>) {
        let notice = parse_screen(NOTICE_SCREEN, "ferro_app/session/notice.ron")
            .expect("the notice screen is valid (tested)");
        let mut screens = Self {
            root: root.clone(),
            hud: None,
            shown_hud: None,
            crosshair: None,
            menus: BTreeMap::new(),
            notice,
        };
        let mut problems = Vec::new();
        match screens.read("hud") {
            Ok(Some(hud)) => screens.put("hud", Some(hud)),
            Ok(None) => tracing::info!("the game has no `ui/hud.ron`: no HUD"),
            Err(problem) => problems.push(problem),
        }
        if let Err(problem) = screens.menu(PAUSE) {
            problems.push(problem);
        }
        (screens, problems)
    }

    /// The HUD, if the game has one, with the player's crosshair.
    pub fn hud(&self) -> Option<&Screen> {
        self.shown_hud.as_ref()
    }

    /// Draws the player's crosshair (`None`: the HUD file's) on every crosshair of the HUD,
    /// now and after every reload.
    pub fn set_crosshair(&mut self, crosshair: Option<&CrosshairStyle>) {
        self.crosshair = crosshair.cloned();
        self.shown_hud = self.styled_hud();
    }

    /// The crosshair of the HUD file (its first), or the default one: where a player's change
    /// starts from.
    pub fn hud_crosshair(&self) -> CrosshairStyle {
        self.hud
            .as_ref()
            .and_then(|loaded| {
                loaded.screen.nodes.iter().find_map(|node| match node {
                    Node::Crosshair { style, .. } => Some(style.clone()),
                    _ => None,
                })
            })
            .unwrap_or_default()
    }

    /// The HUD of the file with the player's crosshair.
    fn styled_hud(&self) -> Option<Screen> {
        let mut screen = self.hud.as_ref()?.screen.clone();
        if let Some(style) = &self.crosshair {
            screen.set_crosshair_style(style);
        }
        Some(screen)
    }

    /// Whether the game's content folder has the screen `name` (`ui/<name>.ron`), loadable or
    /// not: the start menu and the results screen are the game's only (ADR-0176).
    pub fn has_game_screen(&self, name: &str) -> bool {
        screen_path(name).is_some_and(|path| self.root.exists(&path))
    }

    /// The notice panel.
    pub fn notice(&self) -> &Screen {
        &self.notice
    }

    /// Where the menu `name` came from, if it is loaded.
    pub fn source(&self, name: &str) -> Option<&ScreenSource> {
        self.menus.get(name).map(|loaded| &loaded.source)
    }

    /// The menu `name`, loaded the first time it is asked for: `ui/<name>.ron` of the game, or
    /// the engine's screen of that name. A game file that does not load is reported, and the
    /// engine's screen of that name, if any, is used instead.
    pub fn menu(&mut self, name: &str) -> Result<&Screen, ScreenProblem> {
        if !self.menus.contains_key(name) {
            let (loaded, problem) = match self.read(name) {
                Ok(Some(loaded)) => (Some(loaded), None),
                Ok(None) => (builtin(name), None),
                Err(problem) => (builtin(name), Some(problem)),
            };
            match (loaded, problem) {
                (Some(loaded), problem) => {
                    self.menus.insert(name.to_owned(), loaded);
                    if let Some(problem) = problem {
                        return Err(problem);
                    }
                }
                (None, Some(problem)) => return Err(problem),
                (None, None) => {
                    return Err(ScreenProblem {
                        file: format!("ui/{name}.ron"),
                        diagnostics: vec![Diagnostic::error(format!(
                            "no menu screen `{name}`: the game has no `ui/{name}.ron` and the \
                             engine has no built-in screen of that name"
                        ))],
                    });
                }
            }
        }
        Ok(&self.menus[name].screen)
    }

    /// Reads the game's `ui/<name>.ron`: `None` if it does not exist.
    fn read(&self, name: &str) -> Result<Option<Loaded>, ScreenProblem> {
        let Some(path) = screen_path(name) else {
            return Ok(None);
        };
        let text = match self.root.read_to_string(&path) {
            Ok(text) => text,
            Err(ContentError::NotFound { .. }) => return Ok(None),
            Err(error) => {
                return Err(ScreenProblem {
                    file: path.to_string(),
                    diagnostics: vec![error.to_diagnostic()],
                });
            }
        };
        parse_screen(&text, path.path())
            .map(|screen| {
                Some(Loaded {
                    screen,
                    source: ScreenSource::Content(path.clone()),
                })
            })
            .map_err(|error| ScreenProblem {
                file: path.to_string(),
                diagnostics: error.diagnostics,
            })
    }

    /// Reads again the loaded screens among `changed` (hot reload): `Ok` for those that load
    /// now, the problems of those that do not (they keep their last good version). A deleted
    /// file gives back the engine's screen, or no HUD.
    pub fn reload(&mut self, changed: &[AssetPath]) -> Vec<(AssetPath, Result<(), ScreenProblem>)> {
        let mut outcomes = Vec::new();
        for path in changed {
            let Some(name) = path
                .path()
                .strip_prefix("ui/")
                .and_then(|file| file.strip_suffix(".ron"))
                .filter(|name| !name.contains('/'))
            else {
                continue;
            };
            let is_hud = name == "hud";
            if !is_hud && !self.menus.contains_key(name) {
                continue;
            }
            let outcome = match self.read(name) {
                Ok(Some(loaded)) => {
                    self.put(name, Some(loaded));
                    Ok(())
                }
                Ok(None) => {
                    self.put(name, if is_hud { None } else { builtin(name) });
                    Ok(())
                }
                Err(problem) => Err(problem),
            };
            outcomes.push((path.clone(), outcome));
        }
        outcomes
    }

    fn put(&mut self, name: &str, loaded: Option<Loaded>) {
        if name == "hud" {
            self.hud = loaded;
            self.shown_hud = self.styled_hud();
        } else {
            match loaded {
                Some(loaded) => {
                    self.menus.insert(name.to_owned(), loaded);
                }
                None => {
                    self.menus.remove(name);
                }
            }
        }
    }
}

/// The engine's screen `name`, if there is one (they are tested to be valid).
fn builtin(name: &str) -> Option<Loaded> {
    let screen = ferro_ui::builtin::screen(name)?.ok()?;
    Some(Loaded {
        screen,
        source: ScreenSource::Builtin,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ferro_core::{AssetPath, ContentRoot};
    use ferro_input::Key;
    use ferro_ui::{CrosshairStyle, DrawList, MenuInput, Node, ScreenSize, Values};

    use super::{NOTICE_SCREEN, PAUSE, START, ScreenSource, Screens, fit_notice, menu_input};

    #[test]
    fn the_players_crosshair_replaces_the_huds_and_survives_a_reload() {
        let dir = tempfile::tempdir().expect("folder");
        fs::create_dir_all(dir.path().join("ui")).expect("folder");
        let hud = dir.path().join("ui/hud.ron");
        fs::write(
            &hud,
            r##"Screen(nodes: [Crosshair(id: "c", style: (color: "#00FFFF", gap: 4))])"##,
        )
        .expect("write");
        let root = ContentRoot::new(dir.path());
        let (mut screens, _) = Screens::load(&root);
        assert_eq!(screens.hud_crosshair().gap, 4.0);
        let player = CrosshairStyle {
            gap: 1.0,
            ..CrosshairStyle::default()
        };
        screens.set_crosshair(Some(&player));
        let style = |screens: &Screens| match screens.hud().and_then(|s| s.node("c")) {
            Some(Node::Crosshair { style, .. }) => style.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(style(&screens), player);
        assert_eq!(screens.hud_crosshair().gap, 4.0, "the file's stays");
        fs::write(
            &hud,
            r#"Screen(nodes: [Crosshair(id: "c", style: (gap: 9))])"#,
        )
        .expect("write");
        let path = AssetPath::parse("ui/hud.ron").expect("path");
        assert!(screens.reload(std::slice::from_ref(&path))[0].1.is_ok());
        assert_eq!(style(&screens), player, "kept after a reload");
        assert_eq!(screens.hud_crosshair().gap, 9.0);
        screens.set_crosshair(None);
        assert_eq!(style(&screens).gap, 9.0);
        assert!(screens.has_game_screen("hud"));
        assert!(
            !screens.has_game_screen(START),
            "the engine's start is not the game's"
        );
    }

    #[test]
    fn menu_keys() {
        assert_eq!(menu_input(Key::ArrowUp), Some(MenuInput::Up));
        assert_eq!(menu_input(Key::KeyS), Some(MenuInput::Down));
        assert_eq!(menu_input(Key::KeyA), Some(MenuInput::Left));
        assert_eq!(menu_input(Key::ArrowRight), Some(MenuInput::Right));
        assert_eq!(menu_input(Key::Enter), Some(MenuInput::Confirm));
        assert_eq!(menu_input(Key::Space), Some(MenuInput::Confirm));
        assert_eq!(menu_input(Key::Escape), Some(MenuInput::Back));
        assert_eq!(menu_input(Key::Backspace), Some(MenuInput::Back));
        assert_eq!(menu_input(Key::KeyQ), None);
    }

    #[test]
    fn the_notice_screen_is_valid() {
        let screen = ferro_ui::parse_screen(NOTICE_SCREEN, "notice.ron").expect("valid");
        assert!(screen.menu.is_none());
    }

    #[test]
    fn the_notice_panel_sits_at_the_bottom_and_grows_up_to_its_lines() {
        let screen = ferro_ui::parse_screen(NOTICE_SCREEN, "notice.ron").expect("valid");
        let size = ScreenSize::new(2560, 1440);
        let values = |text: &str| {
            Values::new()
                .with("notice.visible", true)
                .with("notice.text", text)
        };
        let panel = |draw: &DrawList| draw.quads_of("notice_panel").next().expect("a panel").rect;
        let mut one = ferro_ui::layout(&screen, size, &values("one line"), None);
        fit_notice(&mut one, 1);
        let rect = panel(&one);
        // 24 reference pixels from the bottom, one line of 20-pixel text with its padding; the
        // scale of 2560x1440 is 4/3.
        assert_eq!((rect.y1, rect.height()), (1440 - 32, 64), "{rect:?}");
        let text = one.texts_of("notice_text").last().expect("a text");
        assert_eq!(
            text.pivot,
            [0.0, 1.0],
            "the text grows upward from the bottom"
        );

        let mut three = ferro_ui::layout(&screen, size, &values("a\nb\nc"), None);
        fit_notice(&mut three, 3);
        let grown = panel(&three);
        let line = 20.0 * 4.0 / 3.0 * ferro_ui::render::LINE_HEIGHT;
        assert_eq!(grown.y1, rect.y1, "the bottom stays");
        assert_eq!(grown.y0, rect.y0 - (2.0 * line).round() as i32);
        let bar = three.quads_of("notice_bar").next().expect("the bar").rect;
        assert_eq!((bar.y0, bar.y1), (grown.y0, grown.y1));

        let mut hidden = ferro_ui::layout(&screen, size, &Values::new(), None);
        fit_notice(&mut hidden, 3);
        assert!(hidden.items.is_empty(), "no notice, nothing drawn");
    }

    #[test]
    fn game_screens_win_and_engine_menus_fill_in() {
        let dir = tempfile::tempdir().expect("folder");
        let root = ContentRoot::new(dir.path());
        let (mut screens, problems) = Screens::load(&root);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(screens.hud().is_none(), "no ui/hud.ron, no HUD");
        assert_eq!(screens.source(PAUSE), Some(&ScreenSource::Builtin));
        assert!(screens.menu("settings").is_ok(), "the engine's settings");
        assert!(screens.menu("credits").is_err(), "no such screen anywhere");

        fs::create_dir_all(dir.path().join("ui")).expect("folder");
        fs::write(
            dir.path().join("ui/hud.ron"),
            "Screen(nodes: [Text(text: Literal(\"HUD\"))])",
        )
        .expect("write");
        fs::write(
            dir.path().join("ui/pause.ron"),
            "Screen(nodes: [Rect(colour: \"#000\")])",
        )
        .expect("write");
        let (screens, problems) = Screens::load(&root);
        assert!(screens.hud().is_some());
        assert_eq!(problems.len(), 1, "the broken pause menu");
        assert_eq!(problems[0].file, "ui/pause.ron");
        assert!(problems[0].diagnostics[0].line.is_some(), "{problems:?}");
        assert_eq!(
            screens.source(PAUSE),
            Some(&ScreenSource::Builtin),
            "the engine's pause menu stands in"
        );
    }

    #[test]
    fn loaded_screens_reload_and_keep_their_last_good_version() {
        let dir = tempfile::tempdir().expect("folder");
        fs::create_dir_all(dir.path().join("ui")).expect("folder");
        let pause = dir.path().join("ui/pause.ron");
        fs::write(&pause, "Screen(nodes: [Rect(color: \"#000000\")])").expect("write");
        let root = ContentRoot::new(dir.path());
        let (mut screens, _) = Screens::load(&root);
        let path = AssetPath::parse("ui/pause.ron").expect("path");
        assert_eq!(
            screens.source(PAUSE),
            Some(&ScreenSource::Content(path.clone()))
        );

        fs::write(&pause, "Screen(nodes: [Rect(color: \"#00000\")])").expect("write");
        let outcomes = screens.reload(std::slice::from_ref(&path));
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].1.is_err(), "a bad color");
        assert_eq!(screens.menu(PAUSE).expect("kept").nodes.len(), 1);

        fs::write(&pause, "Screen(nodes: [])").expect("write");
        assert!(screens.reload(std::slice::from_ref(&path))[0].1.is_ok());
        assert!(screens.menu(PAUSE).expect("new").nodes.is_empty());

        fs::remove_file(&pause).expect("remove");
        assert!(screens.reload(std::slice::from_ref(&path))[0].1.is_ok());
        assert_eq!(screens.source(PAUSE), Some(&ScreenSource::Builtin));
        let other = AssetPath::parse("materials/x.ron").expect("path");
        assert!(screens.reload(&[other]).is_empty(), "not a screen");
    }
}
