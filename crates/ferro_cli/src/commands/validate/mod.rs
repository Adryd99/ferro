//! `ferro validate [paths...]`: checks every RON file of the content folder, or the given files
//! and folders, with the validator of its format, and reports every problem with file, line,
//! column and field (design §5, §9, ADR-0002, ADR-0099); import manifests, collision files and
//! budgets follow ADR-0131, particle effects ADR-0154, baked light probes (`*.probes`) ADR-0191
//! and ADR-0192.

mod assets;
mod files;
mod particles;
mod probes;
pub mod scenario;
mod style;

use clap::Args;
use ferro_app::Game;
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_ecs::Registry;
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::formats::Format;
use crate::games::Project;
use crate::output::{self, Exit, Failure};

use assets::AssetChecks;
use files::Selection;

/// Arguments of `ferro validate`.
#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Files or folders of the content folder to check (default: all of it).
    #[arg(value_name = "PATH")]
    pub paths: Vec<String>,
}

/// One checked file in the JSON output.
#[derive(Debug, Serialize)]
struct FileReport {
    file: String,
    /// The format (`scene`, `sound`, ...), `null` when the file was not validated.
    format: Option<&'static str>,
    errors: usize,
    warnings: usize,
}

/// `data` of the JSON envelope of a successful `ferro validate`.
#[derive(Debug, Serialize)]
struct ValidateOutput<'a> {
    content: String,
    files: Vec<FileReport>,
    validated: usize,
    not_validated: usize,
    errors: usize,
    warnings: usize,
    diagnostics: &'a [Diagnostic],
}

/// Checks the files and prints the diagnostics and a summary; any error is a `validation`
/// failure (exit 1).
pub fn run(args: &ValidateArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let root = project.content()?;
    let registry = project.game.registry();
    let selection = Selection::of(&project, root, &args.paths)?;
    let checked = check(&project.game, root, &registry, &selection);
    let errors = checked.diagnostics.iter().filter(|d| d.is_error()).count();
    let warnings = checked.diagnostics.len() - errors;
    let validated = checked.formats.iter().filter(|(_, f)| f.is_some()).count();
    let summary = Summary {
        content: root.path().display().to_string(),
        files: checked.formats.len(),
        validated,
        errors,
        warnings,
    };
    if errors > 0 {
        return Err(Failure::validation(summary.failure(), checked.diagnostics));
    }
    if global.json {
        let files = checked
            .formats
            .iter()
            .map(|(file, format)| FileReport {
                file: file.clone(),
                format: format.map(Format::name),
                errors: 0,
                warnings: checked
                    .diagnostics
                    .iter()
                    .filter(|d| d.file.as_deref() == Some(file.as_str()))
                    .count(),
            })
            .collect();
        output::print_success(
            "validate",
            &ValidateOutput {
                content: summary.content.clone(),
                files,
                validated,
                not_validated: summary.files - validated,
                errors,
                warnings,
                diagnostics: &checked.diagnostics,
            },
        )?;
    } else {
        let mut lines: Vec<String> = checked
            .diagnostics
            .iter()
            .map(ToString::to_string)
            .collect();
        lines.push(summary.success());
        output::print_text(&lines.join("\n"))?;
    }
    Ok(Exit::Ok)
}

/// The totals of a validation.
struct Summary {
    content: String,
    files: usize,
    validated: usize,
    errors: usize,
    warnings: usize,
}

impl Summary {
    /// `checked 8 files in <dir>: 7 validated, 1 not validated; no errors, 1 warning`.
    fn success(&self) -> String {
        format!(
            "checked {} in {}: {} validated, {} not validated; no errors, {}",
            count(self.files, "file"),
            self.content,
            self.validated,
            self.files - self.validated,
            count(self.warnings, "warning")
        )
    }

    /// `validation failed: 5 errors, 1 warning (8 files checked in <dir>)`.
    fn failure(&self) -> String {
        format!(
            "validation failed: {}, {} ({} checked in {})",
            count(self.errors, "error"),
            count(self.warnings, "warning"),
            count(self.files, "file"),
            self.content
        )
    }
}

/// `1 file`, `2 files`.
fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// What a validation found: the format of every selected file (`None`: not validated), by
/// path, and every diagnostic, sorted by file, line and column, without duplicates.
struct Checked {
    formats: Vec<(String, Option<Format>)>,
    diagnostics: Vec<Diagnostic>,
}

