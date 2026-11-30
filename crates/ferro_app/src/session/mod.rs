//! A game session as the window plays it, without the window (ADR-0112).
//!
//! [`Session`] owns the app of a scene file (live input, the chosen audio output, `Extract` on),
//! the extract of ADR-0110, the run files of ADR-0014 ([`RunRecorder`]), the game clock and its
//! fixed step ([`Timeline`]), the pause menu and the settings ([`PlayerSettings`]), the
//! recording of the session, the notices on screen ([`Notices`]) and the hot reload decisions
//! (ADR-0098). It reads no clock and opens no window: the caller passes the time since its start
//! with every call, the player's inputs as [`SessionInput`] and the GPU as a [`RenderBackend`].
//! The window runner (`crate::window`, feature `window`) is a thin adapter around it; tests
//! drive it with a fake clock, fake events and a fake backend.
//!
//! A frame, in order:
//!
//! 1. [`Session::input`] for every event since the last frame (stamped with the clock);
//! 2. [`Session::poll_content`] (hot reload) and [`Session::advance`] (the ticks due);
//! 3. [`Session::extract`] (the scene to draw, with [`Session::request`]) and
//!    [`Session::overlay`] (HUD, notices and menus as one draw list);
//! 4. after presenting, [`Session::presented`] (`set_shown`, frame metrics) or
//!    [`Session::skipped`].
//!
//! [`Session::finish`] saves the recording and writes the run files.
//!
//! With [`SessionOptions::live`] the session also serves the live protocol (ADR-0210): the
//! calls queued by its server are executed at the end of [`Session::advance`], after the ticks
//! due and before the frame is drawn (between two ticks), and the screenshots they ask for are
//! taken by [`Session::capture_live`] after the frame.

mod live;
mod notice;
mod pace;
mod screens;
mod settings;
mod timeline;
mod values;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ferro_audio::{AudioEngine, Bus};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_ecs::{Entity, World};
use ferro_input::{
    ActiveRecorder, ActiveSource, ButtonInput, InputSetupError, Key, LookSettings, MouseButton,
    RawEvent, RawInput,
};
use ferro_render::{FrameMetrics, RenderSettings};
use ferro_scene::{Attachment, Camera, Dependency};
use ferro_ui::{DrawList, MenuAction, MenuEvent, MenuInput, MenuStack, Screen, ScreenSize, Values};
use thiserror::Error;

pub use self::live::{FrameView, LiveSummary};
pub use self::notice::{MAX_LINES, Notice, Notices};
pub use self::pace::{FrameLimiter, FrameStats, IDLE_FRAME_WAIT};
pub use self::screens::{
    NOTICE_SCREEN, PAUSE, ScreenProblem, ScreenSource, Screens, menu_input, screen_path,
};
pub use self::settings::{
    FOV, FRAME_CAP, KEYS, PlayerSettings, SENSITIVITY, SettingChange, VOLUME, VSYNC,
};
pub use self::timeline::{FrameTicks, Timeline};
pub use self::values::{SessionValues, world_value};
use crate::app::App;
use crate::engine::{AudioOutput, EngineInput, EngineOptions};
use crate::game::{Game, SceneAppError};
use crate::headless::{RunIssue, RunOptions, RunReport};
use crate::live::LiveOptions;
use crate::output::{FrameLine, OutputError, nanos};
use crate::recorder::RunRecorder;
use crate::render::{
    CameraChoice, ExtractError, FrameRequest, Look, RenderBackend, RenderExtract, RenderFrame,
    select_camera,
};
use crate::watch::{ContentWatcher, ReloadPlan, WatchError};

/// Changes the world after it is built or rebuilt (`--set`); the error says why it cannot.
pub type Prepare = Box<dyn FnMut(&mut World) -> Result<(), String>>;

/// The field of view shown for a camera without a `Camera` component (the default camera).
const DEFAULT_FOV: f32 = 70.0;

/// Ancestors followed at most when deciding whether a camera is attached to the player.
const MAX_ATTACHMENT_DEPTH: usize = 64;

/// What a session plays and records.
pub struct SessionOptions {
    /// The scene file.
    pub scene: AssetPath,
    /// Seed of the world RNG instead of the scene's.
    pub seed: Option<u64>,
    /// The camera the frames are seen from.
    pub camera: CameraChoice,
    /// The player's settings at the start.
    pub settings: PlayerSettings,
    /// Where the sounds go.
    pub audio: AudioOutput,
    /// Records the session's input into this file (saved by [`Session::finish`] if it holds a
    /// tick); a recorded session never rebuilds its world.
    pub record: Option<PathBuf>,
    /// Folder of the run files (ADR-0014); `None` writes none.
    pub out_dir: Option<PathBuf>,
    /// Also hash the state every K ticks in `hashes.jsonl`.
    pub hash_every: Option<NonZeroU64>,
    /// The command line, for `run.json` (first element `ferro`).
    pub command: Vec<String>,
    /// Quit after this many ticks.
    pub ticks: Option<u64>,
    /// Quit after this many presented frames.
    pub frames: Option<u64>,
    /// Watch the content folder and reload what changes.
    pub hot_reload: bool,
    /// Changes the world after every build (`--set`).
    pub prepare: Option<Prepare>,
    /// Serves the live protocol (ADR-0210) with this server, started by the caller in
    /// `out_dir` (when the session writes run files).
    pub live: Option<LiveOptions>,
}

impl SessionOptions {
    /// Plays `scene` with the defaults: its seed and default camera, default settings, the null
    /// audio backend, no recording, no run files, no limits, no hot reload, no live protocol.
    pub fn new(scene: AssetPath) -> Self {
        Self {
            scene,
            seed: None,
            camera: CameraChoice::Default,
            settings: PlayerSettings::default(),
            audio: AudioOutput::Null,
            record: None,
            out_dir: None,
            hash_every: None,
            command: vec!["ferro".to_owned(), "run".to_owned()],
            ticks: None,
            frames: None,
            hot_reload: false,
            prepare: None,
            live: None,
        }
    }
}

