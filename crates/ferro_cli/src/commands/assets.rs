//! `ferro assets <command>`: the imported assets of the content folder. `ferro assets licenses`
//! lists the license and provenance of every manifest and the credits by license (design §7,
//! ADR-0031, ADR-0131).

use clap::{Args, Subcommand};
use ferro_assets::{ContentRoot as AssetRoot, LicenseEntry, LicenseReport, collect_licenses};
use ferro_core::Diagnostic;
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};

/// Arguments of `ferro assets`.
#[derive(Debug, Args)]
pub struct AssetsArgs {
    /// What to do with the imported assets.
    #[command(subcommand)]
    pub command: AssetsCommand,
}

/// The subcommands of `ferro assets`.
#[derive(Debug, Clone, Copy, Subcommand)]
pub enum AssetsCommand {
    /// List the license and provenance of every imported asset (`*.meta.ron`), then the
    /// credits grouped by license.
    Licenses,
}

impl AssetsCommand {
    /// The name of the command, as written in the JSON envelope.
    pub fn name(self) -> &'static str {
        match self {
            Self::Licenses => "assets licenses",
        }
    }
}

/// The assets under one license, for the credits.
#[derive(Debug, Serialize)]
struct Credit<'a> {
    license: &'a str,
    entries: Vec<&'a LicenseEntry>,
}

/// `data` of the JSON envelope of `ferro assets licenses`.
#[derive(Debug, Serialize)]
struct LicensesOutput<'a> {
    content: String,
    count: usize,
    entries: &'a [LicenseEntry],
    credits: Vec<Credit<'a>>,
    diagnostics: &'a [Diagnostic],
}

/// Runs `ferro assets <command>`.
pub fn run(args: &AssetsArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    match args.command {
        AssetsCommand::Licenses => licenses(global),
    }
}

/// Lists the licenses; a manifest that cannot be read or is invalid makes the list incomplete,
/// which is a `validation` failure after the list.
fn licenses(global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let content = project.content()?;
    let report = collect_licenses(&AssetRoot::new(content.path())).map_err(|error| {
        Failure::io(format!(
            "cannot list the manifests of `{}`: {error}",
            content.path().display()
        ))
    })?;
    let data = LicensesOutput {
        content: content.path().display().to_string(),
        count: report.entries.len(),
        entries: &report.entries,
        credits: report
            .by_license()
            .into_iter()
            .map(|(license, entries)| Credit { license, entries })
            .collect(),
        diagnostics: &report.diagnostics,
    };
    let errors = report.diagnostics.iter().filter(|d| d.is_error()).count();
    let failure = |data: Option<serde_json::Value>| Failure {
        data,
        ..Failure::validation(
            format!(
                "the list of licenses is incomplete: {} manifest problem{} (run `ferro validate`)",
                errors,
                if errors == 1 { "" } else { "s" }
            ),
            report.diagnostics.clone(),
        )
    };
    if global.json {
        if errors > 0 {
            return Err(failure(Some(output::to_value(&data)?)));
        }
        output::print_success(AssetsCommand::Licenses.name(), &data)?;
    } else {
        output::print_text(&render(&report, &data.content))?;
        if errors > 0 {
            return Err(failure(None));
        }
    }
    Ok(Exit::Ok)
}

/// The human listing: a table of the assets, the credits by license, the warnings and a summary.
fn render(report: &LicenseReport, content: &str) -> String {
    if report.entries.is_empty() {
        let mut lines: Vec<String> = warnings(report);
        lines.push(format!("no imported assets: no *.meta.ron under {content}"));
        return lines.join("\n");
    }
    let mut rows = vec![["asset", "license", "author", "source", "url"].map(str::to_owned)];
    rows.extend(report.entries.iter().map(|entry| {
        [
            entry.source.to_string(),
            entry.license.name.clone(),
            entry.license.author.clone(),
            entry.license.source.clone(),
            entry.license.url.clone().unwrap_or_default(),
        ]
    }));
    let widths: Vec<usize> = (0..5)
        .map(|column| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut lines: Vec<String> = rows
        .iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            cells.join("  ").trim_end().to_owned()
        })
        .collect();
    lines.push(String::new());
    lines.push("credits:".to_owned());
    let groups = report.by_license();
    for (license, entries) in &groups {
        lines.push(format!("  {license}"));
        for entry in entries {
            let url = entry
                .license
                .url
                .as_ref()
                .map(|url| format!(", {url}"))
                .unwrap_or_default();
            lines.push(format!(
                "    {}: {} ({}){url}",
                entry.source, entry.license.author, entry.license.source
            ));
        }
    }
    lines.extend(warnings(report));
    lines.push(format!(
        "{} imported asset{} under {} license{} in {content}",
        report.entries.len(),
        if report.entries.len() == 1 { "" } else { "s" },
        groups.len(),
        if groups.len() == 1 { "" } else { "s" },
    ));
    lines.join("\n")
}

/// The warnings of the report, one per line (errors go to stderr with the failure).
fn warnings(report: &LicenseReport) -> Vec<String> {
    report
        .diagnostics
        .iter()
        .filter(|d| !d.is_error())
        .map(ToString::to_string)
        .collect()
}
