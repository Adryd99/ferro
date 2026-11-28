//! What every import needs besides its request: the configuration, the mesh tools, a work
//! folder for intermediate files and an optional preview renderer.

use std::path::Path;

use ferro_core::{AssetPath, ContentRoot};

use crate::meta::InputFile;
use crate::pipeline::blender::Blender;
use crate::pipeline::config::ImportConfig;
use crate::pipeline::error::ImportError;
use crate::pipeline::preview::PreviewRenderer;

/// Which tools clean, decimate and bake meshes (ADR-0032).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeshTools {
    /// Blender headless with the scripts of `tools/blender/`: the pipeline of the design.
    Blender(Blender),
    /// Rust only (meshoptimizer), no bake: for tests and machines without Blender, asked for
    /// explicitly (`--no-blender`).
    Builtin,
}

impl MeshTools {
    /// The tool line recorded in manifests and reports.
    pub fn description(&self) -> String {
        match self {
            Self::Blender(blender) => blender.version().to_owned(),
            Self::Builtin => BUILTIN_TOOLS.to_owned(),
        }
    }
}

/// The tool line of [`MeshTools::Builtin`].
pub const BUILTIN_TOOLS: &str = "ferro builtin cleanup (meshoptimizer, no bake)";

/// Settings shared by every import.
#[derive(Clone, Copy)]
pub struct ImportOptions<'a> {
    /// Budgets and pass parameters.
    pub config: &'a ImportConfig,
    /// The content file `config` was read from, recorded as a manifest input.
    pub config_file: Option<&'a AssetPath>,
    /// Mesh cleanup, decimation and bake tools.
    pub tools: &'a MeshTools,
    /// Folder for intermediate files (normalized GLB, `.blend`, raw maps, job files).
    pub work: &'a Path,
    /// Threads for texture compression (the output does not depend on it).
    pub threads: usize,
    /// Renders the contact sheet of a model; `None` skips it without a warning (ADR-0133).
    pub preview: Option<&'a dyn PreviewRenderer>,
}

impl<'a> ImportOptions<'a> {
    /// Options with the given configuration and tools, all available threads, no preview.
    pub fn new(config: &'a ImportConfig, tools: &'a MeshTools, work: &'a Path) -> Self {
        Self {
            config,
            config_file: None,
            tools,
            work,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get().min(16)),
            preview: None,
        }
    }

    /// Creates the work folder.
    pub(crate) fn prepare_work(&self) -> Result<(), ImportError> {
        std::fs::create_dir_all(self.work).map_err(|error| ImportError::Work {
            action: "create folder",
            path: self.work.to_path_buf(),
            error,
        })
    }

    /// The configuration file as a manifest input, if one was used.
    pub(crate) fn config_input(
        &self,
        root: &ContentRoot,
    ) -> Result<Option<InputFile>, ImportError> {
        self.config_file
            .map(|path| {
                let bytes = root.read(path)?;
                Ok(InputFile {
                    path: path.clone(),
                    hash: crate::hash::ContentHash::of(&bytes),
                })
            })
            .transpose()
    }
}

impl std::fmt::Debug for ImportOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportOptions")
            .field("config_file", &self.config_file)
            .field("tools", self.tools)
            .field("work", &self.work)
            .field("threads", &self.threads)
            .field("preview", &self.preview.is_some())
            .finish_non_exhaustive()
    }
}