impl fmt::Debug for SessionOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionOptions")
            .field("scene", &self.scene)
            .field("seed", &self.seed)
            .field("camera", &self.camera)
            .field("settings", &self.settings)
            .field("audio", &self.audio)
            .field("record", &self.record)
            .field("out_dir", &self.out_dir)
            .field("ticks", &self.ticks)
            .field("frames", &self.frames)
            .field("hot_reload", &self.hot_reload)
            .field("live", &self.live)
            .finish_non_exhaustive()
    }
}

/// Why a session cannot start or go on.
#[derive(Debug, Error)]
pub enum SessionError {
    /// The scene, the game's content or the app setup have problems.
    #[error(transparent)]
    Scene(SceneAppError),
    /// The scene has no camera to draw from (or not the one asked for).
    #[error(transparent)]
    Camera(ExtractError),
    /// The changes of `--set` cannot be applied.
    #[error("{0}")]
    Prepare(String),
    /// A run file cannot be written.
    #[error(transparent)]
    Output(#[from] OutputError),
    /// The recording cannot start or end.
    #[error("cannot record the session: {0}")]
    Recording(InputSetupError),
    /// The recording cannot be saved.
    #[error("cannot save the recording `{}`: {message}", file.display())]
    SaveRecording {
        /// The file.
        file: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// A system panicked or the state could not be serialized: the simulation stopped.
    #[error("the simulation stopped{}: {}", stop_place(.0), .0.message)]
    Stopped(RunIssue),
    /// The live server writes `live.json` and the screenshots in another folder than the run
    /// files, so `run.json` would list files that are not next to it.
    #[error(
        "the live server writes in `{}`, but the run files go to `{}`: start it in the output \
         folder of the session",
        server.display(),
        out_dir.display()
    )]
    LiveFolder {
        /// The folder of the live server (`live.json`, `live/`).
        server: PathBuf,
        /// The output folder of the session.
        out_dir: PathBuf,
    },
}

/// ` at tick 4 in system `fire``.
fn stop_place(issue: &RunIssue) -> String {
    let tick = issue
        .tick
        .map_or_else(String::new, |tick| format!(" at tick {}", tick.0));
    let system = issue
        .system
        .as_deref()
        .map_or_else(String::new, |system| format!(" in system `{system}`"));
    format!("{tick}{system}")
}

impl SessionError {
    /// The problems as diagnostics (scene loading and content problems).
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::Scene(error) => error.diagnostics(),
            other => vec![Diagnostic::error(other.to_string())],
        }
    }
}

/// An input of the player, from the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SessionInput {
    /// A raw input of the player's devices (`ferro_input::window`): keys, mouse buttons, wheel,
    /// raw mouse motion. Esc is the runner's: it opens the pause menu and never reaches the
    /// game.
    Raw(RawInput),
    /// The cursor moved to `(x, y)`, in physical pixels of the window (menus).
    Pointer {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
    },
    /// The window gained (`true`) or lost (`false`) the focus; losing it pauses.
    Focus(bool),
    /// The player closed the window.
    Close,
}

/// What [`Session::advance`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Advance {
    /// Ticks run.
    pub ticks: u32,
    /// Whole ticks of time dropped by the catch-up limit.
    pub dropped: u64,
    /// Interpolation factor of the frame.
    pub alpha: f32,
    /// Real time of the ticks.
    pub update: Duration,
}

/// Real times of the parts of a frame measured by the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameTimings {
    /// The extract.
    pub extract: Duration,
    /// Rendering, the UI overlay and presenting.
    pub render: Duration,
}

/// What hot reload did during a session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReloadCounts {
    /// Files the renderer reloaded.
    pub renderer: u64,
    /// UI screens read again.
    pub ui: u64,
    /// World rebuilds.
    pub world: u64,
    /// Files or rebuilds that failed (the last good version stayed).
    pub failed: u64,
}

/// The recording of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingReport {
    /// Where it was saved.
    pub file: PathBuf,
    /// Ticks it holds.
    pub ticks: u64,
    /// Why it stopped before the end of the session, if it did (it holds the ticks before).
    pub stopped: Option<String>,
}

/// The end of a session.
#[derive(Debug, Clone)]
pub struct SessionReport {
    /// The run of the last world (`run.json`).
    pub run: RunReport,
    /// Frames presented.
    pub frames: u64,
    /// Frames the window could not present (occluded, minimized).
    pub skipped_frames: u64,
    /// The recording saved, if the session was recorded and recorded at least one tick.
    pub recording: Option<RecordingReport>,
    /// What hot reload did.
    pub reloads: ReloadCounts,
    /// What the live protocol did, if the session served it (ADR-0210).
    pub live: Option<LiveSummary>,
}

/// What running one tick of a session did.
enum TickOutcome {
    /// The tick ran and was recorded.
    Ran,
    /// The `--ticks` limit was reached: no tick ran.
    Limit,
    /// The run is over (a system panicked, the state could not be serialized): the issue that
    /// stopped it, if any.
    Stopped(Option<RunIssue>),
}

