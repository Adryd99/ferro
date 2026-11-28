//! The scenes the CLI runs (ADR-0097, ADR-0099): `builtin:<name>` (the engine demos written in
//! code) or a scene file of the game, and the snapshots it resumes from.

use std::path::Path;

use ferro_app::{App, BUILTIN_PREFIX, BuiltinScene, SceneAppError, demo, find_builtin};
use ferro_core::{ContentError, Diagnostic};
use ferro_ecs::{Snapshot, SnapshotError};

use crate::games::Project;
use crate::output::Failure;
use crate::set::{self, Assignment};

/// Every builtin scene: the engine demos (games will add theirs here).
pub fn builtins() -> &'static [BuiltinScene] {
    &demo::SCENES
}

/// The builtin scene called `id`, or a `not_found` failure that lists the builtin scenes.
pub fn find(id: &str) -> Result<&'static BuiltinScene, Failure> {
    find_builtin(builtins(), id).ok_or_else(|| {
        Failure::not_found(format!(
            "unknown scene `{id}`; builtin scenes: {}",
            builtin_list()
        ))
    })
}

/// `builtin:arena, builtin:empty`.
fn builtin_list() -> String {
    builtins()
        .iter()
        .map(BuiltinScene::id)
        .collect::<Vec<_>>()
        .join(", ")
}

/// An app built from the scene named on the command line.
#[derive(Debug)]
pub struct Loaded {
    /// The app: its scene spawned, the state right after loading (before tick 0).
    pub app: App,
    /// The scene as the run files name it: `builtin:arena` or `scenes/range_a.ron`.
    pub id: String,
}

/// Builds the app of `scene` (`builtin:<name>` or a scene file of the project's game) with
/// `seed` replacing the scene's own. A missing file is `not_found` (with a "did you mean"); a
/// scene with problems is a `validation` failure with every diagnostic.
pub fn load(project: &Project, scene: &str, seed: Option<u64>) -> Result<Loaded, Failure> {
    if scene.starts_with(BUILTIN_PREFIX) {
        let builtin = find(scene)?;
        let app = builtin.build(seed).map_err(|err| {
            Failure::internal(format!("scene `{}` cannot be built: {err}", builtin.id()))
        })?;
        return Ok(Loaded {
            app,
            id: builtin.id(),
        });
    }
    let root = project.content()?;
    let path = project.content_path(scene)?;
    if let Err(error) = root.resolve(&path) {
        return Err(missing_scene(&error, root.path()));
    }
    match project.game.scene_app(root, &path, seed) {
        Ok(built) => Ok(Loaded {
            app: built.app,
            id: path.to_string(),
        }),
        Err(SceneAppError::Load(error)) => {
            let count = error.error_count();
            let plural = if count == 1 { "" } else { "s" };
            Err(Failure::validation(
                format!("cannot load the scene `{path}`: {count} error{plural}"),
                error.diagnostics,
            ))
        }
        Err(error @ SceneAppError::Build(_)) => Err(Failure::internal(format!(
            "the app of the scene `{path}` cannot be built: {}",
            error
                .diagnostics()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        ))),
    }
}

/// The failure for a scene file that cannot be read.
fn missing_scene(error: &ContentError, root: &Path) -> Failure {
    let message = format!(
        "{error} (`{}`); builtin scenes: {}",
        root.display(),
        builtin_list()
    );
    match error {
        ContentError::NotFound { .. } | ContentError::WrongCase { .. } => {
            Failure::not_found(message)
        }
        _ => Failure::validation(message, vec![error.to_diagnostic()]),
    }
}

/// Builds the app of `scene`, then applies the `--set` assignments.
pub fn load_with(
    project: &Project,
    scene: &str,
    seed: Option<u64>,
    assignments: &[Assignment],
) -> Result<Loaded, Failure> {
    let mut loaded = load(project, scene, seed)?;
    set::apply(loaded.app.world_mut(), assignments)?;
    Ok(loaded)
}

/// Reads the snapshot file `file` (written by `ferro inspect` or `ferro sim`).
pub fn read_snapshot(file: &Path) -> Result<Snapshot, Failure> {
    Snapshot::load(file).map_err(|error| snapshot_failure(file, &error))
}

/// The failure for a snapshot that cannot be read or restored.
pub fn snapshot_failure(file: &Path, error: &SnapshotError) -> Failure {
    let name = file.display().to_string();
    match error {
        SnapshotError::Io { .. } if !file.exists() => {
            Failure::not_found(format!("the snapshot `{name}` does not exist"))
        }
        SnapshotError::Io { .. } => Failure::io(error.to_string()),
        _ => invalid_snapshot(&name, error.to_diagnostic(&name)),
    }
}

/// The `validation` failure for a snapshot file with a problem.
pub fn invalid_snapshot(name: &str, diagnostic: Diagnostic) -> Failure {
    Failure::validation(
        format!("the snapshot `{name}` cannot be used"),
        vec![diagnostic],
    )
}

/// Replaces the state of `app` with the snapshot file `file` (ADR-0097): the next tick is the
/// one after the snapshot's.
pub fn restore(app: &mut App, file: &Path) -> Result<(), Failure> {
    let snapshot = read_snapshot(file)?;
    let name = file.display().to_string();
    app.restore(&snapshot)
        .map_err(|error| invalid_snapshot(&name, error.to_diagnostic(&name)))
}

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn builtin_scenes_are_found_and_unknown_ones_listed() {
        assert_eq!(find("builtin:arena").map(|s| s.name).ok(), Some("arena"));
        let failure = find("builtin:nope").err().map(|f| f.message);
        assert_eq!(
            failure.as_deref(),
            Some("unknown scene `builtin:nope`; builtin scenes: builtin:arena, builtin:empty")
        );
    }
}
