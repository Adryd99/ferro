//! Which scenario files `ferro scenario` runs (ADR-0160): one file, as a content path or a
//! path on disk, or every `.ron` under `scenarios/` with `--all`.

use std::path::Path;

use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic};

use crate::games::Project;
use crate::output::Failure;

/// The folder of the content root whose files `--all` runs.
const SCENARIOS: &str = "scenarios";

/// A scenario file to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// The file in reports and diagnostics: its content path, or the path as given (with
    /// `/` separators) for a file outside the content folder.
    pub file: String,
    /// The folder of its output under `<out>/scenarios/`: the path under `scenarios/`
    /// without `.ron` (`sub/peek`), or the file name without `.ron`.
    pub name: String,
    /// The text of the file.
    pub text: String,
}

/// The scenarios to run and the warnings about files that cannot be.
#[derive(Debug, Default)]
pub struct Selection {
    /// The files, in path order.
    pub scenarios: Vec<Selected>,
    /// Files under `scenarios/` whose names cannot be content paths.
    pub warnings: Vec<Diagnostic>,
}

/// The scenario `arg`: a content path (`scenarios/bot_peeks_wide.ron`) if the file exists in the
/// content folder, otherwise a file on disk, inside the content folder or not. A missing file
/// is `not_found`, with the "did you mean" of the content folder, or with why `arg` is not a
/// content path (`\` separators, a path outside the folder), as `ferro sim` reports it.
pub fn one(project: &Project, arg: &str) -> Result<Selection, Failure> {
    let root = project.content()?;
    let in_content = project.content_path(arg);
    if let Ok(path) = &in_content
        && root.exists(path)
    {
        let text = read_content(root, path)?;
        return Ok(Selection {
            scenarios: vec![content_file(path, text)],
            warnings: Vec::new(),
        });
    }
    let file = Path::new(arg);
    if !file.is_file() {
        let hint = match &in_content {
            Ok(path) => root
                .resolve(path)
                .err()
                .map(|error| format!(": {error}"))
                .unwrap_or_default(),
            Err(failure) => format!(": {}", failure.message),
        };
        return Err(Failure::not_found(format!(
            "the scenario `{arg}` is neither a file of the content folder `{}` nor a file on \
             disk{hint}",
            root.path().display()
        )));
    }
    let text = std::fs::read_to_string(file)
        .map_err(|error| Failure::io(format!("cannot read the scenario `{arg}`: {error}")))?;
    let name = file.file_stem().map_or_else(
        || arg.to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    Ok(Selection {
        scenarios: vec![Selected {
            file: arg.replace('\\', "/"),
            name,
            text,
        }],
        warnings: Vec::new(),
    })
}

/// Every `.ron` file under `scenarios/` of the content folder, recursively, in path order;
/// none (or no folder) is an empty selection.
pub fn all(project: &Project) -> Result<Selection, Failure> {
    let root = project.content()?;
    let folder = AssetPath::parse(SCENARIOS)
        .map_err(|error| Failure::internal(format!("`{SCENARIOS}` is a content path: {error}")))?;
    let listing = match root.list(Some(&folder), Some("ron")) {
        Ok(listing) => listing,
        Err(ContentError::NotFound { .. }) => return Ok(Selection::default()),
        Err(error) => {
            return Err(Failure::validation(
                format!("cannot list the scenarios: {error}"),
                vec![error.to_diagnostic()],
            ));
        }
    };
    let mut selection = Selection::default();
    for path in &listing.files {
        let text = read_content(root, path)?;
        selection.scenarios.push(content_file(path, text));
    }
    selection.warnings = listing
        .skipped
        .iter()
        .map(|name| {
            Diagnostic::warning(
                "not run: the file name cannot be a content path (no `#` or `\\`, UTF-8)",
            )
            .in_file(name.clone())
        })
        .collect();
    Ok(selection)
}

/// The scenario at the content path `path` with text `text`.
fn content_file(path: &AssetPath, text: String) -> Selected {
    let file = path.path();
    let under = file
        .strip_prefix(SCENARIOS)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(file);
    let name = under.strip_suffix(".ron").unwrap_or(under).to_owned();
    Selected {
        file: file.to_owned(),
        name,
        text,
    }
}

/// The text of the content file `path`; a file that is not UTF-8 is a `validation` failure.
fn read_content(root: &ContentRoot, path: &AssetPath) -> Result<String, Failure> {
    root.read_to_string(path).map_err(|error| {
        Failure::validation(
            format!("cannot read the scenario `{path}`: {error}"),
            vec![error.to_diagnostic()],
        )
    })
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::content_file;

    #[test]
    fn names_are_the_path_under_scenarios_without_the_extension() {
        let name =
            |file: &str| content_file(&AssetPath::parse(file).expect("a path"), String::new()).name;
        assert_eq!(name("scenarios/bot_peeks.ron"), "bot_peeks");
        assert_eq!(name("scenarios/sub/peek.ron"), "sub/peek");
        assert_eq!(name("tests/other.ron"), "tests/other");
        assert_eq!(name("scenarios_old/x.ron"), "scenarios_old/x");
    }
}