/// A game session (ADR-0112); see the module documentation.
pub struct Session {
    game: Game,
    root: ContentRoot,
    scene: AssetPath,
    seed: Option<u64>,
    camera: CameraChoice,
    audio: AudioOutput,
    record: Option<PathBuf>,
    run: RunOptions,
    tick_limit: Option<u64>,
    frame_limit: Option<u64>,
    prepare: Option<Prepare>,
    app: App,
    /// What the scene read, for the reload plan (ADR-0098).
    dependencies: BTreeMap<AssetPath, Dependency>,
    /// The last rebuild failed: every change retries it.
    failed_load: bool,
    /// `None` only while the world is being rebuilt.
    recorder: Option<RunRecorder>,
    extract: RenderExtract,
    /// The look of the last extracted frame (the scene's style, ADR-0113).
    look: Look,
    /// The interpolation factor of the last extracted frame, for `set_shown` after it is
    /// presented (ADR-0050, ADR-0120).
    drawn_alpha: Option<f32>,
    timeline: Timeline,
    settings: PlayerSettings,
    vsync_changed: bool,
    menus: MenuStack,
    screens: Screens,
    notices: Notices,
    pointer: Option<(f32, f32)>,
    screen_size: ScreenSize,
    focused: bool,
    quit: bool,
    stats: FrameStats,
    frame_start: Option<Duration>,
    frame_time: Duration,
    last: Advance,
    frames: u64,
    skipped: u64,
    reloads: ReloadCounts,
    watcher: Option<ContentWatcher>,
    /// Messages logged once (extract issues, missing values, unhandled actions).
    logged: BTreeSet<String>,
    /// The live protocol, if served (ADR-0210).
    live: Option<live::LiveLink>,
    /// Why a live `step` stopped the session: [`Session::advance`] returns it.
    failure: Option<SessionError>,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("game", &self.game.name)
            .field("scene", &self.scene)
            .field("tick", &self.app.current_tick())
            .field("paused", &self.is_paused())
            .field("frames", &self.frames)
            .field("notices", &self.notices.keys())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Builds the app of `options.scene` (the game's content under `root`), checks that it has
    /// a camera to draw from, starts the recording and the run files and loads the UI screens.
    pub fn start(
        game: Game,
        root: ContentRoot,
        mut options: SessionOptions,
    ) -> Result<Self, SessionError> {
        let mut prepare = options.prepare.take();
        if let (Some(live), Some(out_dir)) = (&options.live, &options.out_dir)
            && !same_folder(live.server.folder(), out_dir)
        {
            return Err(SessionError::LiveFolder {
                server: live.server.folder().to_path_buf(),
                out_dir: out_dir.clone(),
            });
        }
        let live = options.live.take().map(live::LiveLink::new);
        let (mut app, dependencies) = build(
            &game,
            &root,
            &options.scene,
            options.seed,
            &options.settings,
            options.audio,
            prepare.as_mut(),
        )?;
        select_camera(app.world(), &options.camera).map_err(SessionError::Camera)?;
        if options.record.is_some() {
            ferro_input::start_recording(app.world_mut()).map_err(SessionError::Recording)?;
        }
        let run = RunOptions {
            ticks: 0,
            hash_every: options.hash_every,
            out_dir: options.out_dir.clone(),
            command: options.command.clone(),
            scene: options.scene.to_string(),
        };
        let recorder = recorder(&app, &run)?;
        let timeline = Timeline::new(app.fixed_step());
        let (screens, problems) = Screens::load(&root);
        let mut notices = Notices::default();
        for problem in problems {
            screen_notice(&mut notices, &problem);
        }
        let watcher = if options.hot_reload {
            match ContentWatcher::new(&root, ContentWatcher::DEFAULT_DEBOUNCE) {
                Ok(watcher) => Some(watcher),
                Err(error) => {
                    watch_notice(&mut notices, &error);
                    None
                }
            }
        } else {
            None
        };
        Ok(Self {
            extract: RenderExtract::new(root.clone()),
            look: Look::default(),
            drawn_alpha: None,
            game,
            root,
            scene: options.scene,
            seed: options.seed,
            camera: options.camera,
            audio: options.audio,
            record: options.record,
            run,
            tick_limit: options.ticks,
            frame_limit: options.frames,
            prepare,
            app,
            dependencies,
            failed_load: false,
            recorder: Some(recorder),
            timeline,
            settings: options.settings,
            vsync_changed: false,
            menus: MenuStack::new(),
            screens,
            notices,
            pointer: None,
            screen_size: ScreenSize::new(1, 1),
            focused: true,
            quit: false,
            stats: FrameStats::default(),
            frame_start: None,
            frame_time: Duration::ZERO,
            last: Advance::default(),
            frames: 0,
            skipped: 0,
            reloads: ReloadCounts::default(),
            watcher,
            logged: BTreeSet::new(),
            live,
            failure: None,
        })
    }

    /// The app (its world is the state shown).
    pub fn app(&self) -> &App {
        &self.app
    }

    /// The world.
    pub fn world(&self) -> &World {
        self.app.world()
    }

    /// The game.
    pub fn game(&self) -> &Game {
        &self.game
    }

    /// The scene played.
    pub fn scene(&self) -> &AssetPath {
        &self.scene
    }

    /// The player's settings now.
    pub fn settings(&self) -> &PlayerSettings {
        &self.settings
    }

    /// The problems on screen.
    pub fn notices(&self) -> &Notices {
        &self.notices
    }

    /// The menu screens open (empty while playing).
    pub fn menus(&self) -> &MenuStack {
        &self.menus
    }

    /// Whether the pause menu is open (no tick runs).
    pub fn is_paused(&self) -> bool {
        self.menus.is_open()
    }

    /// Whether the session is over (quit from the menu, the window closed, a limit reached or
    /// the simulation stopped).
    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// Ends the session at the end of this frame.
    pub fn quit(&mut self) {
        self.quit = true;
    }

    /// Whether the cursor should be captured: while playing with the window focused.
    pub fn wants_cursor_grab(&self) -> bool {
        !self.quit && !self.is_paused() && self.focused
    }

    /// The frame cap of the settings.
    pub fn frame_limiter(&self) -> FrameLimiter {
        FrameLimiter::new(self.settings.frame_cap)
    }

    /// The clock time at which the last frame started, for the frame cap.
    pub fn last_frame_start(&self) -> Option<Duration> {
        self.frame_start
    }

    /// The new vsync setting, once, after the settings menu changed it.
    pub fn take_vsync_change(&mut self) -> Option<bool> {
        std::mem::take(&mut self.vsync_changed).then_some(self.settings.vsync)
    }

    /// Frames presented so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The render settings of the frames: the defaults with the look of the last extracted
    /// frame, the scene's style file (ADR-0105, ADR-0113), which hot reload keeps current, and
    /// the style values set through the live protocol on top (ADR-0210).
    pub fn render_settings(&self) -> RenderSettings {
        self.live_render_settings()
            .unwrap_or_else(|| self.look.settings(RenderSettings::default()))
    }

    /// Handles one input of the player at the clock time `now`.
    pub fn input(&mut self, now: Duration, input: SessionInput) {
        match input {
            SessionInput::Close => self.quit = true,
            SessionInput::Focus(focused) => {
                self.focused = focused;
                if !focused {
                    self.pause(now);
                }
            }
            SessionInput::Pointer { x, y } => {
                self.pointer = Some((x, y));
                if self.is_paused() {
                    self.menu_input(now, MenuInput::PointerMove { x, y });
                }
            }
            SessionInput::Raw(raw) if self.is_paused() => self.menu_raw(now, raw),
            SessionInput::Raw(raw) => self.play_raw(now, raw),
        }
    }

    /// A raw input while playing: Esc and a focus loss pause, the rest goes to the game.
    fn play_raw(&mut self, now: Duration, raw: RawInput) {
        match raw {
            RawInput::Pressed(ButtonInput::Key(Key::Escape)) | RawInput::FocusLost => {
                self.pause(now);
            }
            RawInput::Released(ButtonInput::Key(Key::Escape)) => {}
            other => self.timeline.push(now, other),
        }
    }

    /// A raw input while a menu is open: keys and the left button navigate.
    fn menu_raw(&mut self, now: Duration, raw: RawInput) {
        match raw {
            RawInput::Pressed(ButtonInput::Key(key)) => {
                if let Some(input) = menu_input(key) {
                    self.menu_input(now, input);
                }
            }
            RawInput::Pressed(ButtonInput::Mouse(MouseButton::Left)) => {
                if let Some((x, y)) = self.pointer {
                    self.menu_input(now, MenuInput::PointerPress { x, y });
                }
            }
            _ => {}
        }
    }

    /// Opens the pause menu: no ticks until it closes, and the game sees a focus loss, which
    /// releases every key and button it holds.
    fn pause(&mut self, now: Duration) {
        if self.is_paused() || self.quit {
            return;
        }
        self.timeline.push(now, RawInput::FocusLost);
        self.timeline.pause(now);
        self.menus.open(PAUSE);
        if let Err(problem) = self.screens.menu(PAUSE) {
            screen_notice(&mut self.notices, &problem);
        }
        tracing::info!(tick = self.app.current_tick().0, "paused");
    }

    /// Closes every menu and plays on.
    fn resume(&mut self, now: Duration) {
        self.menus.close_all();
        self.timeline.resume(now);
        tracing::info!(tick = self.app.current_tick().0, "resumed");
    }

    /// Applies a menu input to the screen on top.
    fn menu_input(&mut self, now: Duration, input: MenuInput) {
        let Some(name) = self.menus.current().map(str::to_owned) else {
            return;
        };
        let runner = self.runner_values();
        let event = {
            let values = SessionValues {
                world: self.app.world(),
                runner: &runner,
            };
            // A screen without menu rows, or one that does not load, can still be left.
            let leave = (input == MenuInput::Back).then_some(MenuEvent::Back);
            match self.screens.menu(&name) {
                Ok(screen) => match (screen.menu.as_ref(), self.menus.state_mut()) {
                    (Some(menu), Some(state)) => {
                        state.handle(menu, input, &values, self.screen_size)
                    }
                    _ => leave,
                },
                Err(problem) => {
                    screen_notice(&mut self.notices, &problem);
                    leave
                }
            }
        };
        if let Some(event) = event {
            self.menu_event(now, event);
        }
    }

    /// What a menu event does.
    fn menu_event(&mut self, now: Duration, event: MenuEvent) {
        match self.menus.apply(event) {
            None => {
                if !self.menus.is_open() {
                    self.resume(now);
                } else if let Some(name) = self.menus.current().map(str::to_owned)
                    && let Err(problem) = self.screens.menu(&name)
                {
                    screen_notice(&mut self.notices, &problem);
                    self.menus.back();
                }
            }
            Some(MenuEvent::Changed { key, value }) => self.change_setting(&key, &value),
            Some(
                MenuEvent::Back
                | MenuEvent::Action(MenuAction::Resume | MenuAction::Play | MenuAction::Back),
            ) => self.resume(now),
            Some(MenuEvent::Action(MenuAction::Quit)) => {
                tracing::info!("quit from the menu");
                self.quit = true;
            }
            Some(MenuEvent::Action(MenuAction::Custom(name))) => {
                self.log_once(format!(
                    "the menu action `Custom(\"{name}\")` is not handled by the runner"
                ));
            }
            Some(MenuEvent::Action(MenuAction::Open(name))) => {
                self.log_once(format!("the menu screen `{name}` could not be opened"));
            }
        }
    }

    /// Applies a setting changed in the menu.
    fn change_setting(&mut self, key: &str, value: &ferro_ui::Value) {
        match self.settings.apply(key, value) {
            Ok(change) => {
                self.notices.clear("settings");
                tracing::info!(setting = key, value = %value, "setting changed");
                self.setting_changed(change);
            }
            Err(message) => {
                self.notices.set(
                    "settings",
                    Notice {
                        title: message,
                        lines: Vec::new(),
                    },
                );
            }
        }
    }

    /// The side effects of a setting the player's settings already hold (menu or live
    /// protocol): the world's look settings, the master volume, a new surface for vsync.
    fn setting_changed(&mut self, change: SettingChange) {
        match change {
            SettingChange::Sensitivity => {
                let world = self.app.world_mut();
                let current = world
                    .get_resource::<LookSettings>()
                    .map(|look| *look)
                    .unwrap_or_default();
                world.insert_resource(LookSettings {
                    sensitivity: self.settings.sensitivity,
                    ..current
                });
            }
            SettingChange::Volume => set_volume(self.app.world_mut(), &self.settings),
            SettingChange::Vsync => self.vsync_changed = true,
            SettingChange::Fov | SettingChange::FrameCap => {}
        }
    }

    /// Starts a frame at the clock time `now`: runs the ticks due (each after the events of its
    /// interval and after the extract keeps the poses, ADR-0110), gives the open tick its
    /// events, then serves the calls of the live protocol (between two ticks, before the frame
    /// is drawn, ADR-0210). Nothing runs while paused.
    ///
    /// # Errors
    ///
    /// [`SessionError::Stopped`] if a system panicked, in a tick of the frame or of a live
    /// `step` (the session then quits; its files are written by [`Session::finish`]),
    /// [`SessionError::Output`] if a run file cannot be written.
    pub fn advance(&mut self, now: Duration) -> Result<Advance, SessionError> {
        self.frame_time = self
            .frame_start
            .map_or(Duration::ZERO, |start| now.saturating_sub(start));
        self.frame_start = Some(now);
        let started = Instant::now();
        let frame = self.timeline.frame(now);
        let mut ran = 0;
        let mut stopped = None;
        for events in frame.ticks {
            match self.run_tick(events)? {
                TickOutcome::Ran => ran += 1,
                TickOutcome::Limit => break,
                TickOutcome::Stopped(issue) => {
                    stopped = issue;
                    break;
                }
            }
        }
        push_live(self.app.world_mut(), frame.open);
        self.watch_recording();
        self.last = Advance {
            ticks: ran,
            dropped: frame.dropped,
            alpha: frame.alpha,
            update: started.elapsed(),
        };
        if let Some(issue) = stopped {
            self.quit = true;
            return Err(SessionError::Stopped(issue));
        }
        // After the ticks due: a pause answers the tick where the game stops, and reads see
        // the state this frame draws.
        self.serve_live(now);
        if self
            .tick_limit
            .is_some_and(|limit| self.completed_ticks() >= limit)
        {
            self.quit = true;
        }
        if let Some(failure) = self.failure.take() {
            self.quit = true;
            return Err(failure);
        }
        Ok(self.last)
    }

    /// Runs one tick with `events` pushed into the live input first and the poses kept for the
    /// extract, through the recorder (the ticks of [`Session::advance`] and of the live `step`),
    /// unless the `--ticks` limit was reached.
    fn run_tick(&mut self, events: Vec<RawEvent>) -> Result<TickOutcome, OutputError> {
        if self
            .tick_limit
            .is_some_and(|limit| self.completed_ticks() >= limit)
        {
            return Ok(TickOutcome::Limit);
        }
        push_live(self.app.world_mut(), events);
        self.extract.begin_tick(self.app.world());
        let Some(recorder) = self.recorder.as_mut() else {
            return Ok(TickOutcome::Stopped(None));
        };
        Ok(match recorder.step(&mut self.app)? {
            Some(_) => TickOutcome::Ran,
            None => TickOutcome::Stopped(recorder.failure().cloned()),
        })
    }

    /// Ticks run in the current world.
    fn completed_ticks(&self) -> u64 {
        self.recorder
            .as_ref()
            .map_or(0, RunRecorder::completed_ticks)
    }

    /// Shows, once, that the recorder stopped (the ticks before the problem will be saved, if
    /// there are any).
    fn watch_recording(&mut self) {
        if self.record.is_none() || self.notices.contains("recording") {
            return;
        }
        let stopped = self
            .app
            .world()
            .get_resource::<ActiveRecorder>()
            .and_then(|recorder| {
                let problem = recorder.problem()?.to_string();
                Some((problem, recorder.recording().ticks))
            });
        if let Some((problem, ticks)) = stopped {
            let title = if ticks == 0 {
                "the recording stopped before its first tick: nothing will be saved"
            } else {
                "the recording stopped: the ticks before the problem will be saved"
            };
            self.notices.set(
                "recording",
                Notice {
                    title: title.to_owned(),
                    lines: vec![problem],
                },
            );
        }
    }

    /// What the next frame draws: the camera, the interpolation factor, the player's view
    /// between ticks when the camera is the player's (or attached to the player), and the field
    /// of view of the settings (ADR-0110, ADR-0112).
    pub fn request(&self) -> FrameRequest {
        let world = self.app.world();
        let rotation = select_camera(world, &self.camera)
            .ok()
            .and_then(|camera| player_view(world, camera));
        FrameRequest {
            camera: self.camera.clone(),
            alpha: self.timeline.alpha(),
            rotation,
            fov_y_degrees: self.settings.fov,
        }
    }

    /// The scene of the next frame ([`Session::request`]), uploading what it needs to `gpu`;
    /// its look becomes the one of [`Session::render_settings`] and its `alpha` the one
    /// [`Session::presented`] declares as shown. Problems of single entities are logged once and
    /// shown on screen while they last; without a camera nothing can be drawn (the error is
    /// shown too).
    pub fn extract(&mut self, gpu: &mut dyn RenderBackend) -> Result<RenderFrame, ExtractError> {
        let request = self.request();
        self.drawn_alpha = Some(request.alpha);
        match self.extract.extract(self.app.world(), gpu, &request) {
            Ok(frame) => {
                self.notices.clear("camera");
                self.report_issues(&frame);
                self.look = frame.look.clone();
                Ok(frame)
            }
            Err(error) => {
                self.notices.set(
                    "camera",
                    Notice {
                        title: format!("nothing to draw: {error}"),
                        lines: Vec::new(),
                    },
                );
                Err(error)
            }
        }
    }

    /// Logs every issue of `frame` once and shows its errors.
    fn report_issues(&mut self, frame: &RenderFrame) {
        for issue in &frame.issues {
            let text = issue.to_string();
            if self.logged.insert(text.clone()) {
                if issue.is_error() {
                    tracing::error!("{text}");
                } else {
                    tracing::warn!("{text}");
                }
                for diagnostic in &issue.diagnostics {
                    tracing::warn!("  {diagnostic}");
                }
            }
        }
        let errors: Vec<_> = frame.errors().collect();
        if errors.is_empty() {
            self.notices.clear("extract");
            return;
        }
        let lines = errors
            .iter()
            .flat_map(|issue| issue.to_diagnostics())
            .map(|diagnostic| diagnostic.to_string())
            .collect();
        let count = errors.len();
        self.notices.set(
            "extract",
            Notice {
                title: format!(
                    "{count} problem{} in the scene: what they affect is not drawn",
                    if count == 1 { "" } else { "s" }
                ),
                lines,
            },
        );
    }

    /// The HUD, the notices and the open menu laid out for a target of `size` as one draw list
    /// (drawn over the frame by one `UiRenderer::render`). Values without a key are logged
    /// once.
    pub fn overlay(&mut self, size: ScreenSize) -> DrawList {
        self.screen_size = size;
        let runner = self.runner_values();
        let values = SessionValues {
            world: self.app.world(),
            runner: &runner,
        };
        let empty = Screen::default();
        let mut draw = ferro_ui::layout(self.screens.hud().unwrap_or(&empty), size, &values, None);
        if !self.notices.is_empty() {
            let notice = ferro_ui::layout(self.screens.notice(), size, &values, None);
            // Same size, so the lists always append.
            let _ = draw.append(notice);
        }
        if let Some(name) = self.menus.current()
            && let Ok(screen) = self.screens.menu(name)
        {
            let menu = ferro_ui::layout(screen, size, &values, self.menus.state());
            let _ = draw.append(menu);
        }
        let mut unseen = Vec::new();
        for key in draw.missing_values.iter().chain(&draw.wrong_type_values) {
            if !self.logged.contains(key) {
                unseen.push(key.clone());
            }
        }
        for key in unseen {
            tracing::warn!(key = %key, "the UI binds a key without a value; it shows `--`");
            self.logged.insert(key);
        }
        draw
    }

    /// The field of view of the camera the frames are seen from, without the setting.
    fn camera_fov(&self) -> f32 {
        let world = self.app.world();
        select_camera(world, &self.camera)
            .ok()
            .and_then(|camera| {
                world
                    .get::<Camera>(camera)
                    .map(|camera| camera.fov_y_degrees)
            })
            .unwrap_or(DEFAULT_FOV)
    }

    /// The runner's values of the UI keys.
    fn runner_values(&self) -> Values {
        let camera_fov = self.camera_fov();
        let mut values = Values::new();
        for key in KEYS {
            if let Some(value) = self.settings.value(key, camera_fov) {
                values.set(key, value);
            }
        }
        values
            .set("frame.fps", self.stats.fps())
            .set("frame.ms", self.stats.last_ms())
            .set("run.tick", self.app.current_tick().0 as f64)
            .set("run.paused", self.is_paused())
            .set("run.recording", self.is_recording())
            .set("game.title", self.game.name)
            .set("notice.visible", !self.notices.is_empty())
            .set("notice.text", self.notices.text());
        values
    }

    /// Whether the session's input is being recorded right now.
    pub fn is_recording(&self) -> bool {
        self.record.is_some()
            && self
                .app
                .world()
                .get_resource::<ActiveRecorder>()
                .is_some_and(|recorder| recorder.problem().is_none())
    }

    /// Call after a frame was presented at the end of the frame that started at the clock time
    /// of [`Session::advance`]: the live input learns what was on screen (`set_shown` with the
    /// tick and the `alpha` of the frame extracted, ADR-0050, so that shots test what was
    /// drawn, ADR-0120) and `metrics.jsonl` gets the frame's line.
    ///
    /// # Errors
    ///
    /// If `metrics.jsonl` cannot be written.
    pub fn presented(
        &mut self,
        timings: FrameTimings,
        metrics: Option<&FrameMetrics>,
    ) -> Result<(), SessionError> {
        let tick = self.app.current_tick();
        let alpha = self
            .drawn_alpha
            .take()
            .unwrap_or_else(|| self.timeline.alpha());
        if let Some(mut source) = self.app.world_mut().get_resource_mut::<ActiveSource>()
            && let Some(live) = source.live_mut()
        {
            live.set_shown(tick, alpha);
        }
        if let Some(start) = self.frame_start {
            self.stats.push(start);
        }
        let line = FrameLine {
            frame: self.frames,
            tick,
            ticks: self.last.ticks,
            dropped: self.last.dropped,
            alpha,
            frame_ns: nanos(self.frame_time),
            update_ns: nanos(self.last.update),
            extract_ns: nanos(timings.extract),
            render_ns: nanos(timings.render),
            draw_calls: metrics.map_or(0, |metrics| metrics.draw_calls),
            instances: metrics.map_or(0, |metrics| metrics.instances),
            triangles: metrics.map_or(0, |metrics| metrics.triangles),
        };
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.frame(&line)?;
        }
        self.frames += 1;
        if self.frame_limit.is_some_and(|limit| self.frames >= limit) {
            self.quit = true;
        }
        Ok(())
    }

