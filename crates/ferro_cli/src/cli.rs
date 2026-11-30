//! Command-line definition (clap derive). Each command's arguments live in its module under
//! `commands/`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use tracing_subscriber::filter::LevelFilter;

use crate::commands::assets::AssetsArgs;
use crate::commands::bake::BakeArgs;
use crate::commands::bench::BenchArgs;
use crate::commands::diff::DiffArgs;
use crate::commands::golden::GoldenArgs;
use crate::commands::import::ImportArgs;
use crate::commands::inspect::InspectArgs;
use crate::commands::live::LiveArgs;
use crate::commands::new::NewArgs;
use crate::commands::query::QueryArgs;
use crate::commands::record::RecordArgs;
use crate::commands::render::RenderArgs;
use crate::commands::replay::ReplayArgs;
use crate::commands::run::RunArgs;
use crate::commands::scenario::ScenarioArgs;
use crate::commands::schema::SchemaArgs;
use crate::commands::sheet::SheetArgs;
use crate::commands::shot::ShotArgs;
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
    /// Check every content file (scenes, prefabs, materials, particle effects, input, sounds,
    /// UI, scenarios, styles, asset manifests, collision shapes, baked light probes, the golden
    /// manifest).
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
    /// Render every golden of content/golden/golden.ron and compare it with its reference.
    Golden(GoldenArgs),
    /// Measure CPU time per system and GPU time per pass of a scene, against a baseline.
    Bench(BenchArgs),
    /// Create a game crate with its content folders, an empty scene and a CLAUDE.md.
    New(NewArgs),
    /// Import a raw model, tileable material or HDRI into the content folder (asset pipeline).
    Import(ImportArgs),
    /// Inspect the imported assets (`ferro assets licenses`).
    Assets(AssetsArgs),
    /// Run a scene headless with offscreen rendering: a PNG at each tick of --shot.
    Render(RenderArgs),
    /// One screenshot of a scene, from a camera, optionally with a debug view.
    Shot(ShotArgs),
    /// A contact sheet of several cameras and views of a scene in one PNG.
    Sheet(SheetArgs),
    /// Play a scene in a window, with the HUD, the pause menu (Esc) and hot reload.
    Run(RunArgs),
    /// Play a scene in a window and record the input (recordings/<scene>-NNN.input.ron).
    Record(RecordArgs),
    /// Bake the light probes of a scene's probe volume into its .probes file.
    Bake(BakeArgs),
    /// Call the live protocol of a game played with `ferro run --live` (state, settings, screenshots).
    Live(LiveArgs),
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
            Self::Golden(_) => "golden",
            Self::Bench(_) => "bench",
            Self::New(_) => "new",
            Self::Import(_) => "import",
            Self::Assets(args) => args.command.name(),
            Self::Render(_) => "render",
            Self::Shot(_) => "shot",
            Self::Sheet(_) => "sheet",
            Self::Run(_) => "run",
            Self::Record(_) => "record",
            Self::Bake(_) => "bake",
            Self::Live(_) => "live",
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
    fn the_window_commands_parse_with_their_defaults() {
        let cli = Cli::try_parse_from([
            "ferro",
            "run",
            "scenes/range_a.ron",
            "--record",
            "session.input.ron",
            "--frame-cap",
            "240",
            "--sensitivity",
            "0.35",
            "--no-vsync",
        ])
        .expect("valid command line");
        let Some(Command::Run(args)) = cli.command else {
            panic!("expected run");
        };
        assert_eq!(args.play.scene, "scenes/range_a.ron");
        assert_eq!(args.out, PathBuf::from("out"));
        assert_eq!(args.record, Some(PathBuf::from("session.input.ron")));
        assert_eq!((args.play.frame_cap, args.play.no_vsync), (Some(240), true));
        assert_eq!(args.play.sensitivity, Some(0.35));
        assert_eq!(args.play.size.to_string(), "1280x720");
        // Without `--volume`, `--fov` and `--settings` the player's file decides (ADR-0177).
        assert_eq!((args.play.volume, args.play.fov), (None, None));
        assert_eq!(args.play.settings, None);
        assert!(!args.play.no_reload && !args.play.fullscreen && !args.play.no_start_menu);

        let cli = Cli::try_parse_from([
            "ferro",
            "run",
            "s.ron",
            "--settings",
            "me.ron",
            "--no-start-menu",
            "--volume",
            "40",
        ])
        .expect("valid command line");
        let Some(Command::Run(args)) = cli.command else {
            panic!("expected run");
        };
        assert_eq!(args.play.settings, Some(PathBuf::from("me.ron")));
        assert!(args.play.no_start_menu);
        assert_eq!(args.play.volume, Some(40.0));

        let cli = Cli::try_parse_from(["ferro", "record", "s.ron", "--out", "a.input.ron"])
            .expect("valid command line");
        let Some(Command::Record(args)) = cli.command else {
            panic!("expected record");
        };
        assert_eq!(args.out, Some(PathBuf::from("a.input.ron")));
        assert_eq!(args.run_out, PathBuf::from("out"));
        assert!(Cli::try_parse_from(["ferro", "run", "s.ron", "--frames", "0"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "record", "s.ron", "--record", "x"]).is_err());
    }

    #[test]
    fn the_live_mode_parses_on_run_and_record_and_its_client_takes_params() {
        let cli = Cli::try_parse_from(["ferro", "run", "s.ron", "--live", "--port", "4100"])
            .expect("valid command line");
        let Some(Command::Run(args)) = cli.command else {
            panic!("expected run");
        };
        assert!(args.play.live);
        assert_eq!(args.play.port, Some(4100));
        let cli = Cli::try_parse_from(["ferro", "record", "s.ron", "--live"])
            .expect("valid command line");
        let Some(Command::Record(args)) = cli.command else {
            panic!("expected record");
        };
        assert!(args.play.live && args.play.port.is_none());
        assert!(
            Cli::try_parse_from(["ferro", "run", "s.ron", "--port", "4100"]).is_err(),
            "--port needs --live"
        );

        let cli = Cli::try_parse_from([
            "ferro",
            "live",
            "state.set",
            "bot_1:BotBrain.reaction_ms=180",
            "Environment.sun.intensity=-1",
            "--out",
            "runs/a",
            "--json",
        ])
        .expect("valid command line");
        assert!(cli.global.json);
        let Some(Command::Live(args)) = cli.command else {
            panic!("expected live");
        };
        assert_eq!(args.method, "state.set");
        assert_eq!(
            args.params,
            [
                "bot_1:BotBrain.reaction_ms=180",
                "Environment.sun.intensity=-1"
            ]
        );
        assert_eq!(args.out, PathBuf::from("runs/a"));
        assert_eq!(args.timeout, 30.0);
        assert!(Cli::try_parse_from(["ferro", "live"]).is_err(), "a method");
    }

    #[test]
    fn the_render_commands_parse_with_their_defaults() {
        let cli = Cli::try_parse_from([
            "ferro",
            "render",
            "scenes/range_a.ron",
            "--shot",
            "0,64,127",
            "--view",
            "albedo",
        ])
        .expect("valid command line");
        let Some(Command::Render(args)) = cli.command else {
            panic!("expected render");
        };
        assert_eq!(args.shot, [0, 64, 127]);
        assert_eq!(args.view.name(), "albedo");
        assert_eq!((args.width, args.height), (960, 540), "the golden size");
        assert_eq!(args.camera, None);

        let cli = Cli::try_parse_from(["ferro", "shot", "s.ron", "--camera", "cam", "--tick", "3"])
            .expect("valid command line");
        let Some(Command::Shot(args)) = cli.command else {
            panic!("expected shot");
        };
        assert_eq!(
            (args.camera.as_deref(), args.tick, args.view.name()),
            (Some("cam"), Some(3), "lit")
        );

        let cli = Cli::try_parse_from(["ferro", "sheet", "s.ron", "--views", "lit,normals"])
            .expect("valid command line");
        let Some(Command::Sheet(args)) = cli.command else {
            panic!("expected sheet");
        };
        assert!(args.cameras.is_empty(), "every camera by default");
        let views: Vec<&str> = args.views.iter().map(|view| view.name()).collect();
        assert_eq!(views, ["lit", "normals"]);
        assert_eq!((args.width, args.height), (480, 270));
        assert!(
            Cli::try_parse_from(["ferro", "shot", "s.ron", "--width", "0"]).is_err(),
            "sizes start at 1"
        );
        assert!(Cli::try_parse_from(["ferro", "sheet", "s.ron", "--views", "lit,shiny"]).is_err());
    }

    #[test]
    fn the_bake_command_parses_with_its_defaults() {
        let cli = Cli::try_parse_from(["ferro", "bake", "scenes/fps_course.ron"])
            .expect("valid command line");
        let Some(Command::Bake(args)) = cli.command else {
            panic!("expected bake");
        };
        assert_eq!(args.scene, "scenes/fps_course.ron");
        assert_eq!(
            (args.samples, args.bounces, args.seed, args.threads),
            (1024, 3, 0, 0),
            "the defaults of ADR-0190"
        );
        assert_eq!((args.counts, args.spacing, args.out), (None, None, None));
        let cli = Cli::try_parse_from([
            "ferro",
            "bake",
            "s.ron",
            "--counts",
            "4,2,4",
            "--samples",
            "64",
            "--out",
            "trial.probes",
        ])
        .expect("valid command line");
        let Some(Command::Bake(args)) = cli.command else {
            panic!("expected bake");
        };
        assert_eq!(args.counts, Some([4, 2, 4]));
        assert_eq!(args.out, Some(PathBuf::from("trial.probes")));
        let refused = |line: &[&str]| {
            let mut full = vec!["ferro", "bake", "s.ron"];
            full.extend_from_slice(line);
            Cli::try_parse_from(full).is_err()
        };
        assert!(
            refused(&["--counts", "4,2,4", "--spacing", "0.5"]),
            "one or the other"
        );
        assert!(refused(&["--counts", "4,2"]));
        assert!(refused(&["--spacing", "0"]));
        assert!(refused(&["--samples", "0"]));
        assert!(refused(&["--bounces", "17"]));
        assert!(refused(&["--threads", "257"]));
    }

    #[test]
    fn bench_arguments_parse_with_their_defaults() {
        let cli = Cli::try_parse_from(["ferro", "bench", "scenes/fps_course.ron"])
            .expect("valid command line");
        let Some(Command::Bench(args)) = cli.command else {
            panic!("expected bench");
        };
        assert_eq!(
            (args.frames, args.warmup, args.width, args.height),
            (300, 30, 2560, 1440),
            "1440p, the design's target"
        );
        assert_eq!((&args.baseline, &args.save_baseline), (&None, &None));
        assert_eq!((args.tolerance, args.noise_floor_ms), (0.25, 0.05));
        assert_eq!(args.out, PathBuf::from("out"));
        let cli = Cli::try_parse_from([
            "ferro",
            "bench",
            "s.ron",
            "--baseline",
            "--save-baseline",
            "new.json",
            "--frames",
            "5",
        ])
        .expect("valid command line");
        let Some(Command::Bench(args)) = cli.command else {
            panic!("expected bench");
        };
        assert_eq!(
            args.baseline,
            Some(None),
            "the adapter's baseline in the content"
        );
        assert_eq!(args.save_baseline, Some(Some(PathBuf::from("new.json"))));
        assert_eq!(args.frames, 5);
        assert!(Cli::try_parse_from(["ferro", "bench", "s.ron", "--frames", "0"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "bench", "s.ron", "--width", "0"]).is_err());
        assert!(
            Cli::try_parse_from(["ferro", "bench"]).is_err(),
            "the scene is required"
        );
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
