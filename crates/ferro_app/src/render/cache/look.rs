//! The look of a scene in the GPU cache (ADR-0113): style files read and checked once, the LUTs
//! they name and the sky images baked as environments, with their reload and pruning.

use std::collections::BTreeSet;

use ferro_assets::ColorSpace;
use ferro_core::AssetPath;
use ferro_render::{EnvironmentHandle, Lut3d, LutHandle, Style};

use super::{Failure, GpuCache, Loading, Outcome};
use crate::render::look::Look;

/// The state of a style file: the last good version and the last failure.
#[derive(Debug, Clone, Default)]
pub(crate) struct StyleSlot {
    good: Option<Style>,
    failure: Option<Failure>,
}

impl GpuCache {
    /// The sky image `path` baked as an HDR environment (ADR-0102), on first use.
    pub(crate) fn sky(
        &mut self,
        path: &AssetPath,
        load: &mut Loading<'_>,
    ) -> Result<EnvironmentHandle, Failure> {
        if let Some(entry) = self.skies.get(path) {
            return entry.clone();
        }
        let entry = upload_sky(path, load);
        self.skies.insert(path.clone(), entry.clone());
        entry
    }

    /// The look of the style file `path` (read and checked on first use; after a failed reload
    /// the last good version) with its LUT uploaded, and the failure that keeps it from being
    /// the file's look, if any: a style that does not load gives the default look, a LUT that
    /// does not load the style without its LUT.
    pub(crate) fn look(
        &mut self,
        path: &AssetPath,
        load: &mut Loading<'_>,
    ) -> (Look, Option<Failure>) {
        let mut look = Look {
            file: Some(path.clone()),
            ..Look::default()
        };
        match self.style(path, load) {
            Ok(style) => look.style = style,
            Err(failure) => return (look, Some(failure)),
        }
        let Some(lut) = look.style.lut.clone() else {
            return (look, None);
        };
        match self.lut(&lut, load) {
            Ok(handle) => {
                look.lut = Some(handle);
                (look, None)
            }
            Err(failure) => {
                let failure = Failure {
                    message: format!(
                        "the LUT `{lut}` of the style `{path}` cannot be used: {}",
                        failure.message
                    ),
                    ..failure
                };
                (look, Some(failure))
            }
        }
    }

    /// The style file `path`, read and checked on first use.
    fn style(&mut self, path: &AssetPath, load: &Loading<'_>) -> Result<Style, Failure> {
        if let Some(slot) = self.styles.get(path) {
            match (&slot.good, &slot.failure) {
                (Some(good), _) => return Ok(good.clone()),
                (None, Some(failure)) => return Err(failure.clone()),
                (None, None) => {}
            }
        }
        let result = read_style(path, load);
        let slot = self.styles.entry(path.clone()).or_default();
        match &result {
            Ok(style) => {
                slot.good = Some(style.clone());
                slot.failure = None;
            }
            Err(failure) => slot.failure = Some(failure.clone()),
        }
        result
    }

    /// The LUT file `path`, read and uploaded on first use.
    fn lut(&mut self, path: &AssetPath, load: &mut Loading<'_>) -> Result<LutHandle, Failure> {
        if let Some(entry) = self.luts.get(path) {
            return entry.clone();
        }
        let entry = upload_lut(path, load);
        self.luts.insert(path.clone(), entry.clone());
        entry
    }

    /// The reload of the look (ADR-0098): changed sky images and LUTs are uploaded again (new
    /// handles), changed styles and those that failed before are read again; a file that no
    /// longer loads keeps its last good version and is recorded in `outcome`.
    pub(super) fn reload_looks(
        &mut self,
        files: &BTreeSet<AssetPath>,
        load: &mut Loading<'_>,
        outcome: &mut Outcome,
    ) {
        for (path, entry) in &mut self.skies {
            if files.contains(path) {
                replace(entry, upload_sky(path, load), path, outcome);
            }
        }
        for (path, entry) in &mut self.luts {
            if files.contains(path) {
                replace(entry, upload_lut(path, load), path, outcome);
            }
        }
        for (path, slot) in &mut self.styles {
            let changed = files.contains(path);
            if !(changed || slot.failure.is_some()) {
                continue;
            }
            match read_style(path, load) {
                Ok(style) => {
                    slot.good = Some(style);
                    slot.failure = None;
                    outcome.reloaded.insert(path.clone());
                }
                Err(failure) => {
                    slot.failure = Some(failure.clone());
                    if changed {
                        outcome.fail(path, failure);
                    }
                }
            }
        }
    }

    /// Keeps only the sky image `sky` and the style `style` (those of a new world), and the LUT
    /// of that style.
    pub(super) fn retain_looks(&mut self, sky: Option<&AssetPath>, style: Option<&AssetPath>) {
        self.skies.retain(|path, _| Some(path) == sky);
        self.styles.retain(|path, _| Some(path) == style);
        let luts: BTreeSet<AssetPath> = self
            .styles
            .values()
            .filter_map(|slot| slot.good.as_ref()?.lut.clone())
            .collect();
        self.luts.retain(|path, _| luts.contains(path));
    }
}

/// Puts the result of uploading `path` again into `entry`: a new handle replaces the old one, a
/// failure keeps the last good handle (and replaces an older failure).
pub(super) fn replace<T>(
    entry: &mut Result<T, Failure>,
    result: Result<T, Failure>,
    path: &AssetPath,
    outcome: &mut Outcome,
) {
    match result {
        Ok(handle) => {
            *entry = Ok(handle);
            outcome.reloaded.insert(path.clone());
        }
        Err(failure) => {
            if entry.is_err() {
                *entry = Err(failure.clone());
            }
            outcome.fail(path, failure);
        }
    }
}

/// Reads and checks the style file `path` (`ferro_render::Style::parse`, ADR-0105).
fn read_style(path: &AssetPath, load: &Loading<'_>) -> Result<Style, Failure> {
    let text = load.content.read_to_string(path).map_err(|error| {
        Failure::content(
            format!("cannot read the style `{path}`: {error}"),
            error.to_diagnostic(),
        )
    })?;
    Style::parse(&text, path.path()).map_err(|diagnostic| {
        Failure::content(format!("the style `{path}` is not valid"), diagnostic)
    })
}

/// Reads the `.cube` file `path` and uploads it as a LUT (ADR-0104).
fn upload_lut(path: &AssetPath, load: &mut Loading<'_>) -> Result<LutHandle, Failure> {
    let text = load.content.read_to_string(path).map_err(|error| {
        Failure::content(
            format!("cannot read the LUT `{path}`: {error}"),
            error.to_diagnostic(),
        )
    })?;
    let lut = Lut3d::parse_cube(&text, path.path()).map_err(|diagnostic| {
        Failure::content(format!("the LUT `{path}` is not valid"), diagnostic)
    })?;
    load.gpu
        .add_lut(&path.to_string(), &lut)
        .map_err(|error| Failure::render(&error))
}

/// Loads the sky image `path` (linear: `.hdr` and `.exr` become half floats) and bakes it as an
/// environment.
fn upload_sky(path: &AssetPath, load: &mut Loading<'_>) -> Result<EnvironmentHandle, Failure> {
    let image = load
        .assets
        .texture(path, ColorSpace::Linear)
        .map_err(|error| Failure::asset(&error))?;
    load.gpu
        .add_environment(&path.to_string(), &image)
        .map_err(|error| Failure::render(&error))
}