    /// Call when the window could not present the frame (occluded, minimized).
    pub fn skipped(&mut self) {
        self.drawn_alpha = None;
        self.skipped += 1;
    }

    /// Hot reload: the files changed in the content folder since the last frame, if the session
    /// watches it, applied with [`Session::apply_changes`] at the clock time `now`.
    pub fn poll_content(&mut self, now: Duration, gpu: &mut dyn RenderBackend) {
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };
        match watcher.poll() {
            Ok(changes) if changes.is_empty() => {}
            Ok(changes) => self.apply_changes(now, &changes, gpu),
            Err(error) => {
                watch_notice(&mut self.notices, &error);
                self.watcher = None;
            }
        }
    }

    /// Applies the files changed in the content folder (ADR-0098, ADR-0112): materials,
    /// textures and meshes reloaded by the renderer and UI screens read again (a file that does
    /// not load keeps its last good version and is shown with its diagnostics); a changed scene
    /// or prefab rebuilds the world at tick 0 with the run files, unless the session is
    /// recorded: then the world is never rebuilt, not even after its recorder stopped, because
    /// the recording lives in the world and describes the world played.
    pub fn apply_changes(
        &mut self,
        now: Duration,
        changes: &[AssetPath],
        gpu: &mut dyn RenderBackend,
    ) {
        tracing::info!(
            files = %changes.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "),
            "content changed"
        );
        let plan = if self.failed_load {
            ReloadPlan::after_failed_load(changes)
        } else {
            ReloadPlan::new(changes, &self.dependencies)
        };
        for (path, outcome) in self.screens.reload(changes) {
            let key = format!("ui:{path}");
            match outcome {
                Ok(()) => {
                    self.notices.clear(&key);
                    self.reloads.ui += 1;
                }
                Err(problem) => {
                    self.reloads.failed += 1;
                    self.notices.set(
                        key,
                        Notice {
                            title: format!(
                                "{} no longer loads; the last good version stays",
                                problem.file
                            ),
                            lines: diagnostic_lines(&problem.diagnostics),
                        },
                    );
                }
            }
        }
        let renderer: Vec<AssetPath> = if self.failed_load {
            changes.to_vec()
        } else {
            plan.renderer.iter().chain(&plan.unused).cloned().collect()
        };
        if !renderer.is_empty() {
            let report = self.extract.reload(&renderer, gpu);
            for file in &report.reloaded {
                self.notices.clear(&format!("reload:{file}"));
            }
            self.reloads.renderer += report.reloaded.len() as u64;
            for failure in report.failed {
                self.reloads.failed += 1;
                let mut lines = vec![failure.message];
                lines.extend(diagnostic_lines(&failure.diagnostics));
                self.notices.set(
                    format!("reload:{}", failure.file),
                    Notice {
                        title: format!(
                            "{} no longer loads; the last good version stays",
                            failure.file
                        ),
                        lines,
                    },
                );
            }
        }
        if plan.rebuilds_world() {
            let files = plan
                .world
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            // `record`, not `is_recording`: a stopped recorder still holds the ticks to save.
            if self.record.is_some() {
                self.notices.set(
                    "scene",
                    Notice {
                        title: format!(
                            "{files} changed: the world of a recorded session is not rebuilt; \
                             start again to see the change"
                        ),
                        lines: Vec::new(),
                    },
                );
                return;
            }
            match self.rebuild(now) {
                Ok(()) => {
                    self.failed_load = false;
                    self.reloads.world += 1;
                    self.notices.clear("scene");
                }
                Err(lines) => {
                    self.failed_load = true;
                    self.reloads.failed += 1;
                    self.notices.set(
                        "scene",
                        Notice {
                            title: format!(
                                "{} cannot be rebuilt after {files} changed; the game goes on \
                                 in the last good world",
                                self.scene
                            ),
                            lines,
                        },
                    );
                }
            }
        }
    }

    /// Builds the world again from the scene file (tick 0, same seed, settings and `--set`);
    /// the run files restart with it. On failure the current world goes on. Never for a
    /// recorded session: the recording would go with the old world.
    fn rebuild(&mut self, now: Duration) -> Result<(), Vec<String>> {
        debug_assert!(self.record.is_none(), "a recorded session is never rebuilt");
        let (app, dependencies) = build(
            &self.game,
            &self.root,
            &self.scene,
            self.seed,
            &self.settings,
            self.audio,
            self.prepare.as_mut(),
        )
        .map_err(|error| diagnostic_lines(&error.diagnostics()))?;
        let old = std::mem::replace(&mut self.app, app);
        if let Some(recorder) = self.recorder.take()
            && let Err(error) = recorder.finish(&old)
        {
            tracing::error!("cannot write the run files of the previous world: {error}");
        }
        drop(old);
        match recorder(&self.app, &self.run) {
            Ok(recorder) => self.recorder = Some(recorder),
            Err(error) => {
                tracing::error!("cannot write the run files: {error}");
                self.quit = true;
            }
        }
        self.dependencies = dependencies;
        self.extract.world_rebuilt(self.app.world());
        self.timeline.restart(now);
        tracing::info!(
            scene = %self.scene,
            "world rebuilt: the simulation and the run files start again at tick 0"
        );
        Ok(())
    }

    /// Ends the session: saves the recording (with the ticks before a problem, if the recorder
    /// stopped; none without ticks) and writes the run files of the current world.
    ///
    /// # Errors
    ///
    /// If the recording cannot be saved or a run file cannot be written; the run files are
    /// written even when saving the recording fails.
    pub fn finish(mut self) -> Result<SessionReport, SessionError> {
        // The live server stops first: nothing can change the world while it is saved.
        let (live, shots) = match self.live.take().map(live::LiveLink::close) {
            Some((summary, files)) => (Some(summary), files),
            None => (None, Vec::new()),
        };
        let recording = self.save_recording();
        let run = match self.recorder.take() {
            Some(mut recorder) => {
                // The live screenshots of the whole session, also those of a world rebuilt
                // since: they stay in the output folder.
                for file in shots {
                    recorder.add_file(file);
                }
                recorder.finish(&self.app)?
            }
            None => recorder(&self.app, &RunOptions::default())?.finish(&self.app)?,
        };
        Ok(SessionReport {
            run,
            frames: self.frames,
            skipped_frames: self.skipped,
            recording: recording?,
            reloads: self.reloads,
            live,
        })
    }

    /// Ends the recording, if any, and saves it. A recording without ticks (the window or the
    /// GPU did not open, the session ended before its first tick, the recorder stopped at
    /// tick 0) is not saved: it replays nothing, and `ferro record` would leave an empty
    /// numbered file in the content folder.
    fn save_recording(&mut self) -> Result<Option<RecordingReport>, SessionError> {
        let Some(file) = self.record.clone() else {
            return Ok(None);
        };
        let (recording, stopped) = match ferro_input::finish_recording(self.app.world_mut()) {
            Ok(recording) => (recording, None),
            Err(InputSetupError::Recording { error, recorded }) => {
                (*recorded, Some(error.to_string()))
            }
            Err(error) => return Err(SessionError::Recording(error)),
        };
        if recording.ticks == 0 {
            let why = stopped.map_or_else(
                || "no tick ran".to_owned(),
                |problem| format!("it stopped before the first tick: {problem}"),
            );
            tracing::warn!(file = %file.display(), "no recording saved: {why}");
            return Ok(None);
        }
        let save_error = |message: String| SessionError::SaveRecording {
            file: file.clone(),
            message,
        };
        if let Some(parent) = file
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| save_error(error.to_string()))?;
        }
        recording
            .save(&file)
            .map_err(|error| save_error(error.to_string()))?;
        match &stopped {
            Some(problem) => tracing::warn!(
                file = %file.display(),
                ticks = recording.ticks,
                "recording saved up to the problem that stopped it: {problem}"
            ),
            None => tracing::info!(
                file = %file.display(),
                ticks = recording.ticks,
                "recording saved"
            ),
        }
        Ok(Some(RecordingReport {
            file,
            ticks: recording.ticks,
            stopped,
        }))
    }

    /// Logs `message` the first time.
    fn log_once(&mut self, message: String) {
        if self.logged.insert(message.clone()) {
            tracing::warn!("{message}");
        }
    }
}

