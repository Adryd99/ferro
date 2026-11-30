//! What a game gives the runners besides its systems (ADR-0176): its live settings, the values
//! of its HUD, the end of its sessions, the files it writes and what its start menu chooses.
//!
//! The game's `setup` registers them on the builder ([`crate::AppBuilder::hooks_mut`]); the app
//! carries them ([`crate::App::hooks`]) and [`crate::Game::hooks`] reads them without building
//! one. Every hook is optional and a plain function pointer. The simulation never calls them:
//! the runners do, between ticks, so they may read files and clocks the simulation must not.
//!
//! The files of [`GameHooks::output`] are written by the runner ([`write_game_files`]), which
//! picks their names: `<out>/<folder>/<YYYY-MM-DD_hh-mm-ss>.<extension>` in UTC
//! ([`utc_stamp`]), never overwriting a file.

use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ferro_core::{ContentRoot, Diagnostic};
use ferro_ecs::World;
use ferro_input::SensitivitySetting;
use ferro_ui::{CrosshairStyle, Values};
use thiserror::Error;

/// The game's settings for a played session, read before its app is built: the base of the
/// player's settings (the player's file and the command line win over them, ADR-0177).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSettings {
    /// Mouse sensitivity as the game's settings write it (`Valorant(0.4)`).
    pub sensitivity: SensitivitySetting,
    /// Moving the mouse forward looks down.
    pub invert_y: bool,
    /// Vertical field of view of the camera in degrees; `None` keeps the camera's own.
    pub fov_y_degrees: Option<f32>,
    /// The HUD's crosshair; `None` keeps the one of the HUD file.
    pub crosshair: Option<CrosshairStyle>,
}

/// Why a runner asks the game for its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputReason {
    /// One of the game's sessions ended in the tick just run ([`GameHooks::session_ended`]).
    SessionEnded,
    /// The world ends (rebuilt or the run finishes): what is still open.
    RunEnded,
}

/// A file the game asks the runner to write; the runner picks its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFile {
    /// The folder under the run's output folder, `/`-separated (`sessions`); empty for the
    /// output folder itself.
    pub folder: String,
    /// The extension of the file, without the dot (`json`).
    pub extension: String,
    /// What the file holds.
    pub bytes: Vec<u8>,
}

/// The live settings of a game, read from its content folder.
pub type LiveSettingsHook = fn(&ContentRoot) -> Result<LiveSettings, Vec<Diagnostic>>;

/// The values the game's HUD binds, read from the world between two ticks.
pub type HudValuesHook = fn(&World) -> Values;

/// Whether one of the game's sessions ended in the tick just run.
pub type SessionEndedHook = fn(&World) -> bool;

/// The files the game writes now (empty: none), or why it cannot.
pub type OutputHook = fn(&World, OutputReason) -> Result<Vec<GameFile>, String>;

/// Applies the choices of the start menu (the `start.*` values) to a world about to be played,
/// before its first tick; the error says why it cannot.
pub type LaunchHook = fn(&mut World, &ContentRoot, &Values) -> Result<(), String>;

/// The hooks of a game (ADR-0176), all optional.
#[derive(Clone, Copy, Default)]
pub struct GameHooks {
    /// The game's settings for a played session, before its app is built.
    pub live_settings: Option<LiveSettingsHook>,
    /// The game's HUD values: the session looks a key up there after its own keys and before
    /// the world's.
    pub hud_values: Option<HudValuesHook>,
    /// Whether one of the game's sessions ended in the tick just run: the window session then
    /// asks for the game's files and opens the game's results screen.
    pub session_ended: Option<SessionEndedHook>,
    /// The files the game writes when one of its sessions ends and when a world ends.
    pub output: Option<OutputHook>,
    /// Applies the choices of the start menu to a world before its first tick.
    pub launch: Option<LaunchHook>,
}

impl fmt::Debug for GameHooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GameHooks")
            .field("live_settings", &self.live_settings.is_some())
            .field("hud_values", &self.hud_values.is_some())
            .field("session_ended", &self.session_ended.is_some())
            .field("output", &self.output.is_some())
            .field("launch", &self.launch.is_some())
            .finish()
    }
}

impl GameHooks {
    /// The game's HUD values of `world`, empty without the hook.
    pub fn hud_values(&self, world: &World) -> Values {
        self.hud_values.map_or_else(Values::new, |hook| hook(world))
    }

    /// Whether one of the game's sessions ended in the tick just run; false without the hook.
    pub fn session_ended(&self, world: &World) -> bool {
        self.session_ended.is_some_and(|hook| hook(world))
    }

