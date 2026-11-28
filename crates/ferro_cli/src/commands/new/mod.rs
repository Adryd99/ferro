//! `ferro new <name> [--dry-run]`: creates the crate of a new game in `games/<name>/` (manifest,
//! `src/lib.rs` with its `GAME`, a smoke test, the content folders of design §10 with an empty
//! scene, a `CLAUDE.md`) and registers it in the CLI with a marker-based text edit (design §9,
//! ADR-0161).

mod name;
mod register;
mod template;
mod workspace;

use std::fs;
use std::path::Path;

use clap::Args;
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::output::{self, Exit, Failure};

use register::Insertion;
use workspace::{CLI_MANIFEST, GAMES_RS, Workspace};

/// The template of `src/lib.rs`, compiled here so that a change of `ferro_app::Game` breaks the
/// CLI's tests instead of the next new game.
#[cfg(test)]
#[allow(dead_code, reason = "compiled only to check the template")]
#[path = "template/lib.rs"]
mod generated_lib;

/// Arguments of `ferro new`.
#[derive(Debug, Args)]
pub struct NewArgs {
    /// Name of the game: lowercase letters, digits and `_`, starting with a letter.
    pub name: String,

    /// List the files and edits without writing anything.
    #[arg(long)]
    pub dry_run: bool,
}

/// A line added to a file of the CLI.
#[derive(Debug, Serialize)]
struct EditOutput {
    file: &'static str,
    line: usize,
    text: String,
}

/// `data` of the JSON envelope of `ferro new`.
#[derive(Debug, Serialize)]
struct NewOutput {
    name: String,
    workspace: String,
    dir: String,
    files: Vec<String>,
    edits: Vec<EditOutput>,
    dry_run: bool,
}

/// Checks everything, then writes the game's files and the two edits of the CLI (or only
/// lists them with `--dry-run`).
pub fn run(args: &NewArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let cwd = std::env::current_dir()
        .map_err(|error| Failure::io(format!("cannot read the current folder: {error}")))?;
    let workspace = Workspace::find(&cwd)?;
    let name = args.name.as_str();
    name::check(name, &workspace.taken).map_err(Failure::usage)?;
    workspace.check_builds(name)?;
    let dir_name = format!("games/{name}");
    let dir = workspace.root.join("games").join(name);
    if dir.exists() {
        return Err(Failure::usage(format!(
            "`{dir_name}` already exists in `{}`: choose another name or remove it",
            workspace.root.display()
        )));
    }
    let manifest = Insertion {
        file: CLI_MANIFEST,
        comment: "#",
        line: format!("{name} = {{ path = \"../../games/{name}\" }}"),
    }
    .apply(&workspace.cli_manifest, name)
    .map_err(|diagnostic| marker_failure(CLI_MANIFEST, diagnostic))?;
    let games = Insertion {
        file: GAMES_RS,
        comment: "//",
        line: format!("{name}::GAME,"),
    }
    .apply(&workspace.games_rs, name)
    .map_err(|diagnostic| marker_failure(GAMES_RS, diagnostic))?;
    let edited = workspace::parse(&workspace.root.join(CLI_MANIFEST), &manifest.text)?;
    if !workspace::has_dependency(&edited, name) {
        return Err(Failure::internal(format!(
            "the edit of `{CLI_MANIFEST}` did not add the dependency `{name}` to \
             `[dependencies]`: are the markers inside that table?"
        )));
    }
    let files = template::files(name);
    let data = NewOutput {
        name: name.to_owned(),
        workspace: workspace.root.display().to_string(),
        dir: dir_name.clone(),
        files: files
            .iter()
            .map(|file| format!("{dir_name}/{}", file.path))
            .collect(),
        edits: vec![
            EditOutput {
                file: CLI_MANIFEST,
                line: manifest.line_number,
                text: manifest.line.clone(),
            },
            EditOutput {
                file: GAMES_RS,
                line: games.line_number,
                text: games.line.clone(),
            },
        ],
        dry_run: args.dry_run,
    };
    if !args.dry_run {
        write_game(&dir, &files)?;
        write(&workspace.root.join(CLI_MANIFEST), &manifest.text)?;
        write(&workspace.root.join(GAMES_RS), &games.text)?;
        tracing::info!(game = name, dir = %dir.display(), "game created");
    }
    if global.json {
        output::print_success("new", &data)?;
    } else {
        output::print_text(&human(&data))?;
    }
    Ok(Exit::Ok)
}

/// The `validation` failure for a file of the CLI whose markers do not allow the edit.
fn marker_failure(file: &str, diagnostic: ferro_core::Diagnostic) -> Failure {
    Failure::validation(
        format!(
            "cannot register the game in `{file}`: {}",
            diagnostic.message
        ),
        vec![diagnostic],
    )
}

/// Writes the game's files under `dir`; on a failure the folder is removed again, so that a
/// half-made game is never left.
fn write_game(dir: &Path, files: &[template::File]) -> Result<(), Failure> {
    let written = files.iter().try_for_each(|file| {
        let path = file
            .path
            .split('/')
            .fold(dir.to_path_buf(), |path, part| path.join(part));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create `{}`: {error}", parent.display()))?;
        }
        fs::write(&path, &file.text)
            .map_err(|error| format!("cannot write `{}`: {error}", path.display()))
    });
    written.map_err(|message| {
        let _ = fs::remove_dir_all(dir);
        Failure::io(message)
    })
}

/// Writes `text` to the file `path` of the CLI.
fn write(path: &Path, text: &str) -> Result<(), Failure> {
    fs::write(path, text)
        .map_err(|error| Failure::io(format!("cannot write `{}`: {error}", path.display())))
}

/// The human summary: files, edits and what to do next.
fn human(data: &NewOutput) -> String {
    let (create, register) = if data.dry_run {
        ("would create", "would register it")
    } else {
        ("created", "registered it")
    };
    let mut lines = vec![format!(
        "{create} {} ({} files) in {}:",
        data.dir,
        data.files.len(),
        data.workspace
    )];
    lines.extend(data.files.iter().map(|file| format!("  {file}")));
    lines.push(format!("{register} in the CLI:"));
    lines.extend(
        data.edits
            .iter()
            .map(|edit| format!("  {}:{}: {}", edit.file, edit.line, edit.text.trim())),
    );
    lines.push(format!(
        "next: rebuild ferro (`cargo build -p ferro_cli`, which adds the crate to Cargo.lock), \
         then `cargo ferro --game {name} validate` and `cargo test -p {name}`; with several \
         games linked, content commands need --game (ADR-0099)",
        name = data.name
    ));
    lines.join("\n")
}