/// Builds the app of `scene` for a session: live input with the player's look settings, the
/// audio output, `--set`, `Extract` on and the master volume.
fn build(
    game: &Game,
    root: &ContentRoot,
    scene: &AssetPath,
    seed: Option<u64>,
    settings: &PlayerSettings,
    audio: AudioOutput,
    prepare: Option<&mut Prepare>,
) -> Result<(App, BTreeMap<AssetPath, Dependency>), SessionError> {
    let options = EngineOptions {
        input: EngineInput::Live(settings.look()),
        audio,
    };
    let built = game
        .scene_app_with(root, scene, seed, options)
        .map_err(SessionError::Scene)?;
    let mut app = built.app;
    if let Some(prepare) = prepare {
        prepare(app.world_mut()).map_err(SessionError::Prepare)?;
    }
    app.set_extract(true);
    set_volume(app.world_mut(), settings);
    Ok((app, built.scene.dependencies))
}

/// The run recorder of a session: open-ended, with `Extract` on.
fn recorder(app: &App, run: &RunOptions) -> Result<RunRecorder, OutputError> {
    Ok(RunRecorder::new(app, run)?.until_finished().rendering())
}

/// Whether `a` and `b` name the same folder (`out` and `./out` do; links are not followed).
fn same_folder(a: &Path, b: &Path) -> bool {
    let absolute = |path: &Path| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    absolute(a) == absolute(b)
}

