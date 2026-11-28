//! Command-line definition (clap derive).

use clap::{Args, Parser, ValueEnum};
use tracing_subscriber::filter::LevelFilter;

/// Command line of the `ferro` binary.
#[derive(Debug, Parser)]
#[command(
    name = "ferro",
    about = "Ferro: AI-native 3D engine. The CLI is the editor.",
    long_about = "Ferro: AI-native 3D engine. The CLI is the editor.\n\n\
                  Every command prints human-readable text by default and exactly one JSON \
                  document on stdout with --json. Logs go to stderr.\n\
                  Exit codes: 0 ok, 1 user or validation error, 2 test failed, 3 internal error.",
    disable_version_flag = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Options shared by every command.
    #[command(flatten)]
    pub global: GlobalArgs,

    /// Print version information and exit (with --json: name, version, target, profile, features).
    #[arg(short = 'V', long)]
    pub version: bool,
}

/// Options accepted by every command.
#[derive(Debug, Args)]
pub struct GlobalArgs {
    /// Machine-readable mode: one JSON document on stdout, JSON Lines logs on stderr.
    #[arg(long, global = true)]
    pub json: bool,

    /// Log verbosity on stderr.
    #[arg(long, global = true, value_enum, default_value_t = LogLevel::Info)]
    pub log_level: LogLevel,
}

/// Log verbosity accepted by `--log-level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LogLevel {
    /// Only errors.
    Error,
    /// Errors and warnings.
    Warn,
    /// Normal progress messages.
    Info,
    /// Details useful while debugging.
    Debug,
    /// Everything.
    Trace,
}

impl From<LogLevel> for LevelFilter {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Error => Self::ERROR,
            LogLevel::Warn => Self::WARN,
            LogLevel::Info => Self::INFO,
            LogLevel::Debug => Self::DEBUG,
            LogLevel::Trace => Self::TRACE,
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::Cli;

    #[test]
    fn command_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
