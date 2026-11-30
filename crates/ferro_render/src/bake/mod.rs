//! Light probe bake (design §6 and §9, M10; ADR-0190, ADR-0191): a deterministic CPU path
//! tracer that fills the SH L2 [`ProbeGrid`] of ADR-0102 for a scene, and the `.probes` file
//! that stores it. No GPU code: `ferro bake <scene>` runs it from the scene's extract and the
//! renderer only loads the result ([`crate::Renderer::add_probe_grid`]).
//!
//! The input is plain data ([`BakeScene`]: world-space triangles and materials, the sun, the
//! local lights and the environment with the renderer's units), the quality is in
//! [`BakeSettings`]. Every probe traces stratified directions through a BVH; paths reflect
//! diffusely with next-event estimation of the sun and the local lights, misses see the
//! environment (an HDR map through a filtered 64 × 32 copy), and the incident radiance is
//! projected on SH L2 (the renderer convolves it).
//! Probes inside geometry are filled from their neighbours. The same input gives the same
//! bytes with any number of threads, on Windows and Linux. Renderer materials become bake
//! materials with [`BakeMaterial::from_textures`] (the means of their textures, [`mean_linear`]).
//!
//! ```
//! use ferro_render::bake::{self, BakeMaterial, BakeScene, BakeSettings};
//! use ferro_render::{ProbeGrid, procedural};
//! use ferro_core::math::Mat4;
//!
//! let mut scene = BakeScene {
//!     materials: vec![BakeMaterial::diffuse([0.8, 0.8, 0.8])],
//!     ..BakeScene::default()
//! };
//! scene.add_mesh(&procedural::plane(20.0, 20.0), Mat4::IDENTITY, 0)?;
//! let settings = BakeSettings {
//!     samples_per_probe: 64,
//!     ..BakeSettings::new([-2.0, 0.5, -2.0], [2.0, 2.5, 2.0], [3, 2, 3])
//! };
//! let grid: ProbeGrid = bake::bake(&scene, &settings)?;
//! assert_eq!(grid.coefficients.len(), 18);
//! # Ok::<(), ferro_render::bake::BakeError>(())
//! ```

mod bvh;
mod direct;
mod environment;
mod error;
mod file;
mod fill;
mod hash;
mod ray;
mod sampling;
mod scene;
mod settings;
mod texture;
mod tracer;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ferro_core::math::Vec3;
use serde::Serialize;

use crate::probes::ProbeGrid;
use tracer::{ProbeResult, Tracer};

pub use error::BakeError;
pub use file::{
    BakeRecord, PROBE_FILE_EXTENSION, PROBE_FILE_MAGIC, ProbeFile, ProbeHeader, probe_path,
};
pub use fill::BACKFACE_THRESHOLD;
pub use hash::input_hash;
pub use scene::{BakeEnvironment, BakeMaterial, BakeScene, BakeTriangle, EquirectImage};
pub use settings::{BakeSettings, MAX_BOUNCES, MAX_SAMPLES, MAX_THREADS};
pub use texture::mean_linear;

/// Probes baked so far, reported after each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BakeProgress {
    /// Probes finished.
    pub done: usize,
    /// Probes of the grid.
    pub total: usize,
}

/// What a bake did, for logs and the CLI's JSON. The times vary between runs and machines: they
/// never enter the probe file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BakeReport {
    /// Probes of the grid.
    pub probes: usize,
    /// Indices of the probes found inside geometry and filled from their neighbours.
    pub invalid_probes: Vec<usize>,
    /// Triangles in the BVH (triangles without area are left out).
    pub triangles: usize,
    /// Nodes of the BVH.
    pub bvh_nodes: usize,
    /// Rays traced: primary, bounce and shadow rays.
    pub rays: u64,
    /// Worker threads used.
    pub threads: usize,
    /// Wall-clock seconds spent preparing the scene and building the BVH.
    pub build_seconds: f64,
    /// Wall-clock seconds spent tracing the probes.
    pub trace_seconds: f64,
}

impl BakeReport {
    /// Rays traced per wall-clock second (0 for an instant bake).
    pub fn rays_per_second(&self) -> f64 {
        if self.trace_seconds > 0.0 {
            self.rays as f64 / self.trace_seconds
        } else {
            0.0
        }
    }
}

/// The baked grid and the report of how it went.
#[derive(Debug, Clone, PartialEq)]
pub struct BakeOutput {
    /// The light probes, ready for `Renderer::add_probe_grid` or a [`ProbeFile`].
    pub grid: ProbeGrid,
    /// What the bake did.
    pub report: BakeReport,
}

impl BakeOutput {
    /// The probe file of this bake, recording how `scene` was baked with `settings` (the same
    /// ones given to [`bake_with_progress`]).
    pub fn probe_file(&self, scene: &BakeScene, settings: &BakeSettings) -> ProbeFile {
        ProbeFile {
            grid: self.grid.clone(),
            bake: Some(BakeRecord {
                input_hash: input_hash(scene, settings),
                samples_per_probe: settings.samples_per_probe,
                bounces: settings.bounces,
                seed: settings.seed,
                invalid_probes: u32::try_from(self.report.invalid_probes.len()).unwrap_or(u32::MAX),
            }),
        }
    }
}

