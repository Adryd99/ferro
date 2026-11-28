//! The game's `content/` folder: resolving [`AssetPath`]s to files, reading, writing and listing
//! them, with the same case rules on Windows and Linux (ADR-0030).

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use ferro_core::AssetPath;

use crate::error::AssetError;

/// The game's content folder; every [`AssetPath`] is relative to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentRoot {
    path: PathBuf,
}

/// The files found under a content folder by [`ContentRoot::walk_files`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileListing {
    /// Every regular file, as an asset path, sorted.
    pub files: Vec<AssetPath>,
    /// Files whose names cannot be asset paths (not UTF-8, or with `#` or `\`), sorted.
    pub skipped: Vec<PathBuf>,
}

impl ContentRoot {
    /// A content folder at `path` (not checked until something is read).
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The folder on disk.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Location on disk of `asset` (its `#label`, if any, is ignored).
    pub fn resolve(&self, asset: &AssetPath) -> PathBuf {
        asset.to_fs_path(&self.path)
    }

    /// True if `asset` names an existing regular file.
    pub fn exists(&self, asset: &AssetPath) -> bool {
        self.resolve(asset).is_file()
    }

    /// Reads the bytes of `asset`. A path that matches a file only when case is ignored is an
    /// error on every platform; a missing file suggests the casing found on disk.
    pub fn read(&self, asset: &AssetPath) -> Result<Vec<u8>, AssetError> {
        let file = self.resolve(asset);
        match fs::read(&file) {
            Ok(bytes) => {
                self.check_case(asset, &file)?;
                Ok(bytes)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(AssetError::NotFound {
                path: asset.path().to_owned(),
                suggestion: self.suggest_case(asset),
                file,
            }),
            Err(error) => Err(AssetError::Io {
                action: "read",
                file,
                error,
            }),
        }
    }

    /// Reads `asset` as UTF-8 text.
    pub fn read_to_string(&self, asset: &AssetPath) -> Result<String, AssetError> {
        String::from_utf8(self.read(asset)?).map_err(|_| AssetError::NotUtf8 {
            path: asset.path().to_owned(),
        })
    }

    /// Writes `bytes` to `asset`, creating missing folders.
    pub fn write(&self, asset: &AssetPath, bytes: &[u8]) -> Result<(), AssetError> {
        let file = self.resolve(asset);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|error| AssetError::Io {
                action: "create folder",
                file: parent.to_path_buf(),
                error,
            })?;
        }
        fs::write(&file, bytes).map_err(|error| AssetError::Io {
            action: "write",
            file,
            error,
        })
    }

    /// The asset path of a file under this folder, or `None` if it is outside the folder or
    /// its name cannot be an asset path.
    pub fn asset_path_of(&self, file: &Path) -> Option<AssetPath> {
        let relative = file.strip_prefix(&self.path).ok()?;
        let mut segments = Vec::new();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return None;
            };
            let name = name.to_str()?;
            if name.contains('#') {
                return None;
            }
            segments.push(name);
        }
        AssetPath::parse(&segments.join("/")).ok()
    }

    /// Every regular file under the folder, recursively, in sorted order. Symbolic links are
    /// not followed.
    pub fn walk_files(&self) -> Result<FileListing, AssetError> {
        let mut listing = FileListing::default();
        let mut pending = vec![self.path.clone()];
        while let Some(dir) = pending.pop() {
            let list_error = |error| AssetError::Io {
                action: "list",
                file: dir.clone(),
                error,
            };
            for entry in fs::read_dir(&dir).map_err(list_error)? {
                let entry = entry.map_err(list_error)?;
                let file_type = entry.file_type().map_err(list_error)?;
                let path = entry.path();
                if file_type.is_dir() {
                    pending.push(path);
                } else if file_type.is_file() {
                    match self.asset_path_of(&path) {
                        Some(asset) => listing.files.push(asset),
                        None => listing.skipped.push(path),
                    }
                }
            }
        }
        listing.files.sort();
        listing.skipped.sort();
        Ok(listing)
    }

    /// Fails if the file on disk spells `asset` with a different case. Paths that differ for
    /// other reasons (symbolic links, junctions) are accepted.
    fn check_case(&self, asset: &AssetPath, file: &Path) -> Result<(), AssetError> {
        let Ok(canonical) = fs::canonicalize(file) else {
            return Ok(());
        };
        let wanted: Vec<&str> = asset.path().split('/').collect();
        let mut actual: Vec<String> = canonical
            .components()
            .rev()
            .take(wanted.len())
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        actual.reverse();
        if actual.len() != wanted.len() || actual.iter().zip(&wanted).all(|(a, w)| a == w) {
            return Ok(());
        }
        let same_ignoring_case = actual
            .iter()
            .zip(&wanted)
            .all(|(a, w)| a.to_lowercase() == w.to_lowercase());
        if same_ignoring_case {
            Err(AssetError::CaseMismatch {
                path: asset.path().to_owned(),
                actual: actual.join("/"),
            })
        } else {
            Ok(())
        }
    }

    /// The asset path with the casing found on disk, if a file matches when case is ignored.
    fn suggest_case(&self, asset: &AssetPath) -> Option<String> {
        let mut dir = self.path.clone();
        let mut found = Vec::new();
        for segment in asset.path().split('/') {
            let wanted = segment.to_lowercase();
            let mut matches: Vec<String> = fs::read_dir(&dir)
                .ok()?
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| name.to_lowercase() == wanted)
                .collect();
            matches.sort();
            let name = matches.into_iter().next()?;
            dir.push(&name);
            found.push(name);
        }
        let suggestion = found.join("/");
        (suggestion != asset.path() && dir.is_file()).then_some(suggestion)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ferro_core::AssetPath;

    use super::ContentRoot;
    use crate::error::AssetError;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid asset path")
    }

    #[test]
    fn reads_writes_and_lists_files_in_order() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        root.write(&asset("models/b.glb"), b"b").expect("write");
        root.write(&asset("models/a.glb"), b"a").expect("write");
        root.write(&asset("z.ron"), b"z").expect("write");
        fs::write(dir.path().join("models").join("odd#name.png"), b"x").expect("write");

        assert_eq!(root.read(&asset("models/a.glb")).expect("read"), b"a");
        assert_eq!(root.read_to_string(&asset("z.ron")).expect("read"), "z");
        assert!(root.exists(&asset("models/b.glb")));
        assert!(!root.exists(&asset("models/c.glb")));

        let listing = root.walk_files().expect("walk");
        let files: Vec<String> = listing.files.iter().map(ToString::to_string).collect();
        assert_eq!(files, ["models/a.glb", "models/b.glb", "z.ron"]);
        assert_eq!(listing.skipped.len(), 1);
        assert_eq!(
            root.asset_path_of(&dir.path().join("models").join("a.glb")),
            Some(asset("models/a.glb"))
        );
        assert_eq!(root.asset_path_of(&std::env::temp_dir()), None);
    }

    #[test]
    fn wrong_case_is_rejected_on_every_platform() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        root.write(&asset("Models/Bot.glb"), b"bot").expect("write");
        match root.read(&asset("models/bot.glb")) {
            // Case-insensitive file systems (Windows) find the file: the case check rejects it.
            Err(AssetError::CaseMismatch { actual, .. }) => assert_eq!(actual, "Models/Bot.glb"),
            // Case-sensitive file systems (Linux) do not: the error suggests the right name.
            Err(AssetError::NotFound { suggestion, .. }) => {
                assert_eq!(suggestion.as_deref(), Some("Models/Bot.glb"));
            }
            other => panic!("expected a case error, got {other:?}"),
        }
    }

    #[test]
    fn missing_file_names_where_it_looked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let error = root.read(&asset("textures/none.png")).expect_err("missing");
        let AssetError::NotFound {
            path, suggestion, ..
        } = &error
        else {
            panic!("expected NotFound, got {error:?}");
        };
        assert_eq!(path, "textures/none.png");
        assert_eq!(suggestion, &None);
        assert!(error.to_string().contains("textures/none.png"));
    }
}
