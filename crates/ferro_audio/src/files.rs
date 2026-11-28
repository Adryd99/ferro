//! Audio files of the content folder: lookup with exact letter case, then decoding (ADR-0060).
//!
//! Windows and macOS find `sounds/Shot.wav` when a definition says `sounds/shot.wav`; Linux (CI,
//! ADR-0006) does not. Every segment must therefore match the name on disk exactly, on every
//! system, so that content that loads on the author's PC also loads in CI.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ferro_core::AssetPath;

use crate::clip::Clip;

/// Finds and decodes `file` under `content_root`; on failure, says why in the words of a
/// diagnostic's `found`.
pub(crate) fn decode(content_root: &Path, file: &AssetPath) -> Result<Clip, String> {
    let path = find(content_root, file)?;
    Clip::decode_file(&path)
}

/// Location of `file` under `content_root` when every segment of its path names an entry on
/// disk exactly, letter case included.
fn find(content_root: &Path, file: &AssetPath) -> Result<PathBuf, String> {
    let mut path = content_root.to_path_buf();
    let mut checked = Vec::new();
    for segment in file.path().split('/') {
        match lookup(&path, segment) {
            Lookup::Exact => {}
            Lookup::OtherCase(name) => {
                checked.push(name);
                return Err(format!(
                    "`{}` on disk, which differs in letter case (content paths are \
                     case-sensitive, as on Linux)",
                    checked.join("/")
                ));
            }
            Lookup::Missing => return Err("file not found in the content folder".to_owned()),
            Lookup::Unreadable(err) => {
                let folder = if checked.is_empty() {
                    "the content folder".to_owned()
                } else {
                    format!("the folder `{}`", checked.join("/"))
                };
                return Err(format!("{folder} cannot be read: {err}"));
            }
        }
        checked.push(segment.to_owned());
        path.push(segment);
    }
    if path.is_file() {
        Ok(path)
    } else if path.is_dir() {
        Err("a folder, not a file".to_owned())
    } else {
        Err("an entry that is not a readable file (e.g. a broken link)".to_owned())
    }
}

/// How a name was found in a folder.
enum Lookup {
    /// An entry has exactly this name.
    Exact,
    /// No entry has this name, but one differs from it only in letter case (the first such name
    /// in sorted order, so that the message does not depend on the file system).
    OtherCase(String),
    /// No entry matches, or the folder does not exist.
    Missing,
    /// The folder exists but cannot be listed (e.g. no permission), with the system's reason.
    Unreadable(String),
}

/// Looks for an entry named `name` in the folder `dir`.
fn lookup(dir: &Path, name: &str) -> Lookup {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Lookup::Missing;
        }
        Err(err) => return Lookup::Unreadable(err.to_string()),
    };
    let wanted = name.to_lowercase();
    let mut other_case: Option<String> = None;
    for entry in entries.flatten() {
        let entry_name = entry.file_name();
        if entry_name == name {
            return Lookup::Exact;
        }
        let Some(entry_name) = entry_name.to_str() else {
            continue;
        };
        let closer = other_case.as_deref().is_none_or(|kept| entry_name < kept);
        if closer && entry_name.to_lowercase() == wanted {
            other_case = Some(entry_name.to_owned());
        }
    }
    other_case.map_or(Lookup::Missing, Lookup::OtherCase)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use ferro_core::AssetPath;

    use super::find;

    fn touch(root: &Path, file: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().expect("parent")).expect("folders");
        fs::write(path, b"x").expect("write");
    }

    fn find_text(root: &Path, file: &str) -> Result<String, String> {
        let file = AssetPath::parse(file).expect("valid");
        find(root, &file).map(|path| {
            let relative = path.strip_prefix(root).expect("under the root");
            relative.to_string_lossy().replace('\\', "/")
        })
    }

    #[test]
    fn finds_files_whose_path_matches_exactly() {
        let root = tempfile::tempdir().expect("temp dir");
        touch(root.path(), "sounds/weapons/Shot.wav");
        assert_eq!(
            find_text(root.path(), "sounds/weapons/Shot.wav"),
            Ok("sounds/weapons/Shot.wav".to_owned())
        );
    }

    #[test]
    fn a_case_difference_is_reported_on_every_system() {
        let root = tempfile::tempdir().expect("temp dir");
        touch(root.path(), "sounds/Weapons/Shot.wav");
        let file = find_text(root.path(), "sounds/Weapons/shot.wav").expect_err("file case");
        assert!(
            file.starts_with("`sounds/Weapons/Shot.wav` on disk"),
            "{file}"
        );
        assert!(file.contains("letter case"), "{file}");
        let folder = find_text(root.path(), "sounds/weapons/Shot.wav").expect_err("folder case");
        assert!(folder.starts_with("`sounds/Weapons` on disk"), "{folder}");
    }

    #[test]
    fn missing_files_and_folders_are_not_files() {
        let root = tempfile::tempdir().expect("temp dir");
        touch(root.path(), "sounds/a.wav");
        let missing = "file not found in the content folder".to_owned();
        assert_eq!(find_text(root.path(), "sounds/b.wav"), Err(missing.clone()));
        assert_eq!(find_text(root.path(), "music/a.wav"), Err(missing.clone()));
        assert_eq!(
            find_text(root.path(), "sounds/a.wav/b.wav"),
            Err(missing),
            "a file used as a folder"
        );
        assert_eq!(
            find_text(root.path(), "sounds"),
            Err("a folder, not a file".to_owned())
        );
    }
}
