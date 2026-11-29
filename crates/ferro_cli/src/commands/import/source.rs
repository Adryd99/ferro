//! Where the file to import is (ADR-0131): a path in the content folder, or a file on disk,
//! copied into `raw/<folder>/` (ADR-0032) right before the import, once every other check has
//! passed.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_assets::ImportProfile;
use ferro_assets::pipeline::{self, ImportError, ImportKind, MaterialMaps};
use ferro_core::{AssetPath, ContentError, ContentRoot};

use crate::output::Failure;

/// The file to import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A file of the content folder (the pipeline checks that it is under `raw/`).
    Content(AssetPath),
    /// A file from outside the content folder, copied into `raw/<folder>/` by [`Source::stage`].
    Outside {
        /// The file on disk.
        file: PathBuf,
        /// `weapons`, `characters`, `props`, `architecture`, `materials` or `hdri`.
        folder: &'static str,
        /// Which import it is for (a material brings the other maps of its set).
        kind: ImportKind,
    },
}

impl Source {
    /// The file `arg`: a path in the content folder (as written, letter case included), or a
    /// file on disk, inside the content folder or outside it.
    pub fn locate(
        content: &ContentRoot,
        arg: &str,
        kind: ImportKind,
        profile: Option<ImportProfile>,
    ) -> Result<Self, Failure> {
        let parsed = AssetPath::parse(arg);
        if let Ok(path) = &parsed
            && content.exists(path)
        {
            return Ok(Self::Content(path.clone()));
        }
        let file = Path::new(arg);
        if file.is_file() {
            if let Some(path) = inside(content.path(), file) {
                return Ok(Self::Content(path));
            }
            let folder = match (kind, profile) {
                (ImportKind::Model, Some(profile)) => pipeline::category_folder(profile),
                (ImportKind::Model, None) => {
                    return Err(Failure::usage("a model import needs --profile"));
                }
                (ImportKind::Material, _) => "materials",
                (ImportKind::Hdri, _) => "hdri",
            };
            return Ok(Self::Outside {
                file: file.to_path_buf(),
                folder,
                kind,
            });
        }
        let why = match &parsed {
            Ok(path) => match content.resolve(path) {
                Err(error) => error.to_string(),
                Ok(_) => format!("`{arg}` cannot be read"),
            },
            Err(_) => format!("`{arg}` is not a file"),
        };
        Err(Failure::not_found(format!(
            "{why}; ferro import takes a path in the content folder `{}` or a file on disk",
            content.path().display()
        )))
    }

    /// The source's path in the content folder (for a file from outside, where it is copied).
    pub fn content_path(&self) -> Result<AssetPath, Failure> {
        match self {
            Self::Content(path) => Ok(path.clone()),
            Self::Outside { file, folder, .. } => {
                let name = file_name(file).map_err(Failure::usage)?;
                AssetPath::parse(&format!("raw/{folder}/{name}"))
                    .map_err(|error| Failure::usage(format!("`{}`: {error}", file.display())))
            }
        }
    }

    /// Copies a file from outside into `raw/` (with the external files of a `.gltf`, or the
    /// other maps of a material set) and returns what is now there; nothing for a file of the
    /// content folder. A raw file with the same name and other bytes is an error, and then
    /// nothing is copied.
    pub fn stage(&self, root: &ContentRoot) -> Result<Vec<AssetPath>, ImportError> {
        match self {
            Self::Content(_) => Ok(Vec::new()),
            Self::Outside {
                file,
                folder,
                kind: ImportKind::Material,
            } => stage_material(root, file, folder),
            Self::Outside { file, folder, .. } => {
                let staged = pipeline::stage_source(root, file, folder)?;
                let mut files = vec![staged.source];
                files.extend(staged.resources);
                Ok(files)
            }
        }
    }
}

/// The content path of `file` if it lies inside the folder `root` (both made canonical, so
/// relative paths, `..` and verbatim prefixes match).
fn inside(root: &Path, file: &Path) -> Option<AssetPath> {
    let root = fs::canonicalize(root).ok()?;
    let file = fs::canonicalize(file).ok()?;
    ContentRoot::new(root).asset_path_of(&file)
}

