//! Committing import outputs (ADR-0031, ADR-0032). An import keeps every file in memory and
//! checks its request before any work, then [`commit`] validates the whole manifest and only
//! then writes the files, the manifest last, and removes the outputs that a previous import of
//! the same asset no longer produces. An import that fails before the commit leaves the content
//! folder as it was, including the files and manifest of an earlier import.

use ferro_core::{AssetPath, ContentRoot, Diagnostic};

use crate::content::write_content;
use crate::hash::ContentHash;
use crate::meta::{
    AssetMeta, ImportSettings, InputFile, License, OutputFile, manifest_path, validate_request,
};
use crate::pipeline::error::ImportError;

/// The files of an import, in write order, held in memory until [`commit`].
#[derive(Debug, Default)]
pub(crate) struct Outputs {
    files: Vec<(AssetPath, Vec<u8>)>,
}

impl Outputs {
    /// Adds a file to write.
    pub(crate) fn add(&mut self, path: AssetPath, bytes: Vec<u8>) {
        self.files.push((path, bytes));
    }

    /// The manifest entries, in write order.
    fn entries(&self) -> Vec<OutputFile> {
        self.files
            .iter()
            .map(|(path, bytes)| OutputFile {
                path: path.clone(),
                hash: ContentHash::of(bytes),
            })
            .collect()
    }
}

/// What [`commit`] wrote and removed.
#[derive(Debug)]
pub(crate) struct Committed {
    /// The manifest written.
    pub manifest: AssetPath,
    /// The outputs with their hashes, as in the manifest.
    pub outputs: Vec<OutputFile>,
    /// Outputs of the previous import that this one no longer produces (deleted).
    pub removed: Vec<AssetPath>,
}

/// Checks what the request decides about its manifest (source, settings, license and the
/// inputs known before any work), so a bad request fails before anything runs or is written.
pub(crate) fn check_request(
    source: &AssetPath,
    settings: &ImportSettings,
    license: &License,
    inputs: &[InputFile],
) -> Result<(), ImportError> {
    let problems: Vec<Diagnostic> = validate_request(source, settings, license, inputs)
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(ImportError::Invalid(problems))
    }
}

/// Completes `meta` with the outputs and validates it; only then writes every output, the
/// manifest next to `primary` last, and deletes the outputs of the previous import (only under
/// `processed/`) that this one did not write.
pub(crate) fn commit(
    root: &ContentRoot,
    primary: &AssetPath,
    mut meta: AssetMeta,
    outputs: Outputs,
) -> Result<Committed, ImportError> {
    meta.outputs = outputs.entries();
    let manifest = manifest_path(primary);
    let problems: Vec<Diagnostic> = meta
        .validate(manifest.path())
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect();
    if !problems.is_empty() {
        return Err(ImportError::Invalid(problems));
    }
    let text = meta
        .to_ron()
        .map_err(|diagnostic| ImportError::internal("manifest", diagnostic.message))?;
    let previous = AssetMeta::load(root, &manifest).ok();
    for (path, bytes) in &outputs.files {
        write_content(root, path, bytes)?;
    }
    write_content(root, &manifest, text.as_bytes())?;
    let removed = remove_stale(root, previous.as_ref(), &meta.outputs);
    Ok(Committed {
        manifest,
        outputs: meta.outputs,
        removed,
    })
}

/// Deletes the outputs of `previous` that the new import did not write (only under
/// `processed/`); returns them.
fn remove_stale(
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
            && root
                .resolve(&old.path)
                .is_ok_and(|file| std::fs::remove_file(file).is_ok())
        {
            removed.push(old.path.clone());
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, ContentRoot};

    use super::{Outputs, check_request, commit};
    use crate::content::write_content;
    use crate::meta::{AssetMeta, ImportSettings, OutputFile, manifest_path};
    use crate::pipeline::error::ImportError;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid")
    }

    fn outputs(files: &[(&str, &[u8])]) -> Outputs {
        let mut outputs = Outputs::default();
        for (path, bytes) in files {
            outputs.add(asset(path), bytes.to_vec());
        }
        outputs
    }

    #[test]
    fn commits_write_outputs_then_the_manifest_and_drop_stale_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let primary = asset("processed/a.glb");
        let mut meta = crate::meta::tests::sample();
        meta.source = asset("raw/a.glb");
        let first = commit(
            &root,
            &primary,
            meta.clone(),
            outputs(&[("processed/a.glb", b"a"), ("processed/a_orm.ktx2", b"orm")]),
        )
        .expect("first commit");
        assert_eq!(first.manifest, manifest_path(&primary));
        assert!(first.removed.is_empty());
        let saved = AssetMeta::load(&root, &first.manifest).expect("manifest");
        assert_eq!(saved.outputs, first.outputs);
        assert_eq!(saved.verify(&root, "m").len(), 1, "only the missing source");

        // An earlier manifest that lists a file outside processed/: never deleted.
        write_content(&root, &asset("raw/a_extra.bin"), b"raw").expect("write");
        let mut previous = saved.clone();
        previous.outputs.push(OutputFile {
            path: asset("raw/a_extra.bin"),
            hash: crate::hash::ContentHash::of(b"raw"),
        });
        previous
            .save(&root, &first.manifest)
            .expect("save manifest");
        let second = commit(
            &root,
            &primary,
            meta,
            outputs(&[("processed/a.glb", b"a2")]),
        )
        .expect("second commit");
        assert_eq!(second.removed, [asset("processed/a_orm.ktx2")]);
        assert!(!root.exists(&asset("processed/a_orm.ktx2")));
        assert!(
            root.exists(&asset("raw/a_extra.bin")),
            "never outside processed/"
        );
        assert_eq!(root.read(&primary).expect("read"), b"a2");
    }

    #[test]
    fn an_invalid_manifest_writes_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let mut meta = crate::meta::tests::sample();
        meta.license.source = " ".to_owned();
        let error = commit(
            &root,
            &asset("processed/a.glb"),
            meta.clone(),
            outputs(&[("processed/a.glb", b"a")]),
        )
        .expect_err("invalid license");
        let ImportError::Invalid(problems) = &error else {
            panic!("expected Invalid, got {error}");
        };
        assert_eq!(problems[0].field.as_deref(), Some("license.source"));
        assert!(!dir.path().join("processed").exists(), "nothing written");

        let error = check_request(&meta.source, &ImportSettings::default(), &meta.license, &[])
            .expect_err("invalid request");
        assert_eq!(
            error.diagnostics()[0].field.as_deref(),
            Some("license.source")
        );
        assert_eq!(error.diagnostics()[0].file, None, "a request is not a file");
    }
}
