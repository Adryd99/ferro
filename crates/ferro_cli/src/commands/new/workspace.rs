//! The Ferro workspace `ferro new` writes into (ADR-0161): from the current folder upwards,
//! the first `Cargo.toml` with a `[workspace]` table, which must hold the CLI and include
//! `games/*`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table};

use crate::output::Failure;

/// The manifest of the CLI, relative to the workspace root.
pub const CLI_MANIFEST: &str = "crates/ferro_cli/Cargo.toml";
/// The list of linked games, relative to the workspace root.
pub const GAMES_RS: &str = "crates/ferro_cli/src/games.rs";

/// A Ferro workspace with the two files `ferro new` edits, read.
#[derive(Debug)]
pub struct Workspace {
    /// The folder of the workspace's `Cargo.toml`.
    pub root: PathBuf,
    /// The text of [`CLI_MANIFEST`].
    pub cli_manifest: String,
    /// The text of [`GAMES_RS`].
    pub games_rs: String,
    /// Names a game cannot take: the dependencies of the workspace and of the CLI.
    pub taken: BTreeSet<String>,
}

impl Workspace {
    /// The workspace containing `start` (the first `[workspace]` manifest from there up).
    pub fn find(start: &Path) -> Result<Self, Failure> {
        let mut dir = Some(start);
        while let Some(current) = dir {
            let manifest = current.join("Cargo.toml");
            if manifest.is_file() {
                let text = read(&manifest)?;
                let document = parse(&manifest, &text)?;
                if document.get("workspace").is_some_and(Item::is_table_like) {
                    return Self::open(current, &document);
                }
            }
            dir = current.parent();
        }
        Err(Failure::not_found(format!(
            "no Cargo workspace in `{}` or above it: run `ferro new` inside the Ferro \
             repository",
            start.display()
        )))
    }

    /// The workspace at `root`, whose manifest is `document`.
    fn open(root: &Path, document: &DocumentMut) -> Result<Self, Failure> {
        let missing: Vec<&str> = [CLI_MANIFEST, GAMES_RS]
            .into_iter()
            .filter(|file| !root.join(file).is_file())
            .collect();
        if !missing.is_empty() {
            return Err(Failure::not_found(format!(
                "`{}` is a Cargo workspace but not Ferro's: {} missing",
                root.display(),
                missing.join(" and ")
            )));
        }
        let members: Vec<String> = document
            .get("workspace")
            .and_then(|workspace| workspace.get("members"))
            .and_then(Item::as_array)
            .map(|members| {
                members
                    .iter()
                    .filter_map(|member| member.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if !members.iter().any(|member| member == "games/*") {
            return Err(Failure::not_found(format!(
                "the workspace `{}` does not include `games/*` in its members ({}): a new game \
                 would not be built",
                root.join("Cargo.toml").display(),
                members.join(", ")
            )));
        }
        let cli_manifest = read(&root.join(CLI_MANIFEST))?;
        let games_rs = read(&root.join(GAMES_RS))?;
        let cli = parse(&root.join(CLI_MANIFEST), &cli_manifest)?;
        let mut taken = BTreeSet::new();
        let tables = [
            document
                .get("workspace")
                .and_then(|workspace| workspace.get("dependencies")),
            cli.get("dependencies"),
            cli.get("dev-dependencies"),
        ];
        for table in tables.into_iter().flatten() {
            if let Some(table) = table.as_table_like() {
                taken.extend(table.iter().map(|(key, _)| key.replace('-', "_")));
            }
        }
        Ok(Self {
            root: root.to_path_buf(),
            cli_manifest,
            games_rs,
            taken,
        })
    }
}

/// The text of `file`.
fn read(file: &Path) -> Result<String, Failure> {
    fs::read_to_string(file)
        .map_err(|error| Failure::io(format!("cannot read `{}`: {error}", file.display())))
}

/// `text` as a TOML document; a manifest that is not TOML is a `validation` failure.
pub fn parse(file: &Path, text: &str) -> Result<DocumentMut, Failure> {
    text.parse::<DocumentMut>().map_err(|error| {
        Failure::validation(
            format!("`{}` is not valid TOML: {error}", file.display()),
            Vec::new(),
        )
    })
}

/// Whether `table` (a `[dependencies]` table) has the key `name`.
pub fn has_dependency(document: &DocumentMut, name: &str) -> bool {
    document
        .get("dependencies")
        .and_then(Item::as_table)
        .is_some_and(|table: &Table| table.contains_key(name))
}
