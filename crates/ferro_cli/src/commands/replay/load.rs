//! The recording `ferro replay` plays and the app it plays it in (ADR-0121).
//!
//! Until the engine wiring of ADR-0140 is merged, the app comes from the stand-in of
//! `ferro_app::gameplay::stand_in`; at integration [`read_recording`] becomes
//! `scenes::read_recording` and [`load`] `scenes::load_with_engine` with
//! `EngineInput::Replay`, which behave the same.

use std::path::Path;

use ferro_app::gameplay::stand_in::{self, Replay, ReplayAppError};
use ferro_app::{App, BUILTIN_PREFIX, SceneAppError};
use ferro_core::{AssetPath, ContentError, Diagnostic, SimTime};
use ferro_input::LookSettings;

use crate::games::Project;
use crate::output::Failure;

/// The app of a replay, built from a scene file of the game.
#[derive(Debug)]
pub struct Loaded {
    /// The app: its scene spawned and the replay installed, before tick 0.
    pub app: App,
    /// The scene as the run files name it (`scenes/fps_course.ron`).
    pub id: String,
}

/// Reads the input recording `arg`: a content path (`recordings/a.input.ron`) if that file
/// exists in the content folder, otherwise a path of the file system, inside the content
/// folder or not (as `ferro sim --input` of ADR-0140).
///
/// # Errors
///
/// `not_found` for a missing file; `validation` with every problem (file, line, field) for a
/// recording that does not parse.
pub fn read_recording(project: &Project, arg: &str) -> Result<Replay, Failure> {
    let root = project.content()?;
    if let Ok(path) = project.content_path(arg)
        && root.exists(&path)
    {
        let text = root
            .read_to_string(&path)
            .map_err(|error| unreadable(&path.to_string(), error.to_diagnostic()))?;
        return parse(text, path.to_string());
    }
    let file = Path::new(arg);
    if !file.is_file() {
        let hint = AssetPath::parse(arg)
            .ok()
            .and_then(|path| root.resolve(&path).err())
            .map(|error| format!(": {error}"))
            .unwrap_or_default();
        return Err(Failure::not_found(format!(
            "the recording `{arg}` is neither a file of the content folder `{}` nor a file on \
             disk{hint}",
            root.path().display()
        )));
    }
    let label = arg.replace('\\', "/");
    let text = std::fs::read_to_string(file).map_err(|error| {
        unreadable(
            &label,
            Diagnostic::error(format!("cannot read the file: {error}")).in_file(&label),
        )
    })?;
    parse(text, label)
}

/// The recording in `text`, named `file`, or every problem of it.
fn parse(text: String, file: String) -> Result<Replay, Failure> {
    Replay::parse(text, file.clone()).map_err(|diagnostics| {
        Failure::validation(
            format!("cannot read the recording `{file}`: {}", errors(&diagnostics)),
            diagnostics,
        )
    })
}

/// The failure for a recording file that exists but cannot be read as text.
fn unreadable(file: &str, diagnostic: Diagnostic) -> Failure {
    Failure::validation(
        format!("cannot read the recording `{file}`"),
        vec![diagnostic],
    )
}

/// `1 error`, `3 errors`: the errors among `diagnostics`.
fn errors(diagnostics: &[Diagnostic]) -> String {
    let count = diagnostics.iter().filter(|d| d.is_error()).count();
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} error{plural}")
}

/// Builds the app of the scene file `scene` of the project's game replaying `replay`, with
/// `seed` replacing the scene's own.
///
/// # Errors
///
/// `usage` for a `builtin:` scene (it has no input), `not_found` for a missing scene file,
/// `validation` for a scene, bindings or recording with problems, `internal` if the app cannot
/// be built.
pub fn load(
    project: &Project,
    scene: &str,
    seed: Option<u64>,
    replay: Replay,
) -> Result<Loaded, Failure> {
    if scene.starts_with(BUILTIN_PREFIX) {
        return Err(Failure::usage(format!(
            "a recording replays in a scene file of the game; `{scene}` is a scene written in \
             code, which has no input"
        )));
    }
    let root = project.content()?;
    let path = project.content_path(scene)?;
    if let Err(error) = root.resolve(&path) {
        let message = format!("{error} (`{}`)", root.path().display());
        return Err(match error {
            ContentError::NotFound { .. } | ContentError::WrongCase { .. } => {
                Failure::not_found(message)
            }
            _ => Failure::validation(message, vec![error.to_diagnostic()]),
        });
    }
    let file = replay.file.clone();
    match stand_in::replay_app(&project.game, root, &path, seed, replay) {
        Ok(built) => Ok(Loaded {
            app: built.app,
            id: path.to_string(),
        }),
        Err(error) => Err(failure(&path, &file, error)),
    }
}

/// The failure for an app of the scene `path` replaying `file` that cannot be built.
fn failure(path: &AssetPath, file: &str, error: ReplayAppError) -> Failure {
    let diagnostics = error.diagnostics();
    let what = match error {
        ReplayAppError::Scene(SceneAppError::Load(_)) => {
            format!("cannot load the scene `{path}`")
        }
        ReplayAppError::Bindings(_) => {
            format!("cannot replay in `{path}`: the game's input bindings cannot be loaded")
        }
        ReplayAppError::Recording(_) => {
            format!("the recording `{file}` does not fit the game's bindings")
        }
        ReplayAppError::Scene(SceneAppError::Build(_)) | ReplayAppError::Input(_) => {
            let details: Vec<String> = diagnostics.iter().map(ToString::to_string).collect();
            return Failure::internal(format!(
                "the app of the scene `{path}` cannot be built: {}",
                details.join("; ")
            ));
        }
    };
    Failure::validation(format!("{what}: {}", errors(&diagnostics)), diagnostics)
}

/// Checks that the simulation of `app` (after `--set`) replays `replay` identically: the
/// tick rate of its clock, its look settings and the game's bindings (ADR-0051). A replay
/// starts with the recording's own, so only a `--set` of `SimTime` or `LookSettings` changes
/// them.
///
/// # Errors
///
/// A `validation` failure with the problems, at their line of the recording.
pub fn check_simulation(project: &Project, app: &App, replay: &Replay) -> Result<(), Failure> {
    let root = project.content()?;
    let bindings = stand_in::game_bindings(root).map_err(|diagnostics| {
        Failure::validation(
            format!("the game's input bindings cannot be loaded: {}", errors(&diagnostics)),
            diagnostics,
        )
    })?;
    let world = app.world();
    let rate = world.resource::<SimTime>().rate;
    let look = *world.resource::<LookSettings>();
    let problems: Vec<Diagnostic> = replay
        .check_with(&bindings, rate, &look)
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect();
    if problems.is_empty() {
        return Ok(());
    }
    Err(Failure::validation(
        format!(
            "the recording `{}` would not replay identically in this simulation: {}",
            replay.file,
            errors(&problems)
        ),
        problems,
    ))
}
