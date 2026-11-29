//! The scenes the CLI runs (ADR-0097, ADR-0099): `builtin:<name>` (the engine demos written in
//! code) or a scene file of the game, the snapshots it resumes from and the input recordings
//! it replays (ADR-0140).

use std::path::Path;

use ferro_app::{
    App, BUILTIN_PREFIX, BuiltinScene, EngineError, EngineOptions, Replay, SceneAppError, demo,
    find_builtin,
};
use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic};
use ferro_ecs::{Snapshot, SnapshotError, World};
use ferro_physics::{CollisionFiles, PhysicsWorld};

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
    load_with_engine(project, scene, seed, EngineOptions::default())
}

/// [`load`] with the engine's subsystems set up by `options` (ADR-0140): sounds, bindings or a
/// recording that do not fit are `validation` failures with their diagnostics. A `builtin:`
/// scene has no subsystems and ignores `options`.
pub fn load_with_engine(
    project: &Project,
    scene: &str,
    seed: Option<u64>,
    options: EngineOptions,
) -> Result<Loaded, Failure> {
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
    match project.game.scene_app_with(root, &path, seed, options) {
        Ok(mut built) => {
            give_collision_files(built.app.world_mut(), root);
            Ok(Loaded {
                app: built.app,
                id: path.to_string(),
            })
        }
        Err(SceneAppError::Load(error)) => {
            let count = error.error_count();
            Err(Failure::validation(
                format!("cannot load the scene `{path}`: {}", errors(count)),
                error.diagnostics,
            ))
        }
        Err(SceneAppError::Engine(error)) => Err(engine_failure(&path, error)),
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

/// Gives the physics of a game's app the content folder its collision files are read from
/// (ADR-0130), then rebuilds the physics world from the components, as a restore does: the
/// bodies of `CollisionFile` entities exist before tick 0, so the gameplay of that tick sees
/// them, and a fresh run matches one restored from its first snapshot. The app was built (and
/// its physics world rebuilt once) without the folder, because `ferro_app` does not insert it
/// yet; that rebuild logs nothing, and this one leaves only real problems for the first
/// `physics_sync` to log. The resource is derived: not in snapshots or hashes.
fn give_collision_files(world: &mut World, root: &ContentRoot) {
    world.insert_resource(CollisionFiles::new(root.clone()));
    if world.contains_resource::<PhysicsWorld>() {
        ferro_physics::ecs::rebuild(world);
    }
}

/// `1 error`, `3 errors`.
pub(crate) fn errors(count: usize) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} error{plural}")
}

/// The failure for subsystems that cannot be set up from the content of the scene `path`'s game.
pub(crate) fn engine_failure(path: &AssetPath, error: EngineError) -> Failure {
    let what = match &error {
        EngineError::Sounds(_) => "its sounds cannot be loaded".to_owned(),
        EngineError::Bindings(_) => "its input bindings cannot be loaded".to_owned(),
        EngineError::Recording(problems) => {
            let file = problems
                .iter()
                .find_map(|problem| problem.file.as_deref())
                .unwrap_or("the recording");
            format!("the recording `{file}` does not fit the game's bindings")
        }
        EngineError::Input(error) => {
            return Failure::internal(format!(
                "the input of the scene `{path}` cannot be installed: {error}"
            ));
        }
    };
    let diagnostics = error.diagnostics();
    let count = diagnostics.iter().filter(|d| d.is_error()).count();
    Failure::validation(
        format!("cannot run the scene `{path}`: {what}: {}", errors(count)),
        diagnostics,
    )
}

/// Reads the input recording `arg` (ADR-0140): a content path (`recordings/a.input.ron`) if
/// that file exists in the content folder, otherwise a path of the file system, inside the
/// content folder or not. A missing file is `not_found`; a recording that does not parse is a
/// `validation` failure with every diagnostic (file, line, field).
pub fn read_recording(project: &Project, arg: &str) -> Result<Replay, Failure> {
    let root = project.content()?;
    if let Ok(path) = project.content_path(arg)
        && root.exists(&path)
    {
        let text = root
            .read_to_string(&path)
            .map_err(|error| unreadable_recording(&path.to_string(), &error.to_diagnostic()))?;
        return parse_recording(text, path.to_string());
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
        unreadable_recording(
            &label,
            &Diagnostic::error(format!("cannot read the file: {error}")).in_file(&label),
        )
    })?;
    parse_recording(text, label)
}