    /// The files the game writes now, none without the hook.
    ///
    /// # Errors
    ///
    /// The game's reason when it cannot give them.
    pub fn output(&self, world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
        self.output
            .map_or(Ok(Vec::new()), |hook| hook(world, reason))
    }
}

/// Why the files of a game cannot be written.
#[derive(Debug, Error)]
pub enum GameFileError {
    /// The folder is absolute, climbs out of the output folder or has an empty part.
    #[error(
        "the game asked for a file in `{0}`: expected a relative folder without `..` or empty \
         parts (`sessions`)"
    )]
    Folder(String),
    /// The extension is empty or is not letters and digits.
    #[error("the game asked for a file with the extension `{0}`: expected letters and digits")]
    Extension(String),
    /// The file or its folder cannot be written.
    #[error("cannot write `{}`: {source}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// The I/O error.
        source: std::io::Error,
    },
}

/// Why a headless run did not write the game's files (`HeadlessRun::write_game_files`,
/// ADR-0194).
#[derive(Debug, Error)]
pub enum GameOutputError {
    /// The game's `output` hook gave its reason.
    #[error("the game cannot give its files: {0}")]
    Game(String),
    /// The files cannot be written.
    #[error(transparent)]
    File(#[from] GameFileError),
}

/// Writes `files` under `out_dir` as `<folder>/<stamp>.<extension>`, with `-2`, `-3`, ... after
/// the stamp when the name is taken (never overwriting, not even a file another runner creates
/// at the same moment); returns the paths written, in order.
///
/// # Errors
///
/// A folder or an extension that cannot be used (nothing is written then), or the first file
/// that cannot be written (the files before it stay).
pub fn write_game_files(
    out_dir: &Path,
    stamp: &str,
    files: &[GameFile],
) -> Result<Vec<PathBuf>, GameFileError> {
    for file in files {
        check_folder(&file.folder)?;
        if file.extension.is_empty() || !file.extension.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(GameFileError::Extension(file.extension.clone()));
        }
    }
    let mut written = Vec::with_capacity(files.len());
    for file in files {
        let folder = file
            .folder
            .split('/')
            .filter(|part| !part.is_empty())
            .fold(out_dir.to_path_buf(), |path, part| path.join(part));
        fs::create_dir_all(&folder).map_err(|source| GameFileError::Write {
            path: folder.clone(),
            source,
        })?;
        written.push(write_new(&folder, stamp, file)?);
    }
    Ok(written)
}