/// The UTF-8 file name of `file`.
fn file_name(file: &Path) -> Result<&str, String> {
    file.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("`{}` has no UTF-8 file name", file.display()))
}

/// Copies the albedo `file` and the other maps of its set (found next to it by name, as the
/// material import finds them) into `raw/<folder>/`: every target is checked first, so a name
/// taken by another file copies nothing.
fn stage_material(
    root: &ContentRoot,
    file: &Path,
    folder: &str,
) -> Result<Vec<AssetPath>, ImportError> {
    let shown = file.display().to_string();
    let source_error = |reason: String| ImportError::Source {
        source_path: shown.clone(),
        reason,
    };
    // A bare file name (`rock_Color.png`, run inside the set's folder) has an empty parent.
    let dir = file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = file_name(file).map_err(source_error)?;
    let albedo = AssetPath::parse(name).map_err(|error| source_error(error.to_string()))?;
    let maps = MaterialMaps::discover(&ContentRoot::new(dir), &albedo)?;
    let files: Vec<PathBuf> = std::iter::once(&albedo)
        .chain(maps.others())
        .map(|map| dir.join(map.path()))
        .collect();
    for map in &files {
        let bytes = fs::read(map).map_err(|error| ImportError::Work {
            action: "read",
            path: map.clone(),
            error,
        })?;
        let target = AssetPath::parse(&format!(
            "raw/{folder}/{}",
            file_name(map).map_err(source_error)?
        ))
        .map_err(|error| source_error(error.to_string()))?;
        match root.read(&target) {
            Ok(existing) if existing != bytes => {
                return Err(source_error(format!(
                    "`{target}` already exists in the content folder with different content; \
                     rename the files of the set, or delete the old ones if nothing uses them"
                )));
            }
            Ok(_) | Err(ContentError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut staged = Vec::with_capacity(files.len());
    for map in &files {
        staged.push(pipeline::stage_source(root, map, folder)?.source);
    }
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ferro_assets::ImportProfile;
    use ferro_assets::pipeline::ImportKind;
    use ferro_core::{AssetPath, ContentRoot};

    use super::Source;

    #[test]
    fn sources_are_content_paths_or_files_on_disk() {
        let dir = tempfile::tempdir().expect("temp dir");
        let content = dir.path().join("content");
        fs::create_dir_all(content.join("raw/props")).expect("folders");
        fs::write(content.join("raw/props/crate.glb"), b"glb").expect("write");
        fs::write(dir.path().join("download.glb"), b"glb").expect("write");
        let root = ContentRoot::new(&content);
        let profile = Some(ImportProfile::Prop);

        let by_path = Source::locate(&root, "raw/props/crate.glb", ImportKind::Model, profile)
            .expect("a content path");
        let raw = AssetPath::parse("raw/props/crate.glb").expect("valid");
        assert_eq!(by_path, Source::Content(raw.clone()));
        let on_disk = content.join("raw").join("props").join("crate.glb");
        let by_file = Source::locate(
            &root,
            on_disk.to_str().expect("UTF-8"),
            ImportKind::Model,
            profile,
        )
        .expect("a file inside");
        assert_eq!(by_file, Source::Content(raw));

        let outside = dir.path().join("download.glb");
        let download = Source::locate(
            &root,
            outside.to_str().expect("UTF-8"),
            ImportKind::Model,
            Some(ImportProfile::Character),
        )
        .expect("a file outside");
        assert_eq!(
            download.content_path().expect("path").to_string(),
            "raw/characters/download.glb"
        );

        let typo = Source::locate(&root, "raw/props/crat.glb", ImportKind::Model, profile)
            .expect_err("missing");
        assert_eq!(typo.kind, "not_found");
        assert!(
            typo.message.contains("did you mean `raw/props/crate.glb`?"),
            "{}",
            typo.message
        );
    }
}
