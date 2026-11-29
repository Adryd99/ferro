//! The game's `content/` folder (design §5, ADR-0093): every [`AssetPath`] is resolved under it
//! with the same rules on every platform.
//!
//! Windows and macOS find `prefabs/Bot.ron` when a scene says `prefabs/bot.ron`; Linux (the CI
//! and the canonical golden environment) does not. Every segment of a path must therefore
//! match a name on disk exactly, letter case included, on every system: content that loads on
//! the author's PC also loads in CI. A missing file suggests the name on disk that differs only
//! in letter case, or a close name (`prefabs/bto.ron` → `prefabs/bot.ron`).

use std::fs;
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

use crate::asset_path::AssetPath;
use crate::diagnostic::Diagnostic;
use crate::suggest::suggest;

/// Why a content file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ContentError {
    /// No file has this path (letter case included); maybe a close one does.
    #[error("`{path}` does not exist in the content folder{}", did_you_mean(.suggestion))]
    NotFound {
        /// The path as written.
        path: String,
        /// An existing file with a close path (`prefabs/bot.ron` for `prefabs/bto.ron`).
        suggestion: Option<String>,
    },
    /// The file exists, but its name on disk differs in letter case.
    #[error(
        "`{path}` differs in letter case from `{actual}` on disk; content paths are \
         case-sensitive on every platform"
    )]
    WrongCase {
        /// The path as written.
        path: String,
        /// The path as spelled on disk.
        actual: String,
    },
    /// The path names a folder.
    #[error("`{path}` is a folder, not a file")]
    NotAFile {
        /// The path as written.
        path: String,
    },
    /// The file is not UTF-8 text.
    #[error("`{path}` is not UTF-8 text")]
    NotUtf8 {
        /// The path as written.
        path: String,
    },
    /// The file or one of its folders exists but cannot be read.
    #[error("`{path}` cannot be read: {reason}")]
    Unreadable {
        /// The file or folder (`.` for the content folder itself).
        path: String,
        /// What the system reported.
        reason: String,
    },
}

fn did_you_mean(suggestion: &Option<String>) -> String {
    suggestion
        .as_ref()
        .map(|s| format!("; did you mean `{s}`?"))
        .unwrap_or_default()
}

impl ContentError {
    /// The path the error is about, as written.
    pub fn path(&self) -> &str {
        match self {
            Self::NotFound { path, .. }
            | Self::WrongCase { path, .. }
            | Self::NotAFile { path }
            | Self::NotUtf8 { path }
            | Self::Unreadable { path, .. } => path,
        }
    }

    /// The error as a diagnostic about the file itself (`file` is its path). A loader that
    /// found the path in another file reports it at the reference instead.
    pub fn to_diagnostic(&self) -> Diagnostic {
        let diagnostic = Diagnostic::error(self.to_string()).in_file(self.path());
        match self {
            Self::NotFound { suggestion, .. } => diagnostic
                .expected(match suggestion {
                    Some(s) => format!("an existing file, e.g. `{s}`"),
                    None => "an existing file under the content folder".to_owned(),
                })
                .found("nothing".to_owned()),
            Self::WrongCase { path, actual } => diagnostic
                .expected(format!("`{actual}`"))
                .found(format!("`{path}`")),
            Self::NotAFile { .. } => diagnostic
                .expected("a file".to_owned())
                .found("a folder".to_owned()),
            Self::NotUtf8 { .. } => diagnostic
                .expected("UTF-8 text".to_owned())
                .found("other bytes".to_owned()),
            Self::Unreadable { .. } => diagnostic,
        }
    }
}

/// Files found under a folder of the content root, in sorted order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileListing {
    /// The files, as asset paths.
    pub files: Vec<AssetPath>,
    /// Files whose names cannot be asset paths (not UTF-8, or with `#` or `\`), relative to the
    /// content folder with `/` separators.
    pub skipped: Vec<String>,
}

