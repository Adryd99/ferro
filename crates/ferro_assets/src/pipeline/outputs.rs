//! Writing import outputs (ADR-0031, ADR-0032): files with their hashes, the manifest, and the
//! removal of outputs that a previous import of the same asset no longer produces.

use ferro_core::AssetPath;

use crate::hash::ContentHash;
use crate::meta::{AssetMeta, OutputFile, manifest_path};
use crate::pipeline::error::ImportError;
use crate::root::ContentRoot;

/// Writes one output and records its hash.
pub(crate) fn write_output(
    root: &ContentRoot,
    path: &AssetPath,
    bytes: &[u8],
    outputs: &mut Vec<OutputFile>,
) -> Result<(), ImportError> {
    root.write(path, bytes)?;
    outputs.push(OutputFile {
        path: path.clone(),
        hash: ContentHash::of(bytes),
    });
    Ok(())
}

/// The manifest of a previous import with the same primary output, if any.
pub(crate) fn load_previous(root: &ContentRoot, primary: &AssetPath) -> Option<AssetMeta> {
    AssetMeta::load(root, &manifest_path(primary)).ok()
}

/// Validates and writes the manifest next to `primary`; returns its path.
pub(crate) fn save_manifest(
    root: &ContentRoot,
    primary: &AssetPath,
    meta: &AssetMeta,
) -> Result<AssetPath, ImportError> {
    let path = manifest_path(primary);
    let problems: Vec<_> = meta
        .validate(path.path())
        .into_iter()
        .filter(ferro_core::Diagnostic::is_error)
        .collect();
    if !problems.is_empty() {
        return Err(ImportError::Invalid(problems));
    }
    meta.save(root, &path)?;
    Ok(path)
}

/// Deletes the outputs of `previous` that the new import did not write (only under
/// `processed/`); returns them.
pub(crate) fn remove_stale(
    root: &ContentRoot,
    previous: Option<&AssetMeta>,
    outputs: &[OutputFile],
) -> Vec<AssetPath> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for old in &previous.outputs {
        let kept = outputs.iter().any(|output| output.path == old.path);
        if !kept
            && old.path.path().starts_with("processed/")
            && std::fs::remove_file(root.resolve(&old.path)).is_ok()
        {
            removed.push(old.path.clone());
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{load_previous, remove_stale, write_output};
    use crate::hash::ContentHash;
    use crate::meta::OutputFile;
    use crate::root::ContentRoot;

    #[test]
    fn stale_outputs_under_processed_are_removed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let asset = |text: &str| AssetPath::parse(text).expect("valid");
        let mut old = Vec::new();
        write_output(&root, &asset("processed/a.glb"), b"a", &mut old).expect("write");
        write_output(&root, &asset("processed/a_orm.ktx2"), b"orm", &mut old).expect("write");
        root.write(&asset("raw/a.glb"), b"raw").expect("write");
        let mut previous = crate::meta::tests::sample();
        previous.outputs = old;
        previous.outputs.push(OutputFile {
            path: asset("raw/a.glb"),
            hash: ContentHash::of(b"raw"),
        });
        let kept = vec![previous.outputs[0].clone()];
        let removed = remove_stale(&root, Some(&previous), &kept);
        assert_eq!(removed, [asset("processed/a_orm.ktx2")]);
        assert!(root.exists(&asset("raw/a.glb")), "never outside processed/");
        assert!(load_previous(&root, &asset("processed/a.glb")).is_none());
    }
}
