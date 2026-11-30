//! Which files `ferro validate` checks, and the checks that do not go file by file.

use ferro_audio::{AudioEngine, AudioError, AudioSettings, SoundLibrary};
use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic};
use ferro_render::bake::PROBE_FILE_EXTENSION;

use super::probes::is_probe_file;
use crate::games::{ContentArg, Project};
use crate::output::Failure;

/// The files to check: the RON and probe files of the selection, sorted and without
/// duplicates, plus the problems found while selecting them.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    /// RON files and baked light probes (`*.probes`) to check.
    pub files: Vec<AssetPath>,
    /// Other files of the selection, which are not validated: files without the `.ron`
    /// extension given on the command line and names that cannot be content paths.
    pub others: Vec<String>,
    /// Missing paths (errors) and files that are not validated (warnings).
    pub diagnostics: Vec<Diagnostic>,
    /// Whether the whole content folder is checked (every sound problem is then reported).
    pub everything: bool,
}

impl Selection {
    /// The files named by `args` (content paths of files or folders, or paths of the file
    /// system inside the content folder), or every RON file of `root` without arguments or
    /// when one of them is the content folder itself.
    pub fn of(project: &Project, root: &ContentRoot, args: &[String]) -> Result<Self, Failure> {
        let mut selection = Self::default();
        if args.is_empty() {
            selection.add_folder(root, None)?;
        }
        for arg in args {
            let path = match project.content_arg(arg)? {
                ContentArg::Root => {
                    selection.add_folder(root, None)?;
                    continue;
                }
                ContentArg::Path(path) => path,
            };
            match root.resolve(&path) {
                Ok(_) if is_ron(&path) || is_probe_file(&path) => selection.files.push(path),
                Ok(_) => {
                    selection.other(path.path(), "only RON files and baked probes are validated")
                }
                Err(ContentError::NotAFile { .. }) => selection.add_folder(root, Some(&path))?,
                Err(error) => selection.diagnostics.push(error.to_diagnostic()),
            }
        }
        selection.files.sort();
        selection.files.dedup();
        selection.others.sort();
        selection.others.dedup();
        Ok(selection)
    }

    /// Records a file that is not validated, with the warning that says why.
    fn other(&mut self, name: &str, why: &str) {
        if !self.others.iter().any(|other| other == name) {
            self.others.push(name.to_owned());
            self.diagnostics.push(not_validated(name, why));
        }
    }

    /// Adds every RON and probe file under `folder` (the whole content folder for `None`, which
    /// also makes the selection [`Selection::everything`]).
    fn add_folder(
        &mut self,
        root: &ContentRoot,
        folder: Option<&AssetPath>,
    ) -> Result<(), Failure> {
        self.everything |= folder.is_none();
        for extension in ["ron", PROBE_FILE_EXTENSION] {
            let listing = root.list(folder, Some(extension)).map_err(|error| {
                Failure::io(format!(
                    "cannot list the content folder `{}`: {error}",
                    root.path().display()
                ))
            })?;
            self.files.extend(listing.files);
            for name in listing.skipped {
                self.other(
                    &name,
                    "its name cannot be a content path (not UTF-8, or with `#` or `\\`)",
                );
            }
        }
        Ok(())
    }
}

/// Whether `path` has the `.ron` extension (any letter case, like `ContentRoot::list`).
fn is_ron(path: &AssetPath) -> bool {
    path.extension().as_deref() == Some("ron")
}

/// The warning for a file `ferro validate` does not check.
pub fn not_validated(file: &str, why: &str) -> Diagnostic {
    Diagnostic::warning(format!(
        "not validated: {why} (validated: scenes, prefabs and materials, particles/, \
         input/bindings.ron, *.input.ron, sounds/, ui/, scenarios/, style/, *.meta.ron, \
         *.collision.ron, import.ron, golden/golden.ron, *.probes)"
    ))
    .in_file(file)
}

/// The problems of the sound events (`ferro_audio`): every definition under `sounds/` is read
/// and checked together, then their audio files are decoded. Unless the whole folder is
/// checked, only the problems of the `selected` files are kept.
pub fn check_sounds(
    root: &ContentRoot,
    selected: &[AssetPath],
    everything: bool,
) -> Vec<Diagnostic> {
    let diagnostics = match SoundLibrary::load_dir(root.path()) {
        Err(error) => error.into_diagnostics(),
        Ok(library) => AudioEngine::null(AudioSettings::default())
            .load(&library, root.path())
            .err()
            .map(AudioError::into_diagnostics)
            .unwrap_or_default(),
    };
    if everything {
        return diagnostics;
    }
    diagnostics
        .into_iter()
        .filter(|diagnostic| match diagnostic.file.as_deref() {
            Some(file) => selected.iter().any(|path| path.path() == file),
            None => true,
        })
        .collect()
}
