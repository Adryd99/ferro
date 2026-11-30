//! The start menu, the results and the game's files of a session (ADR-0176): `Play` builds the
//! world of the chosen scene and gives it the game's `launch`, `Custom("start")` goes back to the
//! start menu, the end of one of the game's sessions writes its files and opens the results.

use std::time::Duration;

use ferro_input::{LookSettings, RawInput};
use ferro_scene::Dependency;
use ferro_ui::{MenuInput, Value};

use super::{Notice, RESULTS, START, Session, screen_notice};
use crate::hooks::{OutputReason, utc_stamp, write_game_files};

/// How long after the results open on their own a confirm (Enter, Space) or a click does not
/// press their buttons (ADR-0176): the player was still playing, and a jump or a shot of the
/// last moment must not skip the summary.
pub const RESULTS_GRACE: Duration = Duration::from_millis(500);

/// The notice of a `launch` that failed: the game's reason on a line of its own.
pub(super) fn launch_notice(message: String) -> Notice {
    Notice {
        title: "the choices of the start menu cannot be applied".to_owned(),
        lines: vec![message],
    }
}

impl Session {
    /// Applies a choice of the start menu (`start.*`).
    pub(super) fn change_choice(&mut self, key: &str, value: &Value) {
        match self.launch.set(key, value) {
            Ok(()) => {
                self.notices.clear("launch");
                tracing::info!(choice = key, value = %value, "start menu choice");
            }
            Err(message) => {
                self.notices.set(
                    "launch",
                    Notice {
                        title: message,
                        lines: Vec::new(),
                    },
                );
            }
        }
    }

    /// Refuses, with a notice, what a recorded session cannot do: play another world.
    fn refuse_while_recording(&mut self) -> bool {
        if self.record.is_none() {
            return false;
        }
        self.notices.set(
            "launch",
            Notice {
                title: "a recorded session plays one world: quit to save the recording".to_owned(),
                lines: Vec::new(),
            },
        );
        true
    }

    /// `Play` on the start menu or the results (ADR-0176): the world of the chosen scene, built
    /// again unless it never ran a tick nor received a launch, with the game's `launch` hook
    /// applied to it; then the game goes on. A scene that does not load or a launch that fails
    /// keep the menu open with a notice.
    pub(super) fn play(&mut self, now: Duration) {
        if self.refuse_while_recording() {
            return;
        }
        let scene = self.launch.scene().unwrap_or_else(|| self.scene.clone());
        // A changed sensitivity reaches the world only when one is built (ADR-0176).
        let same_look = self
            .app
            .world()
            .get_resource::<LookSettings>()
            .is_none_or(|look| *look == self.settings.look());
        let fresh =
            !self.launched && self.completed_ticks() == 0 && scene == self.scene && same_look;
        if !fresh && let Err(lines) = self.rebuild(now, &scene) {
            self.notices.set(
                "launch",
                Notice {
                    title: format!("{scene} cannot be played"),
                    lines,
                },
            );
            return;
        }
        if let Err(message) = self.apply_launch() {
            self.notices.set("launch", launch_notice(message));
            return;
        }
        self.notices.clear("launch");
        tracing::info!(scene = %self.scene, "playing");
        self.resume(now);
    }

    /// Runs the game's `launch` hook on the current world with the start menu's choices. The
    /// files the choices name become dependencies of the world, as if the scene read them, even
    /// when the launch fails: a change to one of them (the chosen preset) rebuilds the world and
    /// launches it again (ADR-0176).
    pub(super) fn apply_launch(&mut self) -> Result<(), String> {
        self.launched = true;
        for file in self.launch.files(&self.root) {
            self.dependencies.entry(file).or_insert(Dependency::Prefab);
        }
        let Some(hook) = self.app.hooks().launch else {
            return Ok(());
        };
        hook(self.app.world_mut(), &self.root, self.launch.values())
    }

    /// Whether `input` on the menu `name` at the clock time `now` is a press the results ignore
    /// because they opened on their own less than [`RESULTS_GRACE`] ago.
    pub(super) fn in_results_grace(&self, name: &str, now: Duration, input: MenuInput) -> bool {
        name == RESULTS
            && matches!(input, MenuInput::Confirm | MenuInput::PointerPress { .. })
            && self.results_grace.is_some_and(|until| now < until)
    }

    /// `Custom("start")` (ADR-0176): back to the game's start menu; the world stays as it is
    /// until the next `Play` builds a new one.
    pub(super) fn back_to_start(&mut self) {
        if self.refuse_while_recording() {
            return;
        }
        if !self.screens.has_game_screen(START) {
            self.log_once("`Custom(\"start\")`: the game has no `ui/start.ron`".to_owned());
            return;
        }
        match self.screens.menu(START) {
            Ok(screen) => {
                self.launch.fill_from(screen);
                self.menus.close_all();
                self.menus.open(START);
                tracing::info!(tick = self.app.current_tick().0, "back to the start menu");
            }
            Err(problem) => screen_notice(&mut self.notices, &problem),
        }
    }

    /// One of the game's sessions ended in the tick just run (ADR-0176): its files are
    /// written and the game's results screen opens, if it has one (no tick runs while it is
    /// open); for [`RESULTS_GRACE`] a confirm or a click does not press its buttons.
    pub(super) fn session_ended(&mut self, now: Duration) {
        tracing::info!(
            tick = self.app.current_tick().0,
            "a session of the game ended"
        );
        self.write_game_files(OutputReason::SessionEnded, now);
        if self.quit || !self.screens.has_game_screen(RESULTS) {
            return;
        }
        if let Err(problem) = self.screens.menu(RESULTS) {
            screen_notice(&mut self.notices, &problem);
            return;
        }
        self.timeline.push(now, RawInput::FocusLost);
        self.timeline.pause(now);
        self.menus.close_all();
        self.menus.open(RESULTS);
        self.results_grace = Some(now + RESULTS_GRACE);
    }

    /// Asks the game for its files and writes them in the run's output folder with the names
    /// the runner picks (ADR-0176), listed in the `run.json` of the current world; nothing
    /// without an output folder. Problems are shown.
    pub(super) fn write_game_files(&mut self, reason: OutputReason, now: Duration) {
        let Some(out) = self.run.out_dir.clone() else {
            return;
        };
        let files = match self.app.hooks().output(self.app.world(), reason) {
            Ok(files) if files.is_empty() => return,
            Ok(files) => files,
            Err(message) => {
                self.notices.set(
                    "output",
                    Notice {
                        title: format!("the game's files cannot be written: {message}"),
                        lines: Vec::new(),
                    },
                );
                return;
            }
        };
        match write_game_files(&out, &self.stamp(now), &files) {
            Ok(paths) => {
                for path in &paths {
                    tracing::info!(file = %path.display(), "the game wrote a file");
                    if let (Some(recorder), Ok(relative)) =
                        (self.recorder.as_mut(), path.strip_prefix(&out))
                    {
                        recorder.add_file(relative.to_string_lossy().replace('\\', "/"));
                    }
                }
                self.notices.clear("output");
                self.game_files.extend(paths);
            }
            Err(error) => {
                self.notices.set(
                    "output",
                    Notice {
                        title: format!("the game's files cannot be written: {error}"),
                        lines: Vec::new(),
                    },
                );
            }
        }
    }

    /// The stamp of the game's files written at the clock time `now`: the date and time of the
    /// wall clock in UTC, or the tick without one.
    fn stamp(&self, now: Duration) -> String {
        match self.started_at {
            Some(start) => utc_stamp(start + now),
            None => format!("tick-{}", self.app.current_tick().0),
        }
    }
}