/// The content folder of a game; every [`AssetPath`] is relative to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentRoot {
    path: PathBuf,
}

impl ContentRoot {
    /// The content folder at `path` (checked when something is read).
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The folder on disk.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file `asset` names (its `#label` is ignored), when every segment of its path is the
    /// name of an entry on disk with the same letter case and the last one is a file. An entry
    /// that is neither a file nor a folder (a link whose target is missing) is `Unreadable`.
    pub fn resolve(&self, asset: &AssetPath) -> Result<PathBuf, ContentError> {
        let path = asset.path();
        let resolved = self.walk(path, Case::Exact)?;
        match resolved {
            Walk::Found(file) if is_file(&file) => Ok(file),
            Walk::Found(file) if file.is_dir() => Err(ContentError::NotAFile {
                path: path.to_owned(),
            }),
            Walk::Found(entry) => Err(ContentError::Unreadable {
                path: path.to_owned(),
                reason: neither_file_nor_folder(&entry),
            }),
            Walk::Missing { depth } => Err(self.explain_missing(path, depth, Entry::File)),
        }
    }

    /// Whether `asset` names an existing file with exactly this letter case.
    pub fn exists(&self, asset: &AssetPath) -> bool {
        self.resolve(asset).is_ok()
    }

    /// The bytes of `asset`.
    pub fn read(&self, asset: &AssetPath) -> Result<Vec<u8>, ContentError> {
        let file = self.resolve(asset)?;
        fs::read(&file).map_err(|err| ContentError::Unreadable {
            path: asset.path().to_owned(),
            reason: err.to_string(),
        })
    }

    /// The text of `asset`, which must be UTF-8.
    pub fn read_to_string(&self, asset: &AssetPath) -> Result<String, ContentError> {
        String::from_utf8(self.read(asset)?).map_err(|_| ContentError::NotUtf8 {
            path: asset.path().to_owned(),
        })
    }

    /// Every file under `folder` (the whole content folder for `None`), recursively, with the
    /// extension `extension` if given (compared without letter case: `ron` matches `A.RON`).
    /// Sorted by path; hidden entries (names starting with `.`) and links to folders are
    /// skipped.
    pub fn list(
        &self,
        folder: Option<&AssetPath>,
        extension: Option<&str>,
    ) -> Result<FileListing, ContentError> {
        let start = match folder {
            None => self.path.clone(),
            Some(folder) => match self.walk(folder.path(), Case::Exact)? {
                Walk::Found(dir) if dir.is_dir() => dir,
                Walk::Found(_) => return Err(self.not_found(folder.path(), None)),
                Walk::Missing { depth } => {
                    return Err(self.explain_missing(folder.path(), depth, Entry::Folder));
                }
            },
        };
        let wanted = extension.map(str::to_ascii_lowercase);
        let mut listing = FileListing::default();
        let mut pending = vec![start];
        while let Some(dir) = pending.pop() {
            for (name, path) in self.entries(&dir)? {
                if name.starts_with('.') {
                    continue;
                }
                if is_real_dir(&path) {
                    pending.push(path);
                } else if is_file(&path) {
                    match self.asset_path_of(&path) {
                        Some(asset) => {
                            if wanted.is_none() || asset.extension() == wanted {
                                listing.files.push(asset);
                            }
                        }
                        None => listing.skipped.push(self.display(&path)),
                    }
                }
            }
        }
        listing.files.sort();
        listing.skipped.sort();
        Ok(listing)
    }

    /// The asset path of `file`, a path under this folder (absolute, or relative like the
    /// folder itself), or `None` if it is outside the folder or its name cannot be an asset
    /// path. The name is taken as written: it is not checked against the disk.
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

