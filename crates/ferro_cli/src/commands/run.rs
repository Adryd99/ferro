//! `ferro run <scene>`: plays a scene of the game in a window (design §9, ADR-0112), with the
//! HUD, the game's start, pause and results menus, hot reload, optional input recording
//! (`--record`) and the run files of a headless run in `--out`, where the game also writes its
//! files (ADR-0176). The player's settings are the game's, then the player's file (ADR-0177),
//! then the command line. `ferro record` is the same with a recording file by default and
//! without the start menu. With `--live` the game serves the live protocol while it is played
//! (ADR-0210, `ferro live`).

use std::fmt;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::SystemTime;

use clap::Args;
use ferro_app::BUILTIN_PREFIX;
use ferro_app::render::CameraChoice;
use ferro_app::session::{
    FOV_RANGE, PlayerSettings, SessionOptions, SettingsOverrides, user_settings_file,
};
use ferro_core::AssetPath;
use ferro_input::SensitivitySetting;

use crate::cli::GlobalArgs;
use crate::commands::sim::command_line;
use crate::games::Project;
use crate::output::{Exit, Failure};
use crate::scenes;
use crate::set::{self, Assignment};

/// The window size of `--size`: `WIDTHxHEIGHT` in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl FromStr for WindowSize {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || format!("`{text}` is not a size: write WIDTHxHEIGHT, e.g. 1920x1080");
        let (width, height) = text.split_once(['x', 'X']).ok_or_else(invalid)?;
        let side = |value: &str| {
            value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|side| (1..=16384).contains(side))
                .ok_or_else(invalid)
        };
        Ok(Self {
            width: side(width)?,
            height: side(height)?,
        })
    }
}

impl fmt::Display for WindowSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

/// What `ferro run` and `ferro record` share.
#[derive(Debug, Args)]
pub struct PlayArgs {
    /// Scene to play: a scene file in the content folder (`scenes/range_a.ron`).
    pub scene: String,

    /// Camera entity to look through (default: the scene's primary camera, else the first).
    #[arg(long, value_name = "NAME")]
    pub camera: Option<String>,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Change a field after loading (and after every hot-reload rebuild):
    /// `[entity:]Component.field=value` or `Resource.field=value`. Repeatable.
    #[arg(long = "set", value_name = "[ENTITY:]PATH=VALUE")]
    pub set: Vec<Assignment>,

    /// Also record the state hash every K ticks in hashes.jsonl (the last tick always is).
    #[arg(long, value_name = "K", value_parser = clap::value_parser!(u64).range(1..))]
    pub hash_every: Option<u64>,

    /// Quit after N ticks.
    #[arg(long, value_name = "N")]
    pub ticks: Option<u64>,

    /// Quit after N presented frames.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub frames: Option<u64>,

    /// Window size in physical pixels.
    #[arg(long, value_name = "WxH", default_value = "1280x720")]
    pub size: WindowSize,

    /// Borderless fullscreen on the current monitor.
    #[arg(long)]
    pub fullscreen: bool,

    /// Present without vertical sync (lowest latency; see also --frame-cap).
    #[arg(long)]
    pub no_vsync: bool,

    /// Frames per second at most (0: no cap; default: the player's settings, else none).
    #[arg(long, value_name = "FPS")]
    pub frame_cap: Option<u32>,

    /// Mouse sensitivity in Valorant units (0.07 degrees per count times the value; default:
    /// the player's settings, else the game's).
    #[arg(long, value_name = "SENS")]
    pub sensitivity: Option<f64>,

    /// Vertical field of view in degrees, 1 to 179 (default: the player's settings, else the
    /// game's, else the camera's).
    #[arg(long, value_name = "DEGREES")]
    pub fov: Option<f32>,

    /// Master volume, 0 to 100 (default: the player's settings, else 100).
    #[arg(long, value_name = "PERCENT")]
    pub volume: Option<f32>,

    /// The player's settings file, read at the start and written by the settings menu
    /// (default: `settings.ron` in the user's configuration folder, ADR-0177).
    #[arg(long, value_name = "FILE")]
    pub settings: Option<PathBuf>,

    /// Play the scene at once, without the game's start menu.
    #[arg(long)]
    pub no_start_menu: bool,

    /// Do not watch the content folder (no hot reload).
    #[arg(long)]
    pub no_reload: bool,

