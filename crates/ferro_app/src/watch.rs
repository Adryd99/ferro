//! Hot reload of content files (design §5, ADR-0098): a debounced watcher of the content folder
//! and the policy that decides what a change reloads. Used by the windowed runner only, never
//! inside the simulation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use ferro_core::{AssetPath, COLLISION_SUFFIX, ContentRoot};
use ferro_scene::Dependency;
use notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};
use thiserror::Error;

/// Why the content folder cannot be watched.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WatchError {
    /// The watcher could not start.
    #[error("cannot watch the content folder `{path}`: {message}")]
    Start {
        /// The content folder.
        path: String,
        /// What the system reported.
        message: String,
    },
    /// The watcher reported errors while running.
    #[error("watching the content folder failed: {message}")]
    Watch {
        /// What the system reported (all errors, `; `-separated).
        message: String,
    },
    /// The watcher stopped (its thread ended).
    #[error("the content watcher stopped")]
    Stopped,
}

/// Watches the content folder of a game, recursively, and reports changed files as asset paths
/// (ADR-0098): sorted, without duplicates, without hidden entries (`.name`), folders or paths
/// outside the folder. A removed file counts as changed.
pub struct ContentWatcher {
    root: ContentRoot,
    events: Receiver<DebounceEventResult>,
    _debouncer: Debouncer<RecommendedWatcher, RecommendedCache>,
}

impl ContentWatcher {
    /// Default time a burst of file events is collected before being reported.
    pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(100);

    /// Starts watching `root`; events closer than `debounce` are reported together.
    pub fn new(root: &ContentRoot, debounce: Duration) -> Result<Self, WatchError> {
        let start = |message: String| WatchError::Start {
            path: root.path().display().to_string(),
            message,
        };
        // Events carry the watched path as given: an absolute one makes them comparable.
        let absolute = std::path::absolute(root.path()).map_err(|err| start(err.to_string()))?;
        let (sender, events) = mpsc::channel();
        let mut debouncer =
            new_debouncer(debounce, None, sender).map_err(|err| start(err.to_string()))?;
        debouncer
            .watch(&absolute, RecursiveMode::Recursive)
            .map_err(|err| start(err.to_string()))?;
        Ok(Self {
            root: ContentRoot::new(absolute),
            events,
            _debouncer: debouncer,
        })
    }

    /// The watched folder (absolute).
    pub fn root(&self) -> &ContentRoot {
        &self.root
    }

    /// The files changed since the last call, without waiting.
    pub fn poll(&mut self) -> Result<Vec<AssetPath>, WatchError> {
        let mut changed = BTreeSet::new();
        self.drain(&mut changed)?;
        Ok(changed.into_iter().collect())
    }

    /// Waits up to `timeout` for changes, then returns every change reported so far (empty if
    /// none came in time).
    pub fn wait(&mut self, timeout: Duration) -> Result<Vec<AssetPath>, WatchError> {
        let mut changed = BTreeSet::new();
        match self.events.recv_timeout(timeout) {
            Ok(result) => self.collect(result, &mut changed)?,
            Err(RecvTimeoutError::Timeout) => return Ok(Vec::new()),
            Err(RecvTimeoutError::Disconnected) => return Err(WatchError::Stopped),
        }
        self.drain(&mut changed)?;
        Ok(changed.into_iter().collect())
    }

    fn drain(&self, changed: &mut BTreeSet<AssetPath>) -> Result<(), WatchError> {
        loop {
            match self.events.try_recv() {
                Ok(result) => self.collect(result, changed)?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => return Err(WatchError::Stopped),
            }
        }
    }

    fn collect(
        &self,
        result: DebounceEventResult,
        changed: &mut BTreeSet<AssetPath>,
    ) -> Result<(), WatchError> {
        let events = result.map_err(|errors| WatchError::Watch {
            message: errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        })?;
        for event in events {
            for path in &event.paths {
                if let Some(asset) = self.asset_of(path) {
                    changed.insert(asset);
                }
            }
        }
        Ok(())
    }

    /// The asset path of a reported file, unless it is a folder, hidden or outside the root.
    fn asset_of(&self, path: &Path) -> Option<AssetPath> {
        if path.is_dir() {
            return None;
        }
        let asset = self.root.asset_path_of(path).or_else(|| {
            // Some systems report canonical paths (`/private/var` on macOS).
            let canonical_root = std::fs::canonicalize(self.root.path()).ok()?;
            let canonical = path
                .parent()
                .and_then(|parent| std::fs::canonicalize(parent).ok())
                .map(|parent| parent.join(path.file_name().unwrap_or_default()))
                .unwrap_or_else(|| PathBuf::from(path));
            ContentRoot::new(canonical_root).asset_path_of(&canonical)
        })?;
        let hidden = asset
            .path()
            .split('/')
            .any(|segment| segment.starts_with('.'));
        (!hidden).then_some(asset)
    }
}

impl std::fmt::Debug for ContentWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContentWatcher")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// What a set of changed files reloads (ADR-0098), from the dependencies of the loaded scene
/// (`SceneData::dependencies`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReloadPlan {
    /// Changed scene, prefab and collision files (`*.collision.ron`, simulated content,
    /// ADR-0130, ADR-0211): the scene is loaded again and the app rebuilt.
    pub world: Vec<AssetPath>,
    /// Changed materials, style and other assets the scene uses: the renderer reloads them,
    /// the world does not change.
    pub renderer: Vec<AssetPath>,
    /// Changed files the scene does not use.
    pub unused: Vec<AssetPath>,
}

