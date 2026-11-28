//! The license of an import (ADR-0031, ADR-0131): every option given replaces its field, the
//! others come from the manifest of the previous import of the same source into the same
//! output, so that a re-import does not need the license again.

use ferro_assets::{AssetMeta, ContentRoot as AssetRoot, License, manifest_path};
use ferro_core::AssetPath;

use super::ImportArgs;
use crate::output::Failure;

/// The license for importing `source` into the output whose main file is `primary`.
pub fn resolve(
    args: &ImportArgs,
    root: &AssetRoot,
    primary: &AssetPath,
    source: &AssetPath,
) -> Result<License, Failure> {
    let previous = AssetMeta::load(root, &manifest_path(primary))
        .ok()
        .filter(|meta| meta.source == *source)
        .map(|meta| meta.license);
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
            Err(Failure::usage(format!(
                "the license of `{source}` is not recorded yet: give {} (for example \
                 `--license CC0-1.0 --author \"Ferro\" --source Tripo`)",
                missing.join(", ")
            )))
        }
    }
}
