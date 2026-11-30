//! Baked light probe grids in the GPU cache (ADR-0191, ADR-0192): the `.probes` file of the
//! environment, read through the content folder and uploaded once, uploaded again when it
//! changes and pruned with the world.

use std::collections::BTreeSet;

use ferro_core::AssetPath;
use ferro_render::ProbeGridHandle;
use ferro_render::bake::ProbeFile;

use super::look::replace;
use super::{Failure, GpuCache, Loading, Outcome};

impl GpuCache {
    /// The probe grid of the file `path`, read and uploaded on first use (a failure is kept
    /// too, until the file changes).
    pub(crate) fn probe_grid(
        &mut self,
        path: &AssetPath,
        load: &mut Loading<'_>,
    ) -> Result<ProbeGridHandle, Failure> {
        if let Some(entry) = self.probe_grids.get(path) {
            return entry.clone();
        }
        let entry = upload_probes(path, load);
        self.probe_grids.insert(path.clone(), entry.clone());
        entry
    }

    /// The reload of the probe files among `files` (ADR-0098): uploaded again (a new handle);
    /// a file that no longer loads keeps its last good grid and is recorded in `outcome`.
    pub(super) fn reload_probes(
        &mut self,
        files: &BTreeSet<AssetPath>,
        load: &mut Loading<'_>,
        outcome: &mut Outcome,
    ) {
        for (path, entry) in &mut self.probe_grids {
            if files.contains(path) {
                replace(entry, upload_probes(path, load), path, outcome);
            }
        }
    }

    /// Keeps only the probe file `probes` (that of a new world).
    pub(super) fn retain_probes(&mut self, probes: Option<&AssetPath>) {
        self.probe_grids.retain(|path, _| Some(path) == probes);
    }
}

/// Reads the probe file `path` (`ProbeFile::parse`, with its diagnostics) and uploads its grid.
fn upload_probes(path: &AssetPath, load: &mut Loading<'_>) -> Result<ProbeGridHandle, Failure> {
    let bytes = load.content.read(path).map_err(|error| {
        Failure::content(
            format!("cannot read the light probes `{path}`: {error}"),
            error.to_diagnostic(),
        )
    })?;
    let file = ProbeFile::parse(&bytes, path.path()).map_err(|diagnostic| {
        Failure::content(
            format!(
                "the light probes `{path}` are not valid: {}",
                diagnostic.message
            ),
            diagnostic,
        )
    })?;
    load.gpu
        .add_probe_grid(&path.to_string(), &file.grid)
        .map_err(|error| Failure::render(&error))
}