    /// Serve the live protocol on 127.0.0.1 while playing (ADR-0210): `ferro live <method>`
    /// reads the port and the token from live.json in the output folder.
    #[arg(long)]
    pub live: bool,

    /// Port of the live protocol (default: a free port, written in live.json).
    #[arg(long, value_name = "PORT", requires = "live")]
    pub port: Option<u16>,
}

/// Arguments of `ferro run`.
#[derive(Debug, Args)]
pub struct RunArgs {
    /// What to play and how.
    #[command(flatten)]
    pub play: PlayArgs,

    /// Output directory for run.json, events.jsonl, metrics.jsonl, hashes.jsonl and
    /// snapshot.json.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,

    /// Record the session's input into this file (*.input.ron), to replay it with
    /// `ferro sim <scene> --input FILE`.
    #[arg(long, value_name = "FILE")]
    pub record: Option<PathBuf>,
}

/// Plays the scene and prints the summary.
pub fn run(args: &RunArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    play("run", global, &args.play, &args.out, args.record.clone())
}

/// The player's settings of the command line: they win over the player's file and the game's.
fn overrides(args: &PlayArgs) -> Result<SettingsOverrides, Failure> {
    let mut overrides = SettingsOverrides {
        frame_cap: args.frame_cap,
        vsync: args.no_vsync.then_some(false),
        ..SettingsOverrides::default()
    };
    if let Some(sens) = args.sensitivity {
        let setting = SensitivitySetting::Valorant(sens);
        setting
            .resolve()
            .map_err(|error| Failure::usage(format!("--sensitivity {sens}: {error}")))?;
        overrides.sensitivity = Some(setting);
    }
    if let Some(fov) = args.fov {
        if !FOV_RANGE.contains(&fov) {
            return Err(Failure::usage(format!(
                "--fov {fov}: expected vertical degrees from {} to {}",
                FOV_RANGE.start(),
                FOV_RANGE.end()
            )));
        }
        overrides.fov = Some(fov);
    }
    if let Some(volume) = args.volume {
        if !(0.0..=100.0).contains(&volume) {
            return Err(Failure::usage(format!(
                "--volume {volume}: expected a volume from 0 to 100"
            )));
        }
        overrides.volume = Some(volume);
    }
    Ok(overrides)
}

/// The scene file named by `args.scene`, which must exist.
fn scene_path(project: &Project, scene: &str) -> Result<AssetPath, Failure> {
    if scene.starts_with(BUILTIN_PREFIX) {
        return Err(Failure::usage(format!(
            "`ferro run` plays a scene file of the game; `{scene}` is a scene written in code, \
             without cameras: try `ferro sim {scene}`"
        )));
    }
    let root = project.content()?;
    let path = project.content_path(scene)?;
    if let Err(error) = root.resolve(&path) {
        return Err(scenes::missing_scene(&error, root.path()));
    }
    Ok(path)
}

/// The session options of the command line (the window opens from them).
pub(crate) fn session_options(
    project: &Project,
    args: &PlayArgs,
    out: &Path,
    record: Option<PathBuf>,
) -> Result<SessionOptions, Failure> {
    let scene = scene_path(project, &args.scene)?;
    let overrides = overrides(args)?;
    let settings =
        PlayerSettings::for_game(&project.game, project.content()?).map_err(|diagnostics| {
            Failure::validation(
                format!(
                    "the settings of the game `{}` cannot be read",
                    project.game.name
                ),
                diagnostics,
            )
        })?;
    let assignments = args.set.clone();
    let start_menu = !args.no_start_menu && record.is_none();
    Ok(SessionOptions {
        seed: args.seed,
        camera: CameraChoice::from_name(args.camera.as_deref()),
        settings,
        overrides,
        settings_file: args
            .settings
            .clone()
            .or_else(|| user_settings_file(project.game.name)),
        start_menu,
        started_at: Some(SystemTime::now()),
        audio: ferro_app::AudioOutput::Device,
        record,
        out_dir: Some(out.to_path_buf()),
        hash_every: args.hash_every.and_then(NonZeroU64::new),
        command: command_line(),
        ticks: args.ticks,
        frames: args.frames,
        hot_reload: !args.no_reload,
        prepare: (!assignments.is_empty()).then(|| {
            Box::new(move |world: &mut ferro_ecs::World| {
                set::apply(world, &assignments).map_err(|failure| failure.message)
            }) as ferro_app::session::Prepare
        }),
        ..SessionOptions::new(scene)
    })
}

