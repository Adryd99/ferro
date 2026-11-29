//! The commands of `ferro`, one module each (ADR-0014); every command returns
//! `Result<Exit, Failure>` and prints its result only through `crate::output`.

pub mod assets;
pub mod diff;
pub mod import;
pub mod inspect;
pub mod new;
pub mod query;
pub mod replay;
pub mod scenario;
pub mod schema;
pub mod sim;
pub mod validate;

use crate::cli::{Command, GlobalArgs};
use crate::output::{Exit, Failure};

/// Runs `command`.
pub fn run(command: &Command, global: &GlobalArgs) -> Result<Exit, Failure> {
    match command {
        Command::Validate(args) => validate::run(args, global),
        Command::Schema(args) => schema::run(args, global),
        Command::Sim(args) => sim::run(args, global),
        Command::Inspect(args) => inspect::run(args, global),
        Command::Query(args) => query::run(args, global),
        Command::Diff(args) => diff::run(args, global),
        Command::Replay(args) => replay::run(args, global),
        Command::Scenario(args) => scenario::run(args, global),
        Command::New(args) => new::run(args, global),
        Command::Import(args) => import::run(args, global),
        Command::Assets(args) => assets::run(args, global),
    }
}
