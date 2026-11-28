//! The commands of `ferro`, one module each (ADR-0014); every command returns
//! `Result<Exit, Failure>` and prints its result only through `crate::output`.

pub mod sim;

use crate::cli::{Command, GlobalArgs};
use crate::output::{Exit, Failure};

/// Runs `command`.
pub fn run(command: &Command, global: &GlobalArgs) -> Result<Exit, Failure> {
    match command {
        Command::Sim(args) => sim::run(args, global),
    }
}
