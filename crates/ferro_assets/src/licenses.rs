//! Collecting the licenses of every imported asset under a content folder, for
//! `ferro assets licenses` (design §7, ADR-0031).

use std::collections::BTreeMap;

use ferro_core::{AssetPath, Diagnostic};
use serde::Serialize;

use crate::error::AssetError;
use crate::meta::{AssetMeta, License, MANIFEST_SUFFIX};
use crate::root::ContentRoot;

/// One imported asset and its license.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LicenseEntry {
    /// The `.meta.ron` file the entry comes from.
    pub manifest: AssetPath,
    /// The raw source of the import.
    pub source: AssetPath,
    /// License and provenance.
    pub license: License,
}

/// Every license found under a content folder, and the manifests that have problems.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LicenseReport {
    /// Entries in manifest path order.
    pub entries: Vec<LicenseEntry>,
    /// Manifests that could not be read or parsed, and validation problems of the others.
    pub diagnostics: Vec<Diagnostic>,
}

impl LicenseReport {
    /// Entries grouped by license name, names in sorted order (for a credits page).
    pub fn by_license(&self) -> BTreeMap<&str, Vec<&LicenseEntry>> {
        let mut groups: BTreeMap<&str, Vec<&LicenseEntry>> = BTreeMap::new();
        for entry in &self.entries {
            groups
                .entry(entry.license.name.as_str())
                .or_default()
                .push(entry);
        }
        groups
    }
}

/// Reads every `*.meta.ron` under `root`, in path order. A broken manifest becomes a
/// diagnostic and the others are still listed; only failing to list the folder is an error.
pub fn collect_licenses(root: &ContentRoot) -> Result<LicenseReport, AssetError> {
    let listing = root.walk_files()?;
    let mut report = LicenseReport::default();
    for skipped in &listing.skipped {
        if skipped.to_string_lossy().ends_with(MANIFEST_SUFFIX) {
            report.diagnostics.push(Diagnostic::warning(format!(
                "`{}` is not a valid asset path (`#`, `\\` or non-UTF-8 name); it is ignored",
                skipped.display()
            )));
        }
    }
    for manifest in listing
        .files
        .iter()
        .filter(|path| path.path().ends_with(MANIFEST_SUFFIX))
    {
        match AssetMeta::load(root, manifest) {
            Ok(meta) => {
                report.diagnostics.extend(meta.validate(manifest.path()));
                report.entries.push(LicenseEntry {
                    manifest: manifest.clone(),
                    source: meta.source,
                    license: meta.license,
                });
            }
            Err(diagnostic) => report.diagnostics.push(diagnostic),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::collect_licenses;
    use crate::hash::ContentHash;
    use crate::meta::{AssetMeta, ImportSettings, License, OutputFile, manifest_path};
    use crate::root::ContentRoot;

    fn meta(source: &str, output: &str, license: &str, author: &str) -> AssetMeta {
        AssetMeta {
            source: AssetPath::parse(source).expect("valid"),
            source_hash: ContentHash::new(7),
            settings: ImportSettings::default(),
            inputs: Vec::new(),
            license: License {
                name: license.to_owned(),
                author: author.to_owned(),
                source: "Poly Haven".to_owned(),
                url: None,
            },
            tools: Vec::new(),
            outputs: vec![OutputFile {
                path: AssetPath::parse(output).expect("valid"),
                hash: ContentHash::new(8),
            }],
            textures: Vec::new(),
        }
    }

    #[test]
    fn lists_every_manifest_in_order_and_reports_broken_ones() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        for (source, output, license, author) in [
            ("raw/b.glb", "processed/b.glb", "CC0-1.0", "Ferro"),
            (
                "raw/a.exr",
                "processed/hdri/a.ktx2",
                "CC0-1.0",
                "Poly Haven",
            ),
            ("raw/c.png", "processed/c.ktx2", "CC-BY-4.0", ""),
        ] {
            let meta = meta(source, output, license, author);
            let manifest = manifest_path(&meta.outputs[0].path);
            meta.save(&root, &manifest).expect("save");
        }
        let broken = AssetPath::parse("processed/zz.glb.meta.ron").expect("valid");
        root.write(&broken, b"AssetMeta(source: 42)")
            .expect("write");
        root.write(
            &AssetPath::parse("processed/notes.ron").expect("valid"),
            b"()",
        )
        .expect("write");

        let report = collect_licenses(&root).expect("collect");
        let manifests: Vec<String> = report
            .entries
            .iter()
            .map(|e| e.manifest.to_string())
            .collect();
        assert_eq!(
            manifests,
            [
                "processed/b.glb.meta.ron",
                "processed/c.ktx2.meta.ron",
                "processed/hdri/a.ktx2.meta.ron"
            ]
        );
        let files: Vec<Option<&str>> = report
            .diagnostics
            .iter()
            .map(|d| d.file.as_deref())
            .collect();
        assert_eq!(
            files,
            [
                Some("processed/c.ktx2.meta.ron"),
                Some("processed/zz.glb.meta.ron")
            ],
            "empty author, then the unparsable manifest"
        );
        let groups = report.by_license();
        assert_eq!(
            groups.keys().copied().collect::<Vec<_>>(),
            ["CC-BY-4.0", "CC0-1.0"]
        );
        assert_eq!(groups["CC0-1.0"].len(), 2);
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["entries"][0]["license"]["name"], "CC0-1.0");
    }

    #[test]
    fn an_empty_folder_has_no_licenses() {
        let dir = tempfile::tempdir().expect("temp dir");
        let report = collect_licenses(&ContentRoot::new(dir.path())).expect("collect");
        assert!(report.entries.is_empty() && report.diagnostics.is_empty());
        assert!(collect_licenses(&ContentRoot::new(dir.path().join("missing"))).is_err());
    }
}