impl ReloadPlan {
    /// Sorts `changes` by what they reload, given the `dependencies` of the scene as it was
    /// last loaded (`SceneData::dependencies`).
    pub fn new(changes: &[AssetPath], dependencies: &BTreeMap<AssetPath, Dependency>) -> Self {
        let mut plan = Self::default();
        for change in unique(changes) {
            match dependencies.get(&change) {
                Some(kind) if kind.rebuilds_world() || is_collision_file(&change) => {
                    plan.world.push(change);
                }
                Some(_) => plan.renderer.push(change),
                None => plan.unused.push(change),
            }
        }
        plan
    }

    /// The plan when the last load of the scene failed (ADR-0098): there are no valid
    /// dependencies (a `LoadError` has none), so every change may be the fix and loads the
    /// scene again (all in `world`).
    pub fn after_failed_load(changes: &[AssetPath]) -> Self {
        Self {
            world: unique(changes).into_iter().collect(),
            ..Self::default()
        }
    }

    /// Whether the world must be rebuilt from the scene.
    pub fn rebuilds_world(&self) -> bool {
        !self.world.is_empty()
    }

    /// Whether nothing needs reloading.
    pub fn is_empty(&self) -> bool {
        self.world.is_empty() && self.renderer.is_empty()
    }
}

/// `changes` without `#label`, sorted and without duplicates.
fn unique(changes: &[AssetPath]) -> BTreeSet<AssetPath> {
    changes.iter().map(AssetPath::without_label).collect()
}

/// Whether `path` is a collision file (`*.collision.ron`): its shapes are simulated content,
/// read once per world (ADR-0130), so a change rebuilds the world like a scene or a prefab.
fn is_collision_file(path: &AssetPath) -> bool {
    path.path().ends_with(COLLISION_SUFFIX)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ferro_core::AssetPath;
    use ferro_scene::Dependency;

    use super::ReloadPlan;

    fn path(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid path")
    }

    #[test]
    fn scenes_and_prefabs_rebuild_the_world_materials_only_the_renderer() {
        let dependencies = BTreeMap::from([
            (path("scenes/range_a.ron"), Dependency::Scene),
            (path("prefabs/bot.ron"), Dependency::Prefab),
            (path("materials/bot_red.ron"), Dependency::Material),
            (path("style/default.ron"), Dependency::Style),
            (path("models/bot.glb"), Dependency::Asset),
        ]);
        let plan = ReloadPlan::new(
            &[
                path("materials/bot_red.ron"),
                path("models/bot.glb#mesh0"),
                path("sounds/shot.ron"),
            ],
            &dependencies,
        );
        assert!(!plan.rebuilds_world());
        assert_eq!(
            plan.renderer,
            [path("materials/bot_red.ron"), path("models/bot.glb")]
        );
        assert_eq!(plan.unused, [path("sounds/shot.ron")]);
        assert!(!plan.is_empty());
        let rebuild = ReloadPlan::new(
            &[path("style/default.ron"), path("prefabs/bot.ron")],
            &dependencies,
        );
        assert!(rebuild.rebuilds_world());
        assert_eq!(rebuild.world, [path("prefabs/bot.ron")]);
        assert_eq!(rebuild.renderer, [path("style/default.ron")]);
        let nothing = ReloadPlan::new(&[path("notes.ron")], &dependencies);
        assert!(nothing.is_empty());
    }

    #[test]
    fn a_collision_file_the_scene_uses_rebuilds_the_world() {
        let dependencies = BTreeMap::from([
            (path("scenes/props.ron"), Dependency::Scene),
            (
                path("processed/props/crate.collision.ron"),
                Dependency::Asset,
            ),
            (path("processed/props/crate.glb"), Dependency::Asset),
        ]);
        let plan = ReloadPlan::new(
            &[
                path("processed/props/crate.collision.ron"),
                path("processed/props/crate.glb"),
                path("processed/props/barrel.collision.ron"),
            ],
            &dependencies,
        );
        assert!(plan.rebuilds_world());
        assert_eq!(plan.world, [path("processed/props/crate.collision.ron")]);
        assert_eq!(plan.renderer, [path("processed/props/crate.glb")]);
        assert_eq!(
            plan.unused,
            [path("processed/props/barrel.collision.ron")],
            "one the scene does not use changes nothing"
        );
    }

    #[test]
    fn after_a_failed_load_every_change_loads_the_scene_again() {
        let changes = [
            path("prefabs/bot.ron"),
            path("materials/bot_red.ron"),
            path("models/bot.glb#mesh0"),
            path("notes.ron"),
            path("prefabs/bot.ron"),
        ];
        let plan = ReloadPlan::after_failed_load(&changes);
        assert!(plan.rebuilds_world());
        assert_eq!(
            plan.world,
            [
                path("materials/bot_red.ron"),
                path("models/bot.glb"),
                path("notes.ron"),
                path("prefabs/bot.ron")
            ]
        );
        assert!(plan.renderer.is_empty() && plan.unused.is_empty());
        // With the empty dependencies a failed load leaves, `new` would ignore them all.
        assert!(ReloadPlan::new(&changes, &BTreeMap::new()).is_empty());
        assert!(ReloadPlan::after_failed_load(&[]).is_empty());
    }
}
