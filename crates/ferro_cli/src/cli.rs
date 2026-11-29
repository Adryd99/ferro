//! Command-line definition (clap derive). Each command's arguments live in its module under
//! `commands/`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use tracing_subscriber::filter::LevelFilter;

use crate::commands::assets::AssetsArgs;
use crate::commands::diff::DiffArgs;
use crate::commands::import::ImportArgs;
use crate::commands::inspect::InspectArgs;
use crate::commands::new::NewArgs;
use crate::commands::query::QueryArgs;
use crate::commands::replay::ReplayArgs;
use crate::commands::scenario::ScenarioArgs;
use crate::commands::schema::SchemaArgs;
use crate::commands::sim::SimArgs;
use crate::commands::validate::ValidateArgs;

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

    /// The command to run.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The commands of `ferro` (design §9); later milestones add more.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check every content file (scenes, prefabs, materials, input, sounds, UI, scenarios).
    Validate(ValidateArgs),
    /// List the content formats and registered types, or print the JSON Schema of one.
    Schema(SchemaArgs),
    /// Run a scene headless for N ticks at full speed, without rendering.
    Sim(SimArgs),
    /// Dump the state of a scene (every entity or one) as JSON, at a tick.
    Inspect(InspectArgs),
    /// List the entities whose components satisfy an expression, at a tick.
    Query(QueryArgs),
    /// Show the differences between two state snapshots.
    Diff(DiffArgs),
    /// Replay an input recording headless in a scene; --check compares every state hash.
    Replay(ReplayArgs),
    /// Run gameplay scenarios headless and report every expectation.
    Scenario(ScenarioArgs),
    /// Create a game crate with its content folders, an empty scene and a CLAUDE.md.
    New(NewArgs),
    /// Import a raw model, tileable material or HDRI into the content folder (asset pipeline).
    Import(ImportArgs),
    /// Inspect the imported assets (`ferro assets licenses`).
    Assets(AssetsArgs),
}