/// Writes `file` in `folder` as `<stamp>.<extension>`, or `<stamp>-N.<extension>` with the first
/// `N` from 2 whose name is free. The file is created only if it does not exist (`create_new`),
/// so two runners writing in the same folder in the same second never overwrite each other.
fn write_new(folder: &Path, stamp: &str, file: &GameFile) -> Result<PathBuf, GameFileError> {
    let mut number = 1_u64;
    loop {
        let name = if number == 1 {
            format!("{stamp}.{}", file.extension)
        } else {
            format!("{stamp}-{number}.{}", file.extension)
        };
        let path = folder.join(name);
        let created = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        match created {
            Ok(mut handle) => {
                return match handle.write_all(&file.bytes) {
                    Ok(()) => Ok(path),
                    Err(source) => Err(GameFileError::Write { path, source }),
                };
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
            Err(source) => return Err(GameFileError::Write { path, source }),
        }
    }
}

/// A folder of a [`GameFile`]: empty, or relative parts without `..` and without empty parts.
fn check_folder(folder: &str) -> Result<(), GameFileError> {
    if folder.is_empty() {
        return Ok(());
    }
    let bad = folder.starts_with('/')
        || folder.contains('\\')
        || folder.contains(':')
        || folder
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..");
    if bad {
        Err(GameFileError::Folder(folder.to_owned()))
    } else {
        Ok(())
    }
}

/// `YYYY-MM-DD_hh-mm-ss` of `time` in UTC, to the second (a time before 1970 is the epoch):
/// the stamp of the files a runner writes for a game.
pub fn utc_stamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (year, month, day) = civil_from_days(seconds / 86_400);
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}_{:02}-{:02}-{:02}",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The proleptic Gregorian date of `days` after 1970-01-01 (H. Hinnant's `civil_from_days`).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    use ferro_ecs::World;
    use ferro_ui::{Value, Values};

    use super::{GameFile, GameFileError, GameHooks, OutputReason, utc_stamp, write_game_files};

    #[test]
    fn stamps_are_utc_dates_and_times() {
        assert_eq!(utc_stamp(UNIX_EPOCH), "1970-01-01_00-00-00");
        let at = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
        assert_eq!(utc_stamp(at(951_782_400)), "2000-02-29_00-00-00");
        assert_eq!(utc_stamp(at(1_000_000_000)), "2001-09-09_01-46-40");
        assert_eq!(utc_stamp(at(1_796_083_199)), "2026-11-30_23-59-59");
        assert_eq!(utc_stamp(at(4_107_542_400)), "2100-03-01_00-00-00");
        assert_eq!(
            utc_stamp(UNIX_EPOCH - Duration::from_secs(5)),
            "1970-01-01_00-00-00"
        );
    }

    fn file(folder: &str, extension: &str, text: &str) -> GameFile {
        GameFile {
            folder: folder.to_owned(),
            extension: extension.to_owned(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    #[test]
    fn files_get_free_names_and_are_never_overwritten() {
        let dir = tempfile::tempdir().expect("folder");
        let stamp = "2026-11-29_12-00-00";
        let first = write_game_files(dir.path(), stamp, &[file("sessions", "json", "{}\n")])
            .expect("written");
        assert_eq!(
            first,
            [dir.path().join("sessions/2026-11-29_12-00-00.json")]
        );
        let again = write_game_files(
            dir.path(),
            stamp,
            &[
                file("sessions", "json", "{\"a\": 1}\n"),
                file("", "txt", "top"),
            ],
        )
        .expect("written");
        assert_eq!(
            again,
            [
                dir.path().join("sessions/2026-11-29_12-00-00-2.json"),
                dir.path().join("2026-11-29_12-00-00.txt"),
            ]
        );
        assert_eq!(fs::read_to_string(&first[0]).expect("read"), "{}\n", "kept");
        assert_eq!(fs::read_to_string(&again[1]).expect("read"), "top");
    }

    #[test]
    fn runners_writing_the_same_name_at_once_never_overwrite_each_other() {
        let dir = tempfile::tempdir().expect("folder");
        let stamp = "2026-11-30_12-00-00";
        let mut paths: Vec<_> = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..8)
                .map(|runner| {
                    let out = dir.path();
                    scope.spawn(move || {
                        let text = format!("runner {runner}\n");
                        let written =
                            write_game_files(out, stamp, &[file("sessions", "json", &text)])
                                .expect("written");
                        (written[0].clone(), text)
                    })
                })
                .collect();
            writers
                .into_iter()
                .map(|writer| writer.join().expect("no panic"))
                .collect()
        });
        for (path, text) in &paths {
            assert_eq!(&fs::read_to_string(path).expect("read"), text, "intact");
        }
        paths.sort();
        paths.dedup_by(|a, b| a.0 == b.0);
        assert_eq!(paths.len(), 8, "eight names: {paths:?}");
    }

    #[test]
    fn folders_and_extensions_are_checked_before_writing() {
        let dir = tempfile::tempdir().expect("folder");
        for folder in ["../up", "/abs", "a//b", "a/./b", "c:\\x", "a\\b"] {
            let error = write_game_files(dir.path(), "s", &[file(folder, "json", "")])
                .expect_err("refused");
            assert!(
                matches!(error, GameFileError::Folder(_)),
                "{folder}: {error}"
            );
        }
        for extension in ["", "js on", ".json"] {
            let error = write_game_files(
                dir.path(),
                "s",
                &[file("ok", "json", ""), file("ok", extension, "")],
            )
            .expect_err("refused");
            assert!(matches!(error, GameFileError::Extension(_)), "{error}");
        }
        assert_eq!(
            fs::read_dir(dir.path()).expect("list").count(),
            0,
            "nothing written"
        );
    }

    #[test]
    fn missing_hooks_do_nothing() {
        let hooks = GameHooks::default();
        let world = World::new();
        assert!(hooks.hud_values(&world).0.is_empty());
        assert!(!hooks.session_ended(&world));
        assert_eq!(hooks.output(&world, OutputReason::RunEnded), Ok(Vec::new()));
        let debug = format!("{hooks:?}");
        assert!(debug.contains("hud_values: false"), "{debug}");

        let with = GameHooks {
            hud_values: Some(|_| Values::new().with("stats.accuracy", 50.0)),
            session_ended: Some(|_| true),
            output: Some(|_, reason| {
                Ok(vec![GameFile {
                    folder: String::new(),
                    extension: "txt".to_owned(),
                    bytes: format!("{reason:?}").into_bytes(),
                }])
            }),
            ..GameHooks::default()
        };
        assert_eq!(
            with.hud_values(&world).get("stats.accuracy"),
            Some(&Value::Number(50.0))
        );
        assert!(with.session_ended(&world));
        let files = with
            .output(&world, OutputReason::SessionEnded)
            .expect("files");
        assert_eq!(files[0].bytes, b"SessionEnded");
    }
}