/// Bakes the light probes of `scene` on the grid of `settings` (ADR-0190).
pub fn bake(scene: &BakeScene, settings: &BakeSettings) -> Result<ProbeGrid, BakeError> {
    bake_with_progress(scene, settings, &|_| {}).map(|output| output.grid)
}

/// [`bake`] that calls `progress` after every probe (from the worker threads) and returns the
/// report with the grid.
pub fn bake_with_progress(
    scene: &BakeScene,
    settings: &BakeSettings,
    progress: &(dyn Fn(BakeProgress) + Sync),
) -> Result<BakeOutput, BakeError> {
    scene.validate()?;
    settings.validate()?;
    let mut grid = settings.empty_grid();
    let total = grid.coefficients.len();

    let build_start = Instant::now();
    let tracer = Tracer::new(scene, settings);
    let build_seconds = build_start.elapsed().as_secs_f64();

    let positions: Vec<Vec3> = (0..total).map(|i| probe_position(settings, i)).collect();
    let threads = settings.worker_threads(total);
    let trace_start = Instant::now();
    let results = trace_probes(&tracer, &positions, settings.seed, threads, progress);
    let trace_seconds = trace_start.elapsed().as_secs_f64();

    let mut valid = Vec::with_capacity(total);
    let mut rays = 0;
    for (slot, result) in grid.coefficients.iter_mut().zip(&results) {
        *slot = result.coefficients;
        valid.push(!fill::is_inside(
            result.backfaces,
            settings.samples_per_probe,
        ));
        rays += result.rays;
    }
    let invalid_probes: Vec<usize> = (0..total).filter(|&i| !valid[i]).collect();
    if !invalid_probes.is_empty()
        && !fill::fill_invalid(&mut grid.coefficients, &valid, settings.counts)
    {
        return Err(BakeError::AllProbesInside { probes: total });
    }
    Ok(BakeOutput {
        grid,
        report: BakeReport {
            probes: total,
            invalid_probes,
            triangles: tracer.triangle_count(),
            bvh_nodes: tracer.node_count(),
            rays,
            threads,
            build_seconds,
            trace_seconds,
        },
    })
}

/// World position of probe `index` of the grid of `settings`: x fastest, then y, then z; an
/// axis with one probe puts it at `min`.
fn probe_position(settings: &BakeSettings, index: usize) -> Vec3 {
    let [cx, cy, _] = settings.counts.map(|c| c as usize);
    let cell = [index % cx, (index / cx) % cy, index / (cx * cy)];
    let coordinate = |axis: usize| {
        let (min, max, count) = (
            settings.min[axis],
            settings.max[axis],
            settings.counts[axis],
        );
        if count > 1 {
            min + (max - min) * (cell[axis] as f32 / (count - 1) as f32)
        } else {
            min
        }
    };
    Vec3::new(coordinate(0), coordinate(1), coordinate(2))
}

/// Traces every probe on `threads` workers that take the next probe from a shared counter; each
/// result goes to the slot of its probe, so the order of the work never shows in the output.
fn trace_probes(
    tracer: &Tracer<'_>,
    positions: &[Vec3],
    seed: u64,
    threads: usize,
    progress: &(dyn Fn(BakeProgress) + Sync),
) -> Vec<ProbeResult> {
    let total = positions.len();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let work = || {
        let mut finished = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= total {
                return finished;
            }
            finished.push((index, tracer.probe(index, positions[index], seed)));
            let count = done.fetch_add(1, Ordering::Relaxed) + 1;
            progress(BakeProgress { done: count, total });
        }
    };
    let batches: Vec<Vec<(usize, ProbeResult)>> = if threads <= 1 {
        vec![work()]
    } else {
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        })
    };
    let mut results = vec![ProbeResult::default(); total];
    for (index, result) in batches.into_iter().flatten() {
        results[index] = result;
    }
    results
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{BakeSettings, probe_position};

    #[test]
    fn probes_sit_on_the_grid_vertices() {
        let settings = BakeSettings::new([-1.0, 0.0, 2.0], [3.0, 2.0, 2.0], [3, 2, 1]);
        let positions: Vec<Vec3> = (0..6).map(|i| probe_position(&settings, i)).collect();
        assert_eq!(positions[0], Vec3::new(-1.0, 0.0, 2.0));
        assert_eq!(positions[1], Vec3::new(1.0, 0.0, 2.0));
        assert_eq!(positions[2], Vec3::new(3.0, 0.0, 2.0));
        assert_eq!(positions[3], Vec3::new(-1.0, 2.0, 2.0));
        assert_eq!(positions[5], Vec3::new(3.0, 2.0, 2.0));
    }
}