impl Command {
    /// The name of the command, as written in the JSON envelope.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Validate(_) => "validate",
            Self::Schema(_) => "schema",
            Self::Sim(_) => "sim",
            Self::Inspect(_) => "inspect",
            Self::Query(_) => "query",
            Self::Diff(_) => "diff",
            Self::Replay(_) => "replay",
            Self::Scenario(_) => "scenario",
            Self::New(_) => "new",
            Self::Import(_) => "import",
            Self::Assets(args) => args.command.name(),
        }
    }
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

    /// Game whose types and content to use (default: the only linked game).
    #[arg(long, global = true, value_name = "NAME")]
    pub game: Option<String>,

    /// Content folder to use instead of the game's own.
    #[arg(long, global = true, value_name = "DIR")]
    pub content: Option<PathBuf>,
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
    use std::path::PathBuf;

    use clap::{CommandFactory as _, Parser as _};

    use super::{Cli, Command};

    #[test]
    fn command_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn sim_arguments_parse() {
        let cli = Cli::try_parse_from([
            "ferro",
            "sim",
            "builtin:arena",
            "--ticks",
            "10",
            "--seed",
            "7",
            "--hash-every",
            "2",
            "--json",
        ])
        .expect("valid command line");
        assert!(cli.global.json, "--json is global");
        let Some(Command::Sim(args)) = cli.command else {
            panic!("expected sim");
        };
        assert_eq!(args.scene, "builtin:arena");
        assert_eq!(
            (args.ticks, args.seed, args.hash_every),
            (Some(10), Some(7), Some(2))
        );
        assert_eq!(args.out, std::path::PathBuf::from("out"));
        assert!(
            Cli::try_parse_from(["ferro", "sim", "x", "--ticks", "1", "--hash-every", "0"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from(["ferro", "sim", "x"]).is_err(),
            "--ticks is required"
        );
        let cli = Cli::try_parse_from(["ferro", "sim", "x", "--input", "a.input.ron"])
            .expect("--ticks is optional with --input");
        let Some(Command::Sim(args)) = cli.command else {
            panic!("expected sim");
        };
        assert_eq!(
            (args.ticks, args.input.as_deref()),
            (None, Some("a.input.ron"))
        );
    }

    #[test]
    fn game_and_content_are_global_and_seed_conflicts_with_from() {
        let cli = Cli::try_parse_from([
            "ferro",
            "sim",
            "scenes/range_a.ron",
            "--ticks",
            "5",
            "--from",
            "state.json",
            "--set",
            "bot_1:Health.max=200",
            "--set",
            "Environment.sun.intensity=3",
            "--game",
            "angle_trainer",
            "--content",
            "content",
        ])
        .expect("valid command line");
        assert_eq!(cli.global.game.as_deref(), Some("angle_trainer"));
        assert_eq!(cli.global.content, Some(PathBuf::from("content")));
        let Some(Command::Sim(args)) = cli.command else {
            panic!("expected sim");
        };
        assert_eq!(args.from, Some(PathBuf::from("state.json")));
        assert_eq!(args.set.len(), 2);
        assert_eq!(args.set[0].entity.as_deref(), Some("bot_1"));
        assert!(
            Cli::try_parse_from([
                "ferro", "sim", "x", "--ticks", "1", "--from", "s.json", "--seed", "3"
            ])
            .is_err(),
            "the seed of a snapshot is its own"
        );
        assert!(
            Cli::try_parse_from(["ferro", "sim", "x", "--ticks", "1", "--set", "nothing"]).is_err(),
            "an assignment needs `=`"
        );
    }

    #[test]
    fn the_m2_commands_parse() {
        let parse = |args: &[&str]| {
            let mut line = vec!["ferro"];
            line.extend_from_slice(args);
            Cli::try_parse_from(line).map(|cli| cli.command.map(|c| c.name()))
        };
        assert_eq!(parse(&["validate"]).ok().flatten(), Some("validate"));
        assert_eq!(
            parse(&["validate", "scenes", "prefabs/bot.ron"])
                .ok()
                .flatten(),
            Some("validate")
        );
        assert_eq!(parse(&["schema"]).ok().flatten(), Some("schema"));
        assert_eq!(parse(&["schema", "Health"]).ok().flatten(), Some("schema"));
        assert_eq!(
            parse(&[
                "inspect", "s.ron", "--tick", "3", "--entity", "bot_1", "--out", "a.json"
            ])
            .ok()
            .flatten(),
            Some("inspect")
        );
        assert_eq!(
            parse(&["query", "s.ron", "--tick", "3", "Health.max > 1"])
                .ok()
                .flatten(),
            Some("query")
        );
        assert!(
            parse(&["query", "s.ron"]).is_err(),
            "the expression is required"
        );
        assert_eq!(
            parse(&["diff", "a.json", "b.json", "--check"])
                .ok()
                .flatten(),
            Some("diff")
        );
        assert!(parse(&["diff", "a.json"]).is_err(), "two snapshots");
    }

    #[test]
    fn replay_arguments_parse() {
        let cli = Cli::try_parse_from([
            "ferro",
            "replay",
            "recordings/a.input.ron",
            "--scene",
            "scenes/fps_course.ron",
            "--check",
            "ref/hashes.jsonl",
            "--seed",
            "3",
            "--hash-every",
            "1",
        ])
        .expect("valid command line");
        let Some(Command::Replay(args)) = cli.command else {
            panic!("expected replay");
        };
        assert_eq!(args.recording, "recordings/a.input.ron");
        assert_eq!(args.scene, "scenes/fps_course.ron");
        assert_eq!(args.check.as_deref(), Some("ref/hashes.jsonl"));
        assert_eq!((args.seed, args.hash_every), (Some(3), Some(1)));
        assert_eq!(args.out, PathBuf::from("out"));
        assert!(
            Cli::try_parse_from(["ferro", "replay", "a.input.ron"]).is_err(),
            "--scene is required"
        );
        assert!(
            Cli::try_parse_from([
                "ferro",
                "replay",
                "a.input.ron",
                "--scene",
                "s.ron",
                "--hash-every",
                "0"
            ])
            .is_err()
        );
    }
}