/// Gives the master bus of the world's audio engine the volume of `settings`.
fn set_volume(world: &mut World, settings: &PlayerSettings) {
    if let Some(mut engine) = world.get_resource_mut::<AudioEngine>()
        && let Err(error) = engine.set_bus_volume(Bus::Master, settings.gain())
    {
        tracing::warn!("cannot set the volume: {error}");
    }
}

/// Pushes raw events into the world's live accumulator, if it has one.
fn push_live(world: &mut World, events: Vec<RawEvent>) {
    if events.is_empty() {
        return;
    }
    if let Some(mut source) = world.get_resource_mut::<ActiveSource>()
        && let Some(live) = source.live_mut()
    {
        live.push_all(events);
    }
}

/// The view of the player when `camera` is the input-controlled entity or attached under it:
/// its rotation follows the mouse between ticks (`ferro_input::shown_view`).
fn player_view(world: &World, camera: Entity) -> Option<ferro_core::math::Quat> {
    let player = ferro_input::controlled_entity(world)?;
    let mut entity = camera;
    for _ in 0..MAX_ATTACHMENT_DEPTH {
        if entity == player {
            return ferro_input::shown_view(world, player).map(|view| view.rotation());
        }
        entity = world.get::<Attachment>(entity)?.parent;
    }
    None
}