    /// `path` relative to the folder, with `/` separators (lossy), for messages.
    fn display(&self, path: &Path) -> String {
        let relative = path.strip_prefix(&self.path).unwrap_or(path);
        relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// The entries of the folder `dir`, as (UTF-8 name, path); names that are not UTF-8 are
    /// given lossily.
    fn entries(&self, dir: &Path) -> Result<Vec<(String, PathBuf)>, ContentError> {
        let unreadable = |reason: String| ContentError::Unreadable {
            path: match self.display(dir) {
                shown if shown.is_empty() => ".".to_owned(),
                shown => shown,
            },
            reason,
        };
        let mut out = Vec::new();
        for entry in fs::read_dir(dir).map_err(|err| unreadable(err.to_string()))? {
            let entry = entry.map_err(|err| unreadable(err.to_string()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            out.push((name, entry.path()));
        }
        out.sort();
        Ok(out)
    }

    /// Follows the segments of `path` from the folder. With [`Case::Exact`] every name must
    /// match exactly; with [`Case::Ignore`] a name that differs only in letter case is taken
    /// when no name matches exactly (the first one in sorted order).
    fn walk(&self, path: &str, case: Case) -> Result<Walk, ContentError> {
        let mut dir = self.path.clone();
        for (depth, segment) in path.split('/').enumerate() {
            // A missing content folder, or a file used as a folder.
            if !dir.is_dir() {
                return Ok(Walk::Missing { depth });
            }
            let mut entries = self.entries(&dir)?;
            let exact = entries.iter().position(|(name, _)| name == segment);
            let found = match (exact, case) {
                (Some(index), _) => Some(entries.swap_remove(index)),
                (None, Case::Exact) => None,
                (None, Case::Ignore) => {
                    let wanted = segment.to_lowercase();
                    entries
                        .into_iter()
                        .find(|(name, _)| name.to_lowercase() == wanted)
                }
            };
            match found {
                Some((_, next)) => dir = next,
                None => return Ok(Walk::Missing { depth }),
            }
        }
        Ok(Walk::Found(dir))
    }

    /// Why `path` (a file or a folder) is missing from segment `depth` on: another letter
    /// case, a close name, or nothing like it.
    fn explain_missing(&self, path: &str, depth: usize, wanted: Entry) -> ContentError {
        if let Ok(Walk::Found(found)) = self.walk(path, Case::Ignore) {
            let matches = match wanted {
                Entry::File => is_file(&found),
                Entry::Folder => found.is_dir(),
            };
            if matches {
                return ContentError::WrongCase {
                    path: path.to_owned(),
                    actual: self.display(&found),
                };
            }
        }
        let segments: Vec<&str> = path.split('/').collect();
        let parent = segments[..depth].join("/");
        let folder = if parent.is_empty() {
            Ok(Walk::Found(self.path.clone()))
        } else {
            self.walk(&parent, Case::Exact)
        };
        let close = match folder {
            Ok(Walk::Found(dir)) => self.entries(&dir).ok().and_then(|entries| {
                let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
                suggest(segments[depth], names.iter().copied()).map(str::to_owned)
            }),
            _ => None,
        };
        let suggestion = close.and_then(|name| {
            let mut fixed: Vec<&str> = segments.clone();
            fixed[depth] = &name;
            let candidate = AssetPath::parse(&fixed.join("/")).ok()?;
            self.exists(&candidate).then(|| candidate.path().to_owned())
        });
        self.not_found(path, suggestion)
    }

    fn not_found(&self, path: &str, suggestion: Option<String>) -> ContentError {
        ContentError::NotFound {
            path: path.to_owned(),
            suggestion,
        }
    }
}

/// How names are compared while walking a path.
#[derive(Clone, Copy)]
enum Case {
    Exact,
    Ignore,
}

/// What a path should name.
#[derive(Clone, Copy)]
enum Entry {
    File,
    Folder,
}

/// Result of walking a path.
enum Walk {
    /// Every segment was found; the entry on disk.
    Found(PathBuf),
    /// The segment at `depth` (0-based) was not found.
    Missing { depth: usize },
}

/// A regular file, or a link to one.
fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file())
}

/// Why `entry`, which a folder lists, is neither a file nor a folder: a link whose target is
/// missing, what the system says about it, or another kind of entry.
fn neither_file_nor_folder(entry: &Path) -> String {
    match fs::metadata(entry) {
        Err(_) if fs::symlink_metadata(entry).is_ok_and(|meta| meta.file_type().is_symlink()) => {
            "a link whose target does not exist".to_owned()
        }
        Err(error) => error.to_string(),
        Ok(_) => "neither a file nor a folder (a device, a pipe or a socket)".to_owned(),
    }
}

/// A folder that is not a link (links to folders are not followed while listing, so a loop of
/// links cannot hang the listing).
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{ContentError, ContentRoot};
    use crate::asset_path::AssetPath;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid asset path")
    }

    fn touch(root: &Path, file: &str, text: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().expect("parent")).expect("folders");
        fs::write(path, text).expect("write");
    }

    fn content() -> (tempfile::TempDir, ContentRoot) {
        let dir = tempfile::tempdir().expect("temp dir");
        for (file, text) in [
            ("prefabs/bot.ron", "Prefab()"),
            ("prefabs/floor_tile.ron", "Prefab()"),
            ("Models/Bot.glb", "glb"),
            ("scenes/range_a.ron", "Scene()"),
            ("scenes/sub/b.RON", "Scene()"),
            ("scenes/.hidden.ron", "x"),
            (".git/config.ron", "x"),
            ("sounds/shot.wav", "riff"),
        ] {
            touch(dir.path(), file, text);
        }
        let root = ContentRoot::new(dir.path());
        (dir, root)
    }

    #[test]
    fn resolves_and_reads_exact_paths() {
        let (_dir, root) = content();
        let file = root.resolve(&asset("prefabs/bot.ron")).expect("exists");
        assert!(file.ends_with(Path::new("prefabs").join("bot.ron")));
        assert_eq!(
            root.read_to_string(&asset("prefabs/bot.ron")).as_deref(),
            Ok("Prefab()")
        );
        assert_eq!(
            root.read(&asset("Models/Bot.glb#mesh0")).as_deref(),
            Ok(&b"glb"[..])
        );
        assert!(root.exists(&asset("Models/Bot.glb")));
        assert_eq!(
            root.resolve(&asset("prefabs")),
            Err(ContentError::NotAFile {
                path: "prefabs".to_owned()
            })
        );
    }

    #[test]
    fn a_case_difference_is_an_error_on_every_platform() {
        let (_dir, root) = content();
        let wrong = ContentError::WrongCase {
            path: "models/bot.glb".to_owned(),
            actual: "Models/Bot.glb".to_owned(),
        };
        assert_eq!(
            root.resolve(&asset("models/bot.glb#mesh0")),
            Err(wrong.clone())
        );
        assert!(!root.exists(&asset("prefabs/Bot.ron")));
        assert_eq!(root.read(&asset("models/bot.glb")), Err(wrong.clone()));
        assert_eq!(
            wrong.to_string(),
            "`models/bot.glb` differs in letter case from `Models/Bot.glb` on disk; content \
             paths are case-sensitive on every platform"
        );
        let diagnostic = wrong.to_diagnostic();
        assert_eq!(diagnostic.file.as_deref(), Some("models/bot.glb"));
        assert_eq!(diagnostic.expected.as_deref(), Some("`Models/Bot.glb`"));
    }

    #[test]
    fn missing_files_suggest_a_close_name() {
        let (_dir, root) = content();
        let typo = root.resolve(&asset("prefabs/bto.ron")).expect_err("typo");
        assert_eq!(
            typo,
            ContentError::NotFound {
                path: "prefabs/bto.ron".to_owned(),
                suggestion: Some("prefabs/bot.ron".to_owned()),
            }
        );
        assert_eq!(
            typo.to_string(),
            "`prefabs/bto.ron` does not exist in the content folder; did you mean \
             `prefabs/bot.ron`?"
        );
        let folder = root
            .resolve(&asset("prefab/bot.ron"))
            .expect_err("folder typo");
        assert_eq!(
            folder,
            ContentError::NotFound {
                path: "prefab/bot.ron".to_owned(),
                suggestion: Some("prefabs/bot.ron".to_owned()),
            }
        );
        let nothing = root
            .resolve(&asset("textures/wall.ktx2"))
            .expect_err("missing");
        assert_eq!(
            nothing,
            ContentError::NotFound {
                path: "textures/wall.ktx2".to_owned(),
                suggestion: None,
            }
        );
        assert_eq!(
            nothing.to_diagnostic().expected.as_deref(),
            Some("an existing file under the content folder")
        );
        let through_file = root
            .resolve(&asset("prefabs/bot.ron/x.ron"))
            .expect_err("file");
        assert!(
            matches!(through_file, ContentError::NotFound { .. }),
            "{through_file:?}"
        );
        let gone = ContentRoot::new(root.path().join("missing"));
        assert!(matches!(
            gone.resolve(&asset("a.ron")),
            Err(ContentError::NotFound { .. })
        ));
    }

    #[test]
    fn listings_are_sorted_and_skip_hidden_entries() {
        let (dir, root) = content();
        fs::write(dir.path().join("scenes").join("odd#name.ron"), "x").expect("write");
        let ron = root.list(None, Some("ron")).expect("list");
        let files: Vec<String> = ron.files.iter().map(ToString::to_string).collect();
        assert_eq!(
            files,
            [
                "prefabs/bot.ron",
                "prefabs/floor_tile.ron",
                "scenes/range_a.ron",
                "scenes/sub/b.RON"
            ]
        );
        assert_eq!(ron.skipped, ["scenes/odd#name.ron"]);
        let scenes = root.list(Some(&asset("scenes")), None).expect("list");
        assert_eq!(scenes.files.len(), 2);
        let all = root.list(None, None).expect("list");
        assert_eq!(all.files.len(), 6);
        assert_eq!(
            root.list(Some(&asset("Scenes")), None),
            Err(ContentError::WrongCase {
                path: "Scenes".to_owned(),
                actual: "scenes".to_owned()
            })
        );
        assert!(root.list(Some(&asset("prefabs/bot.ron")), None).is_err());
    }

    /// Makes `link` a symbolic link to `target`.
    #[cfg(unix)]
    fn link(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    /// Makes `link` a symbolic link to `target` (Windows allows it with developer mode or the
    /// symbolic-link privilege).
    #[cfg(windows)]
    fn link(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_broken_link_is_unreadable_not_missing() {
        let (dir, root) = content();
        let sounds = dir.path().join("sounds");
        if let Err(error) = link(&sounds.join("deleted.wav"), &sounds.join("gone.wav")) {
            eprintln!("skipped a_broken_link_is_unreadable_not_missing: no links here: {error}");
            return;
        }
        let error = root.resolve(&asset("sounds/gone.wav")).expect_err("broken");
        assert_eq!(
            error,
            ContentError::Unreadable {
                path: "sounds/gone.wav".to_owned(),
                reason: "a link whose target does not exist".to_owned(),
            }
        );
        assert_eq!(
            error.to_string(),
            "`sounds/gone.wav` cannot be read: a link whose target does not exist"
        );
        assert!(!root.exists(&asset("sounds/gone.wav")));
        // Listings skip it.
        let listed = root.list(Some(&asset("sounds")), None).expect("list");
        assert_eq!(listed.files, [asset("sounds/shot.wav")]);
    }

    #[test]
    fn asset_paths_of_files_under_the_folder() {
        let (dir, root) = content();
        assert_eq!(
            root.asset_path_of(&dir.path().join("prefabs").join("bot.ron")),
            Some(asset("prefabs/bot.ron"))
        );
        assert_eq!(root.asset_path_of(&dir.path().join("a#b.ron")), None);
        assert_eq!(root.asset_path_of(Path::new("elsewhere/a.ron")), None);
    }
}