/// Checks every file of `selection`, then the scenes against their baked probes (the game's
/// apps make their bake input, ADR-0192).
fn check(game: &Game, root: &ContentRoot, registry: &Registry, selection: &Selection) -> Checked {
    let mut diagnostics = selection.diagnostics.clone();
    let mut formats = Vec::new();
    let mut sounds = Vec::new();
    let mut scenes = Vec::new();
    let mut probe_files = Vec::new();
    let mut asset_checks = AssetChecks::new(root);
    for file in &selection.files {
        if probes::is_probe_file(file) {
            // Binary: read as bytes.
            diagnostics.extend(probes::check_file(root, file));
            formats.push((file.to_string(), Some(Format::Probes)));
            probe_files.push(file.clone());
            continue;
        }
        let text = match root.read_to_string(file) {
            Ok(text) => text,
            Err(error) => {
                diagnostics.push(error.to_diagnostic());
                formats.push((file.to_string(), None));
                continue;
            }
        };
        let format = Format::detect(file, &text);
        if format == Some(Format::Scene) {
            scenes.push(file.clone());
        }
        match format {
            Some(Format::Sound) => sounds.push(file.clone()),
            Some(format) if AssetChecks::handles(format) => {
                diagnostics.extend(asset_checks.check(format, file, &text));
            }
            Some(format) => diagnostics.extend(check_file(format, root, registry, file, &text)),
            None => diagnostics.push(files::not_validated(
                file.path(),
                "Ferro has no format for this file",
            )),
        }
        formats.push((file.to_string(), format));
    }
    if !sounds.is_empty() {
        diagnostics.extend(files::check_sounds(root, &sounds, selection.everything));
    }
    diagnostics.extend(probes::check_scenes(
        game,
        root,
        registry,
        selection.everything,
        (&scenes, &probe_files),
    ));
    formats.extend(selection.others.iter().map(|name| (name.clone(), None)));
    formats.sort();
    Checked {
        formats,
        diagnostics: sorted_unique(diagnostics),
    }
}

/// The problems of one file of a format other than sounds (checked together).
fn check_file(
    format: Format,
    root: &ContentRoot,
    registry: &Registry,
    file: &AssetPath,
    text: &str,
) -> Vec<Diagnostic> {
    let name = file.path();
    match format {
        Format::Scene | Format::Prefab | Format::Material => format
            .content_kind()
            .map(|kind| kind.check(root, registry, file))
            .unwrap_or_default(),
        Format::Bindings => ferro_input::Bindings::from_ron(text, name)
            .err()
            .unwrap_or_default(),
        Format::InputRecording => ferro_input::InputRecording::from_ron(text, name)
            .err()
            .unwrap_or_default(),
        Format::Screen => ferro_ui::parse_screen(text, name)
            .err()
            .map(|error| error.diagnostics)
            .unwrap_or_default(),
        Format::Scenario => scenario::check(root, registry, file, text),
        Format::Particles => particles::check(root, file, text),
        // The manifest with the game's content and the references it must produce (ADR-0201).
        Format::GoldenManifest => crate::commands::golden::validate_manifest(root, registry),
        // The look and the LUT it names (ADR-0204).
        Format::Style => style::check(root, file, text),
        // Checked together (sounds), by `AssetChecks` or as bytes (probes); snapshots are not
        // content.
        Format::Sound
        | Format::Snapshot
        | Format::AssetMeta
        | Format::Collision
        | Format::ImportConfig
        | Format::Probes => Vec::new(),
    }
}

/// `diagnostics` sorted by file, line and column (stable), each distinct one once.
fn sorted_unique(diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let mut unique: Vec<Diagnostic> = Vec::with_capacity(diagnostics.len());
    for diagnostic in diagnostics {
        if !unique.contains(&diagnostic) {
            unique.push(diagnostic);
        }
    }
    unique.sort_by(|a, b| {
        (a.file.as_deref(), a.line, a.column).cmp(&(b.file.as_deref(), b.line, b.column))
    });
    unique
}

#[cfg(test)]
mod tests {
    use ferro_core::Diagnostic;

    use super::{Summary, sorted_unique};

    #[test]
    fn diagnostics_are_sorted_and_duplicates_dropped() {
        let at = |file: &str, line: u32, message: &str| {
            Diagnostic::error(message).in_file(file).at(line, 1)
        };
        let sorted = sorted_unique(vec![
            at("b.ron", 1, "x"),
            at("a.ron", 9, "y"),
            at("a.ron", 2, "z"),
            at("b.ron", 1, "x"),
            Diagnostic::warning("no file"),
        ]);
        let lines: Vec<String> = sorted.iter().map(ToString::to_string).collect();
        assert_eq!(
            lines,
            [
                "warning: no file",
                "a.ron:2:1: error: z",
                "a.ron:9:1: error: y",
                "b.ron:1:1: error: x"
            ]
        );
    }

    #[test]
    fn summaries_count_files_errors_and_warnings() {
        let summary = Summary {
            content: "content".to_owned(),
            files: 8,
            validated: 7,
            errors: 0,
            warnings: 1,
        };
        assert_eq!(
            summary.success(),
            "checked 8 files in content: 7 validated, 1 not validated; no errors, 1 warning"
        );
        let failed = Summary {
            errors: 5,
            warnings: 0,
            ..summary
        };
        assert_eq!(
            failed.failure(),
            "validation failed: 5 errors, 0 warnings (8 files checked in content)"
        );
    }
}