/// The recording in `text`, named `file`, or every problem of it.
fn parse_recording(text: String, file: String) -> Result<Replay, Failure> {
    Replay::parse(text, file.clone()).map_err(|diagnostics| {
        let count = diagnostics.iter().filter(|d| d.is_error()).count();
        Failure::validation(
            format!("cannot read the recording `{file}`: {}", errors(count)),
            diagnostics,
        )
    })
}

/// The failure for a recording file that exists but cannot be read as text.
fn unreadable_recording(file: &str, diagnostic: &Diagnostic) -> Failure {
    Failure::validation(
        format!("cannot read the recording `{file}`"),
        vec![diagnostic.clone()],
    )
}

/// The failure for a scene file that cannot be read.
pub(crate) fn missing_scene(error: &ContentError, root: &Path) -> Failure {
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

/// The engine options of a run that replays `input` (`--input`, ADR-0140), if given: the
/// recording is read like `ferro sim --input` does. A `builtin:` scene has no input (`usage`).
pub fn input_options(
    project: &Project,
    scene: &str,
    input: Option<&str>,
) -> Result<EngineOptions, Failure> {
    let Some(file) = input else {
        return Ok(EngineOptions::default());
    };
    if scene.starts_with(BUILTIN_PREFIX) {
        return Err(Failure::usage(format!(
            "--input replays a recording in a scene file of the game; `{scene}` is a scene \
             written in code, which has no input"
        )));
    }
    let replay = read_recording(project, file)?;
    Ok(EngineOptions {
        input: ferro_app::EngineInput::Replay(replay),
        ..EngineOptions::default()
    })
}

/// [`load_with`] replaying the recording `input`, if given ([`input_options`]).
pub fn load_with_input(
    project: &Project,
    scene: &str,
    seed: Option<u64>,
    assignments: &[Assignment],
    input: Option<&str>,
) -> Result<Loaded, Failure> {
    let options = input_options(project, scene, input)?;
    let mut loaded = load_with_engine(project, scene, seed, options)?;
    set::apply(loaded.app.world_mut(), assignments)?;
    Ok(loaded)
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
    use std::fs;

    use ferro_core::math::Vec3;
    use ferro_physics::{PhysicsWorld, QueryFilter, Ray};

    use super::{find, load};
    use crate::cli::{GlobalArgs, LogLevel};
    use crate::games::Project;

    /// A 1 m cube with its base at the origin, as `ferro import` writes it.
    const CUBE: &str = "CollisionAsset(\n    shapes: [\n        ConvexHull(points: [(-0.5, 0, -0.5), (0.5, 0, -0.5), (-0.5, 1, -0.5), (0.5, 1, -0.5), (-0.5, 0, 0.5), (0.5, 0, 0.5), (-0.5, 1, 0.5), (0.5, 1, 0.5)]),\n    ],\n)\n";

    #[test]
    fn collision_files_have_their_bodies_before_tick_0() {
        let dir = tempfile::tempdir().expect("temp dir");
        for (file, text) in [
            ("processed/props/crate.collision.ron", CUBE),
            (
                "prefabs/crate.ron",
                "Prefab(components: {\"CollisionFile\": (collision: \
                 \"processed/props/crate.collision.ron\")})\n",
            ),
            (
                "scenes/props.ron",
                "Scene(entities: [(name: \"crate\", prefab: \"prefabs/crate.ron\", transform: \
                 (pos: (2, 0, 0)))])\n",
            ),
        ] {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
            fs::write(path, text).expect("write");
        }
        let global = GlobalArgs {
            json: false,
            log_level: LogLevel::Info,
            game: None,
            content: Some(dir.path().to_path_buf()),
        };
        let project = Project::select(&global).expect("the game");
        let loaded = load(&project, "scenes/props.ron", None).expect("the scene loads");
        assert_eq!(loaded.app.current_tick().0, 0, "no tick ran");
        let world = loaded.app.world();
        // The collision file was read through the content folder: no issue, and the gameplay
        // of tick 0 (which runs before the physics of that tick) already hits the prop.
        let issues = world.resource::<PhysicsWorld>().issues();
        assert!(issues.is_empty(), "{issues:?}");
        let prop = world.find_by_name("crate").expect("the prop");
        let hit = ferro_physics::ecs::raycast(
            world,
            Ray::new(Vec3::new(-5.0, 0.5, 0.0), Vec3::X),
            100.0,
            &QueryFilter::default(),
        );
        assert_eq!(
            hit.map(|(entity, ray)| (entity, ray.collider)),
            Some((prop, 0))
        );
    }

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