/// Plays a session in a window: the shared body of `ferro run` and `ferro record`.
pub(crate) fn play(
    command: &str,
    global: &GlobalArgs,
    args: &PlayArgs,
    out: &Path,
    record: Option<PathBuf>,
) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let options = session_options(&project, args, out, record)?;
    #[cfg(feature = "window")]
    {
        windowed::play(command, global, &project, options, args, out)
    }
    #[cfg(not(feature = "window"))]
    {
        drop(options);
        Err(Failure::usage(format!(
            "`ferro {command}` opens a window, but this ferro was built without the `window` \
             feature (a headless build, ADR-0001): build it with the default features"
        )))
    }
}

/// The window path of `ferro run` and `ferro record` (feature `window`).
#[cfg(feature = "window")]
mod windowed {
    use std::path::Path;

    use ferro_app::SceneAppError;
    use ferro_app::live::{LiveOptions, LiveServer};
    use ferro_app::session::{LiveSummary, RecordingReport, Session, SessionError, SessionOptions};
    use ferro_app::window::{self, WindowError, WindowOptions};
    use ferro_core::{AssetPath, ContentRoot, Hash64};
    use ferro_render::AdapterRequest;
    use serde::Serialize;

    use super::PlayArgs;
    use crate::cli::GlobalArgs;
    use crate::games::Project;
    use crate::output::{self, Exit, Failure};
    use crate::scenes;

    /// The failure of a session that cannot start.
    fn start_failure(scene: &AssetPath, error: SessionError) -> Failure {
        match error {
            SessionError::Scene(SceneAppError::Load(error)) => Failure::validation(
                format!(
                    "cannot load the scene `{scene}`: {}",
                    scenes::errors(error.error_count())
                ),
                error.diagnostics,
            ),
            SessionError::Scene(SceneAppError::Engine(error)) => {
                scenes::engine_failure(scene, error)
            }
            SessionError::Scene(error @ SceneAppError::Build(_)) => Failure::internal(format!(
                "the app of the scene `{scene}` cannot be built: {error}"
            )),
            SessionError::Camera(error) => {
                crate::offscreen::shot_failure(ferro_app::render::ShotError::Camera(error))
            }
            SessionError::Prepare(message) => Failure::usage(message),
            SessionError::Output(error) => Failure::io(error.to_string()),
            error @ (SessionError::Recording(_)
            | SessionError::SaveRecording { .. }
            | SessionError::Stopped(_)
            | SessionError::LiveFolder { .. }) => Failure::internal(error.to_string()),
        }
    }

    /// The recording in the JSON output.
    #[derive(Debug, Serialize)]
    pub(super) struct RecordingLine {
        /// Where it was saved.
        pub(super) file: String,
        /// Its content path, when it is in the content folder (for `ferro sim --input`).
        pub(super) content_path: Option<String>,
        /// Ticks it holds.
        pub(super) ticks: u64,
        /// Why it stopped before the end of the session, if it did.
        pub(super) stopped: Option<String>,
    }

    /// Hot reload in the JSON output.
    #[derive(Debug, Serialize)]
    pub(super) struct ReloadLine {
        /// Files the renderer reloaded.
        pub(super) renderer: u64,
        /// UI screens read again.
        pub(super) ui: u64,
        /// World rebuilds.
        pub(super) world: u64,
        /// Reloads that failed.
        pub(super) failed: u64,
    }

    /// The live protocol in the JSON output (`--live`, ADR-0210).
    #[derive(Debug, Serialize)]
    pub(super) struct LiveLine {
        /// Where it listened.
        pub(super) address: String,
        /// Calls served.
        pub(super) calls: u64,
        /// Assignments applied by `state.set`.
        pub(super) edits: u64,
        /// Screenshots written, relative to the output folder.
        pub(super) screenshots: Vec<String>,
    }

    impl From<LiveSummary> for LiveLine {
        fn from(summary: LiveSummary) -> Self {
            Self {
                address: summary.address,
                calls: summary.calls,
                edits: summary.edits,
                screenshots: summary.screenshots,
            }
        }
    }

