//! The preload of a world (ADR-0193): before its first frame, everything its effects need is in
//! the cache and on the GPU (the particle effects of its emitters and shot effects with their
//! textures and meshes, the decal atlas) and the renderer has created their pipelines, so the
//! frame of the first shot neither reads files nor compiles pipelines.

use std::time::Duration;

use ferro_core::{AssetPath, Diagnostic};
use ferro_ecs::World;

use crate::render::cache::{ATLAS_ALBEDO, GpuCache, Loading, atlas_path};
use crate::render::effects::{used_effects, uses_atlas};

/// What a preload did: the effects ready, the files that failed, the atlas, the pipelines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preload {
    /// The particle effect files loaded and uploaded, sorted.
    pub effects: Vec<AssetPath>,
    /// The files that could not be loaded (effects, the atlas): they stay cached as failures,
    /// and the frames that use them report them with the entity's field.
    pub failed: Vec<PreloadFailure>,
    /// Whether the decal atlas is ready (the world has decals or shots that leave holes).
    pub atlas: bool,
    /// Why the GPU could not create the pipelines of the effects; `None` when it did (or had
    /// nothing to create).
    pub warm_up: Option<String>,
}

/// A file the preload could not load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreloadFailure {
    /// The file.
    pub file: AssetPath,
    /// What failed.
    pub message: String,
    /// The problems of the file, with positions when known.
    pub diagnostics: Vec<Diagnostic>,
}

impl Preload {
    /// Whether everything loaded and the pipelines are ready.
    pub fn is_ok(&self) -> bool {
        self.failed.is_empty() && self.warm_up.is_none()
    }
}

/// Loads what `world` can draw with into `cache` and asks the GPU of `load` to create the
/// pipelines of its effects.
pub(crate) fn preload(world: &World, cache: &mut GpuCache, load: &mut Loading<'_>) -> Preload {
    let mut report = Preload::default();
    let mut handles = Vec::new();
    for path in used_effects(world) {
        match cache.effect(&path, load) {
            Ok(effect) => {
                handles.push(effect.handle);
                report.effects.push(path);
            }
            Err(failure) => report.failed.push(PreloadFailure {
                file: path,
                message: failure.message,
                diagnostics: failure.diagnostics,
            }),
        }
    }
    if uses_atlas(world) {
        match cache.decal_atlas(load) {
            Ok(_) => report.atlas = true,
            Err(failure) => report.failed.push(PreloadFailure {
                file: atlas_path(ATLAS_ALBEDO),
                message: failure.message,
                diagnostics: failure.diagnostics,
            }),
        }
    }
    if !handles.is_empty()
        && let Err(error) = load.gpu.warm_up(&handles)
    {
        report.warm_up = Some(error.to_string());
    }
    report
}

/// Logs a preload that took `elapsed`: what it left for the first frames (files that do not
/// load, pipelines the GPU could not create) and, when it loaded anything, what and how long.
pub(crate) fn log(report: &Preload, elapsed: Duration) {
    for failure in &report.failed {
        tracing::warn!(
            file = %failure.file,
            "not preloaded: {}; the frames that use it report it",
            failure.message
        );
    }
    if let Some(error) = &report.warm_up {
        tracing::warn!("the pipelines of the effects are not ready: {error}");
    }
    if !report.effects.is_empty() || report.atlas {
        tracing::info!(
            effects = report.effects.len(),
            atlas = report.atlas,
            ms = (elapsed.as_secs_f64() * 1e4).round() / 10.0,
            "effects preloaded before the first frame of the world"
        );
    }
}
