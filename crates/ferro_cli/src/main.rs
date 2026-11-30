//! `ferro`: the command-line interface of the Ferro engine.
//!
//! The CLI is the editor. Every command prints human-readable text by default and exactly one
//! JSON document on stdout with `--json`; logs always go to stderr (JSON Lines with `--json`).
//! Exit codes: 0 ok, 1 user or validation error, 2 test failed, 3 internal error (ADR-0002).
//! Each command lives in its own module under `commands/` (ADR-0014); the content commands of
//! M2 (`validate`, `schema`, `inspect`, `query`, `diff`, scene files in `sim`) follow ADR-0099;
//! the offscreen render commands of M3 (`render`, `shot`, `sheet`) follow ADR-0111, the window
//! commands (`run`, `record`) ADR-0112, the light probe bake (`bake`) ADR-0192, the live client
//! (`live`) and `--live` ADR-0210, `golden` ADR-0201 and `bench` ADR-0203.

mod cli;
mod commands;
mod formats;
mod games;
mod logging;
mod offscreen;
mod output;
mod scenes;
mod set;
mod state;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

use clap::{CommandFactory as _, Parser as _};

use crate::cli::{Cli, Command};
use crate::output::{Exit, Failure};

fn main() -> ExitCode {
    let json = output::json_requested(std::env::args_os().skip(1));
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => return output::report_clap_error(&err, json),
    };
    logging::init(cli.global.log_level, cli.global.json);
    if cli.global.json {
        // A panic must not break the JSON Lines stream on stderr.
        panic::set_hook(Box::new(
            |info| tracing::error!(panic = %info, "internal error"),
        ));
    }
    tracing::debug!(version = env!("CARGO_PKG_VERSION"), "ferro started");

    let command = cli.command.as_ref().map(Command::name);
    let result = panic::catch_unwind(AssertUnwindSafe(|| run(&cli))).unwrap_or_else(|_| {
        Err(Failure::internal(
            "the command panicked; see the log on stderr",
        ))
    });
    match result {
        Ok(exit) => exit.into(),
        Err(failure) => output::report_failure(&failure, command, cli.global.json),
    }
}

/// Executes the parsed command line and returns the exit status.
fn run(cli: &Cli) -> Result<Exit, Failure> {
    if cli.version {
        output::print_version(cli.global.json)?;
        return Ok(Exit::Ok);
    }
    match &cli.command {
        Some(command) => commands::run(command, &cli.global),
        None => {
            if !cli.global.json {
                // Same text clap prints for a bare `ferro`, so humans see the commands.
                let _ = Cli::command().write_long_help(&mut std::io::stderr());
            }
            Err(Failure::usage("no command given; run `ferro --help`"))
        }
    }
}