    /// The adapter in the JSON output.
    #[derive(Debug, Serialize)]
    pub(super) struct AdapterOut {
        /// Adapter name.
        pub(super) name: String,
        /// Graphics API.
        pub(super) backend: ferro_render::GpuBackend,
    }

    /// `data` of the JSON envelope of `ferro run` and `ferro record`.
    #[derive(Debug, Serialize)]
    pub(super) struct PlayOutput<'a> {
        pub(super) scene: &'a str,
        pub(super) seed: u64,
        pub(super) tick_rate: u32,
        pub(super) ticks: u64,
        pub(super) frames: u64,
        pub(super) skipped_frames: u64,
        pub(super) final_hash: Option<Hash64>,
        pub(super) duration_ms: f64,
        pub(super) out_dir: String,
        pub(super) files: &'a [String],
        pub(super) adapter: Option<AdapterOut>,
        pub(super) recording: Option<RecordingLine>,
        pub(super) reloads: ReloadLine,
        /// The files the game wrote in the output folder (ADR-0176): its session history.
        pub(super) game_files: Vec<String>,
        pub(super) live: Option<LiveLine>,
    }

    /// The live protocol of the session (`--live`, ADR-0210): the server, started before the
    /// session so that `live.json` exists before the window opens, and the evaluator of `ferro
    /// query` for `state.query`. A port that is taken is an `io` failure.
    fn live_options(
        project: &Project,
        scene: &AssetPath,
        args: &PlayArgs,
        out: &Path,
    ) -> Result<LiveOptions, Failure> {
        let server = LiveServer::start(
            args.port.unwrap_or(0),
            out,
            project.game.name,
            &scene.to_string(),
        )
        .map_err(|error| Failure::io(format!("cannot serve the live protocol: {error}")))?;
        Ok(LiveOptions {
            server,
            query: Some(Box::new(crate::commands::query::live_query)),
        })
    }

    /// Starts the session, plays it in a window and prints the summary.
    pub(super) fn play(
        command: &str,
        global: &GlobalArgs,
        project: &Project,
        mut options: SessionOptions,
        args: &PlayArgs,
        out: &Path,
    ) -> Result<Exit, Failure> {
        let root = project.content()?.clone();
        let scene = options.scene.clone();
        let recording_asked = options.record.is_some();
        if args.live {
            options.live = Some(live_options(project, &scene, args, out)?);
        }
        let session = Session::start(project.game, root.clone(), options)
            .map_err(|error| start_failure(&scene, error))?;
        let outcome = window::run(
            session,
            WindowOptions {
                title: format!("{}: {scene}", project.game.name),
                size: (args.size.width, args.size.height),
                fullscreen: args.fullscreen,
                adapter: AdapterRequest::from_env(),
            },
        );
        if let Some(error) = outcome.error {
            let finished = outcome
                .report
                .as_ref()
                .map(|report| report.recording.as_ref());
            return Err(window_failure(error, finished));
        }
        let report = outcome.report.map_err(|error| match error {
            SessionError::Output(_) | SessionError::SaveRecording { .. } => {
                Failure::io(error.to_string())
            }
            other => Failure::internal(other.to_string()),
        })?;
        let run = &report.run;
        let summary = PlayOutput {
            scene: &run.scene,
            seed: run.seed,
            tick_rate: run.tick_rate.hz(),
            ticks: run.completed_ticks,
            frames: report.frames,
            skipped_frames: report.skipped_frames,
            final_hash: run.final_hash,
            duration_ms: run.duration_ms,
            out_dir: out.display().to_string(),
            files: &run.files,
            adapter: outcome.adapter.map(|adapter| AdapterOut {
                name: adapter.name,
                backend: adapter.backend,
            }),
            recording: report
                .recording
                .as_ref()
                .map(|recording| recording_line(recording, &root)),
            reloads: ReloadLine {
                renderer: report.reloads.renderer,
                ui: report.reloads.ui,
                world: report.reloads.world,
                failed: report.reloads.failed,
            },
            game_files: report
                .game_files
                .iter()
                .map(|file| file.display().to_string())
                .collect(),
            live: report.live.clone().map(LiveLine::from),
        };
        if global.json {
            output::print_success(command, &summary)?;
        } else {
            output::print_text(&human_summary(&summary, recording_asked))?;
        }
        Ok(Exit::Ok)
    }

    /// The failure of a window that stopped early with `error`. `finished` is how the session
    /// ended after it (`Session::finish`): the recording saved, if any, or why the session
    /// could not finish, which the message adds and the log gets (`finish` logs nothing).
    pub(super) fn window_failure(
        error: WindowError,
        finished: Result<Option<&RecordingReport>, &SessionError>,
    ) -> Failure {
        let after = match finished {
            Ok(None) => "; the run files were written".to_owned(),
            Ok(Some(recording)) => format!(
                "; the run files were written and the recording was saved to `{}` ({} ticks)",
                recording.file.display(),
                recording.ticks
            ),
            Err(problem) => {
                tracing::error!("the session could not finish: {problem}");
                format!("; the session could not finish either: {problem}")
            }
        };
        match error {
            // The adapter message says what to install or set; only a failed finish is added.
            WindowError::Render(error) if error.is_no_adapter() => match finished {
                Ok(_) => Failure::gpu_unavailable(error.to_string()),
                Err(_) => Failure::gpu_unavailable(format!("{error}{after}")),
            },
            WindowError::Session(SessionError::Output(error)) => {
                Failure::io(format!("{error}{after}"))
            }
            other => Failure::internal(format!("{other}{after}")),
        }
    }

    /// The recording in the output, with its content path when it lies in the content folder.
    fn recording_line(recording: &RecordingReport, root: &ContentRoot) -> RecordingLine {
        let content_path = std::path::absolute(&recording.file)
            .ok()
            .zip(std::path::absolute(root.path()).ok())
            .and_then(|(file, root)| ContentRoot::new(root).asset_path_of(&file))
            .map(|path| path.to_string());
        RecordingLine {
            file: recording.file.display().to_string(),
            content_path,
            ticks: recording.ticks,
            stopped: recording.stopped.clone(),
        }
    }

    /// The text printed without `--json`; `recording_asked` says that the session was recorded
    /// (a recording without ticks is not saved).
    pub(super) fn human_summary(summary: &PlayOutput<'_>, recording_asked: bool) -> String {
        let adapter = summary
            .adapter
            .as_ref()
            .map_or_else(String::new, |adapter| {
                format!(" on {} ({:?})", adapter.name, adapter.backend)
            });
        let hash = summary
            .final_hash
            .map_or_else(|| "none".to_owned(), |hash| hash.to_string());
        let mut text = format!(
            "{}: {} ticks at {} Hz, seed {}, {} frames ({} skipped){adapter}\nfinal hash {hash}",
            summary.scene,
            summary.ticks,
            summary.tick_rate,
            summary.seed,
            summary.frames,
            summary.skipped_frames
        );
        if let Some(recording) = &summary.recording {
            text.push_str(&format!(
                "\nrecording: {} ({} ticks)",
                recording.file, recording.ticks
            ));
            if let Some(problem) = &recording.stopped {
                text.push_str(&format!("; it stopped early: {problem}"));
            }
            let input = recording.content_path.as_deref().unwrap_or(&recording.file);
            text.push_str(&format!(
                "\nreplay it with: ferro sim {} --input {input}",
                summary.scene
            ));
        } else if recording_asked {
            text.push_str("\nno recording saved: no tick was recorded");
        }
        let reloads = &summary.reloads;
        if reloads.renderer + reloads.ui + reloads.world + reloads.failed > 0 {
            text.push_str(&format!(
                "\nhot reload: {} renderer file(s), {} UI screen(s), {} world rebuild(s), {} \
                 failure(s)",
                reloads.renderer, reloads.ui, reloads.world, reloads.failed
            ));
        }
        if let Some(live) = &summary.live {
            text.push_str(&format!(
                "\nlive protocol on {}: {} call(s), {} edit(s), {} screenshot(s)",
                live.address,
                live.calls,
                live.edits,
                live.screenshots.len()
            ));
        }
        text.push_str(&format!(
            "\nrun files in {} ({})",
            summary.out_dir,
            summary.files.join(", ")
        ));
        for file in &summary.game_files {
            text.push_str(&format!("\nthe game wrote {file}"));
        }
        text
    }

    #[cfg(test)]
    mod tests {
        use std::path::PathBuf;

        use ferro_app::session::{RecordingReport, SessionError};
        use ferro_app::window::WindowError;

        use super::{
            LiveLine, PlayOutput, RecordingLine, ReloadLine, human_summary, window_failure,
        };

        #[test]
        fn a_window_failure_says_what_was_written() {
            let window = || WindowError::Window("no display".to_owned());
            let failure = window_failure(window(), Ok(None));
            assert_eq!(failure.kind, "internal");
            assert_eq!(
                failure.message,
                "cannot open the window: no display; the run files were written"
            );
            let recording = RecordingReport {
                file: PathBuf::from("rec.input.ron"),
                ticks: 12,
                stopped: None,
            };
            let failure = window_failure(window(), Ok(Some(&recording)));
            assert_eq!(
                failure.message,
                "cannot open the window: no display; the run files were written and the \
                 recording was saved to `rec.input.ron` (12 ticks)"
            );
            // A session that could not finish says so instead of claiming its files.
            let problem = SessionError::SaveRecording {
                file: PathBuf::from("rec.input.ron"),
                message: "disk full".to_owned(),
            };
            let failure = window_failure(window(), Err(&problem));
            assert_eq!(
                failure.message,
                "cannot open the window: no display; the session could not finish either: \
                 cannot save the recording `rec.input.ron`: disk full"
            );
            let failure = window_failure(WindowError::EventLoop("gone".to_owned()), Err(&problem));
            assert!(
                failure.message.starts_with(
                    "the window's event loop failed: gone; the session could not finish"
                ),
                "{}",
                failure.message
            );
        }

        #[test]
        fn the_summary_says_how_to_replay_the_recording() {
            let files = vec!["run.json".to_owned()];
            let mut summary = PlayOutput {
                scene: "scenes/range_a.ron",
                seed: 42,
                tick_rate: 128,
                ticks: 1280,
                frames: 2400,
                skipped_frames: 3,
                final_hash: None,
                duration_ms: 50.0,
                out_dir: "out".to_owned(),
                files: &files,
                adapter: None,
                recording: None,
                reloads: ReloadLine {
                    renderer: 0,
                    ui: 0,
                    world: 0,
                    failed: 0,
                },
                game_files: Vec::new(),
                live: None,
            };
            assert_eq!(
                human_summary(&summary, false),
                "scenes/range_a.ron: 1280 ticks at 128 Hz, seed 42, 2400 frames (3 skipped)\n\
                 final hash none\n\
                 run files in out (run.json)"
            );
            assert_eq!(
                human_summary(&summary, true),
                "scenes/range_a.ron: 1280 ticks at 128 Hz, seed 42, 2400 frames (3 skipped)\n\
                 final hash none\n\
                 no recording saved: no tick was recorded\n\
                 run files in out (run.json)"
            );
            summary.recording = Some(RecordingLine {
                file: "content/recordings/range_a-001.input.ron".to_owned(),
                content_path: Some("recordings/range_a-001.input.ron".to_owned()),
                ticks: 1280,
                stopped: None,
            });
            summary.reloads.world = 1;
            let text = human_summary(&summary, true);
            assert!(
                text.contains(
                    "\nreplay it with: ferro sim scenes/range_a.ron --input \
                     recordings/range_a-001.input.ron\n"
                ),
                "{text}"
            );
            assert!(text.contains("hot reload: 0 renderer file(s), 0 UI screen(s), 1 world"));
            summary.live = Some(LiveLine {
                address: "127.0.0.1:4000".to_owned(),
                calls: 12,
                edits: 2,
                screenshots: vec!["live/frame_10.png".to_owned()],
            });
            let text = human_summary(&summary, true);
            assert!(
                text.contains(
                    "\nlive protocol on 127.0.0.1:4000: 12 call(s), 2 edit(s), 1 screenshot(s)\n"
                ),
                "{text}"
            );
            summary.game_files = vec!["out/sessions/2026-11-29_12-00-00.json".to_owned()];
            assert!(
                human_summary(&summary, false)
                    .ends_with("\nthe game wrote out/sessions/2026-11-29_12-00-00.json"),
                "{}",
                human_summary(&summary, false)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;
    use ferro_app::session::{SessionOptions, SettingsOverrides, user_settings_file};
    use ferro_input::SensitivitySetting;

    use super::{WindowSize, session_options};
    use crate::cli::{Cli, Command};
    use crate::games::Project;

    /// The options `ferro <args>` would open its window with (the trainer's content); nothing
    /// is opened, read or written besides the game's content.
    fn options_of(args: &[&str]) -> SessionOptions {
        let mut cli = Cli::try_parse_from(args).expect("a valid command line");
        if cli.global.game.is_none() {
            cli.global.game = Some("angle_trainer".to_owned());
        }
        let project = Project::select(&cli.global).expect("the trainer");
        let options = match &cli.command {
            Some(Command::Run(run)) => {
                session_options(&project, &run.play, &run.out, run.record.clone())
            }
            Some(Command::Record(record)) => {
                let file = record.out.clone().expect("these tests name the recording");
                session_options(&project, &record.play, &record.run_out, Some(file))
            }
            other => panic!("not a window command: {other:?}"),
        };
        options.unwrap_or_else(|failure| panic!("{}", failure.message))
    }

    #[test]
    fn run_opens_the_start_menu_with_the_players_file_and_no_overrides() {
        let run = options_of(&["ferro", "run", "scenes/range_a.ron"]);
        assert_eq!(run.scene.to_string(), "scenes/range_a.ron");
        assert!(run.start_menu, "the game's start menu");
        assert_eq!(
            run.settings_file,
            user_settings_file("angle_trainer"),
            "the player's file in the user's folder (ADR-0177)"
        );
        assert_eq!(
            run.overrides,
            SettingsOverrides::default(),
            "nothing over the player's file"
        );
        assert_eq!(run.out_dir, Some(PathBuf::from("out")));
        assert!(run.record.is_none() && run.hot_reload);
        assert!(
            run.started_at.is_some(),
            "the game's files are named by date"
        );
    }

    #[test]
    fn the_command_line_overrides_only_what_it_names() {
        let run = options_of(&[
            "ferro",
            "run",
            "scenes/range_a.ron",
            "--no-start-menu",
            "--settings",
            "me.ron",
            "--no-vsync",
            "--fov",
            "90",
            "--sensitivity",
            "0.35",
            "--no-reload",
        ]);
        assert!(!run.start_menu);
        assert_eq!(run.settings_file, Some(PathBuf::from("me.ron")));
        assert_eq!(
            run.overrides,
            SettingsOverrides {
                sensitivity: Some(SensitivitySetting::Valorant(0.35)),
                fov: Some(90.0),
                vsync: Some(false),
                ..SettingsOverrides::default()
            },
            "--frame-cap and --volume left out: the player's file decides them"
        );
        assert!(!run.hot_reload);
        let capped = options_of(&[
            "ferro",
            "run",
            "scenes/range_a.ron",
            "--frame-cap",
            "240",
            "--volume",
            "40",
        ]);
        assert_eq!(
            (capped.overrides.frame_cap, capped.overrides.volume),
            (Some(240), Some(40.0))
        );
        assert_eq!(capped.overrides.vsync, None, "vsync stays the player's");
    }

    #[test]
    fn recorded_sessions_never_open_the_start_menu() {
        let run = options_of(&[
            "ferro",
            "run",
            "scenes/range_a.ron",
            "--record",
            "x.input.ron",
        ]);
        assert!(
            !run.start_menu,
            "a recording plays the scene of the command line"
        );
        assert_eq!(run.record, Some(PathBuf::from("x.input.ron")));
        let record = options_of(&[
            "ferro",
            "record",
            "scenes/range_a.ron",
            "--out",
            "a.input.ron",
            "--run-out",
            "runs",
        ]);
        assert!(!record.start_menu);
        assert_eq!(record.record, Some(PathBuf::from("a.input.ron")));
        assert_eq!(record.out_dir, Some(PathBuf::from("runs")));
        assert_eq!(record.settings_file, user_settings_file("angle_trainer"));
    }

    #[test]
    fn window_sizes_parse() {
        assert_eq!(
            "1920x1080".parse::<WindowSize>(),
            Ok(WindowSize {
                width: 1920,
                height: 1080
            })
        );
        assert_eq!(
            "640X480".parse::<WindowSize>().map(|size| size.to_string()),
            Ok("640x480".to_owned())
        );
        for wrong in ["1920", "0x10", "axb", "99999x10", ""] {
            assert!(wrong.parse::<WindowSize>().is_err(), "{wrong}");
        }
    }
}