/// Shows a screen that does not load.
fn screen_notice(notices: &mut Notices, problem: &ScreenProblem) {
    notices.set(
        format!("ui:{}", problem.file),
        Notice {
            title: format!("the UI screen {} cannot be loaded", problem.file),
            lines: diagnostic_lines(&problem.diagnostics),
        },
    );
}

/// Shows that hot reload is off.
fn watch_notice(notices: &mut Notices, error: &WatchError) {
    notices.set(
        "watch",
        Notice {
            title: format!("hot reload is off: {error}"),
            lines: Vec::new(),
        },
    );
}

/// The diagnostics as lines (`file:line:column: error: ...`).
fn diagnostic_lines(diagnostics: &[Diagnostic]) -> Vec<String> {
    diagnostics.iter().map(ToString::to_string).collect()
}

/// The default name of a recording of `scene` in the content folder `root`:
/// `recordings/<scene stem>-NNN.input.ron` with the first number from 001 not taken yet.
pub fn default_recording(root: &ContentRoot, scene: &AssetPath) -> PathBuf {
    let stem = scene
        .path()
        .rsplit('/')
        .next()
        .and_then(|file| file.strip_suffix(".ron"))
        .unwrap_or("session")
        .to_owned();
    let folder = root.path().join("recordings");
    (1..)
        .map(|number| folder.join(format!("{stem}-{number:03}.input.ron")))
        .find(|file| !file.exists())
        .unwrap_or_else(|| folder.join(format!("{stem}.input.ron")))
}
