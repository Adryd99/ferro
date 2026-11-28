//! `ferro diff a.json b.json [--check]`: the differences between two state snapshots (design
//! §9, ADR-0092); exit 0 whether they differ or not, 2 with `--check` when they differ
//! (ADR-0099).

use std::path::PathBuf;

use clap::Args;
use ferro_ecs::Change;
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::output::{self, Exit, Failure};
use crate::scenes;

/// Arguments of `ferro diff`.
#[derive(Debug, Args)]
pub struct DiffArgs {
    /// The first snapshot (`ferro inspect --out`, or snapshot.json of a run).
    pub a: PathBuf,

    /// The second snapshot.
    pub b: PathBuf,

    /// Exit with 2 (check failed) when the snapshots differ.
    #[arg(long)]
    pub check: bool,
}

/// `data` of the JSON envelope of `ferro diff`.
#[derive(Debug, Serialize)]
struct DiffOutput<'a> {
    a: String,
    b: String,
    identical: bool,
    count: usize,
    changes: &'a [Change],
}

/// Reads both snapshots and prints what changed from the first to the second.
pub fn run(args: &DiffArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let a = scenes::read_snapshot(&args.a)?;
    let b = scenes::read_snapshot(&args.b)?;
    let diff = a.diff(&b);
    let data = DiffOutput {
        a: args.a.display().to_string(),
        b: args.b.display().to_string(),
        identical: diff.is_empty(),
        count: diff.len(),
        changes: &diff.changes,
    };
    let failed = args.check && !diff.is_empty();
    if global.json && failed {
        return Err(check_failure(&data)?);
    }
    if global.json {
        output::print_success("diff", &data)?;
    } else {
        let plural = if data.count == 1 { "" } else { "s" };
        let summary = if data.identical {
            format!("{} and {} are identical", data.a, data.b)
        } else {
            format!(
                "{} difference{plural} from {} to {}",
                data.count, data.a, data.b
            )
        };
        let text = if data.identical {
            summary
        } else {
            format!("{diff}\n{summary}")
        };
        output::print_text(&text)?;
        if failed {
            return Err(check_failure(&data)?);
        }
    }
    Ok(Exit::Ok)
}

/// The `test_failed` failure of `--check` for different snapshots, with the diff as `data`.
fn check_failure(data: &DiffOutput<'_>) -> Result<Failure, Failure> {
    let first = data
        .changes
        .first()
        .map(|change| format!("; first: {change}"))
        .unwrap_or_default();
    let plural = if data.count == 1 { "" } else { "s" };
    Ok(Failure::test_failed(
        format!(
            "the snapshots differ in {} place{plural}{first}",
            data.count
        ),
        Some(output::to_value(data)?),
    ))
}
