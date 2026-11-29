//! The license of an import (ADR-0031, ADR-0131): every option given replaces its field, the
//! others come from the manifest of the previous import of the same source into the same
//! output, so that a re-import does not need the license again.

use ferro_assets::{AssetMeta, License, manifest_path};
use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic};

use super::ImportArgs;
use crate::output::Failure;

/// The license for importing `source` into the output whose main file is `primary`. A
/// manifest that exists but cannot be read is a `validation` failure when the license needs
/// it (an option is missing): its problem is the reason, not a license never recorded.
pub fn resolve(
    args: &ImportArgs,
    root: &ContentRoot,
    primary: &AssetPath,
    source: &AssetPath,
) -> Result<License, Failure> {
    let manifest = manifest_path(primary);
    let (previous, broken) = match previous_manifest(root, &manifest) {
        Ok(meta) => (
            meta.filter(|meta| meta.source == *source)
                .map(|meta| meta.license),
            None,
        ),
        Err(problem) => (None, Some(problem)),
    };
    let field = |given: &Option<String>, from: fn(&License) -> &String| {
        given
            .clone()
            .or_else(|| previous.as_ref().map(|license| from(license).clone()))
    };
    let name = field(&args.license, |license| &license.name);
    let author = field(&args.author, |license| &license.author);
    let origin = field(&args.source, |license| &license.source);
    let url = args
        .url
        .clone()
        .or_else(|| previous.as_ref().and_then(|license| license.url.clone()));
    match (name, author, origin) {
        (Some(name), Some(author), Some(source)) => Ok(License {
            name,
            author,
            source,
            url,
        }),
        (name, author, origin) => {
            let missing: Vec<&str> = [
                ("--license", name.is_none()),
                ("--author", author.is_none()),
                ("--source", origin.is_none()),
            ]
            .into_iter()
            .filter(|(_, missing)| *missing)
            .map(|(option, _)| option)
            .collect();
            let missing = missing.join(", ");
            match broken {
                Some(problem) => Err(Failure::validation(
                    format!(
                        "the manifest `{manifest}` cannot be read, so the license of `{source}` \
                         is unknown: fix the manifest, or give {missing}"
                    ),
                    vec![problem],
                )),
                None => Err(Failure::usage(format!(
                    "the license of `{source}` is not recorded yet: give {missing} (for example \
                     `--license CC0-1.0 --author \"Ferro\" --source Tripo`)"
                ))),
            }
        }
    }
}

/// The manifest `manifest` of the previous import: `None` when there is none, the problem when
/// it exists but cannot be read or parsed.
fn previous_manifest(
    root: &ContentRoot,
    manifest: &AssetPath,
) -> Result<Option<AssetMeta>, Diagnostic> {
    match root.read_to_string(manifest) {
        Err(ContentError::NotFound { .. }) => Ok(None),
        Err(error) => Err(error.to_diagnostic()),
        Ok(text) => AssetMeta::from_ron(&text, manifest.path()).map(Some),
    }
}
