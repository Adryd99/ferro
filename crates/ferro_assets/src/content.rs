//! Writing into the content folder (ADR-0132). [`ContentRoot`] (`ferro_core`, ADR-0093) resolves,
//! reads and lists files with exact letter case on every platform, and only reads; the import
//! pipeline also writes its outputs, manifests and staged sources, with [`write_content`].

use std::fs;

use ferro_core::{AssetPath, ContentRoot};

use crate::error::AssetError;

/// Writes `bytes` to the file `asset` names under `root` (its `#label` is ignored), creating
/// the missing folders.
pub fn write_content(
    root: &ContentRoot,
    asset: &AssetPath,
    bytes: &[u8],
) -> Result<(), AssetError> {
    let file = asset.to_fs_path(root.path());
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

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, ContentError, ContentRoot};

    use super::write_content;
    use crate::error::AssetError;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid asset path")
    }

    #[test]
    fn writes_create_folders_and_read_back_exactly() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path().join("content"));
        write_content(&root, &asset("processed/props/crate.glb"), b"glb").expect("write");
        write_content(&root, &asset("processed/props/crate.glb"), b"glb2").expect("overwrite");
        assert_eq!(
            root.read(&asset("processed/props/crate.glb")).as_deref(),
            Ok(&b"glb2"[..])
        );
        // Reading keeps the rules of the content folder: exact letter case on every platform.
        assert!(matches!(
            root.read(&asset("processed/Props/crate.glb")),
            Err(ContentError::WrongCase { .. })
        ));
    }

    #[test]
    fn a_failed_write_names_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        write_content(&root, &asset("a.ron"), b"file").expect("write");
        // `a.ron` is a file, so it cannot be a folder.
        let error = write_content(&root, &asset("a.ron/b.ron"), b"x").expect_err("not a folder");
        assert!(
            matches!(
                &error,
                AssetError::Io {
                    action: "create folder",
                    ..
                }
            ),
            "{error:?}"
        );
        assert!(error.to_string().contains("a.ron"), "{error}");
    }
}
