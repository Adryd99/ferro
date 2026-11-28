//! The input of a game's app (ADR-0140): the source of every tick, the game's bindings (or the
//! engine's defaults) and recordings checked against them before they are replayed.

use std::fmt;

use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic, SourceMap, Tick, TickRate};
use ferro_ecs::{Resource, Snapshot, World};
use ferro_input::{ActiveSource, Bindings, InputFrame, InputRecording, InputSource, LookSettings};

use super::EngineError;
use crate::app::RestoreError;

/// The content path of a game's bindings (ADR-0050).
pub const BINDINGS_FILE: &str = "input/bindings.ron";

/// The text of the engine's default bindings, for a game without [`BINDINGS_FILE`]: the
/// actions of `ferro_input::actions` (`Fire`, `Jump`, `Crouch`, `Walk`, `MoveForward`,
/// `MoveRight`, `Look`) on keyboard and mouse.
pub const DEFAULT_BINDINGS: &str = include_str!("default_bindings.ron");

/// The engine's default bindings ([`DEFAULT_BINDINGS`]).
pub fn default_bindings() -> Bindings {
    Bindings::from_ron(DEFAULT_BINDINGS, "ferro_app/default_bindings.ron")
        .expect("the engine's default bindings are valid (tested)")
}

/// The bindings of the game whose content folder is `root`: its [`BINDINGS_FILE`] if it has
/// one, otherwise the engine's [`default_bindings`].
///
/// # Errors
///
/// [`EngineError::Bindings`] with every problem of the file (file, line, field), or with the
/// reason it cannot be read (a name that differs only in letter case, text that is not UTF-8).
pub fn game_bindings(root: &ContentRoot) -> Result<Bindings, EngineError> {
    let path = AssetPath::parse(BINDINGS_FILE).expect("BINDINGS_FILE is a valid content path");
    match root.read_to_string(&path) {
        Ok(text) => Bindings::from_ron(&text, BINDINGS_FILE).map_err(EngineError::Bindings),
        Err(ContentError::NotFound { suggestion, .. }) => {
            if let Some(close) = suggestion {
                tracing::warn!(
                    "`{BINDINGS_FILE}` does not exist (did you mean `{close}`?): the game uses \
                     the engine's default bindings"
                );
            }
            Ok(default_bindings())
        }
        Err(error) => Err(EngineError::Bindings(vec![error.to_diagnostic()])),
    }
}

/// Where the input of every tick of a game's app comes from (ADR-0052, ADR-0140).
#[derive(Default)]
pub enum EngineInput {
    /// No source: every tick has the empty frame, so nothing input-controlled moves.
    #[default]
    None,
    /// The player's devices, for the window runner: `ferro_input::install_live` with the game's
    /// bindings and these look settings (the player's sensitivity). Between ticks the runner
    /// pushes the raw events of the next tick into `ActiveSource::live_mut()`.
    Live(LookSettings),
    /// A recording played back (`ferro sim --input`, `ferro replay`, scenarios): the app runs
    /// at the recording's tick rate with its look settings, after [`Replay::check`] with the
    /// game's bindings.
    Replay(Replay),
    /// Any other source (a bot, a test driver) with the look settings its mouse counts are
    /// meant for; the game's bindings go into the world too, so that `input_read` keeps its
    /// frames valid and the session can be recorded.
    Custom {
        /// The source of every frame.
        source: Box<dyn InputSource + Send + Sync>,
        /// Look settings of its mouse counts.
        look: LookSettings,
    },
}

impl fmt::Debug for EngineInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Live(look) => f.debug_tuple("Live").field(look).finish(),
            Self::Replay(replay) => f.debug_tuple("Replay").field(&replay.file).finish(),
            Self::Custom { look, .. } => f
                .debug_struct("Custom")
                .field("look", look)
                .finish_non_exhaustive(),
        }
    }
}

/// A recording to play back, with the file it comes from for its diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct Replay {
    /// The session.
    pub recording: InputRecording,
    /// How diagnostics name the recording: its content path (`recordings/a.input.ron`) or its
    /// path on disk.
    pub file: String,
    /// The text of the file, to place the problems of [`Replay::check`] at their line; empty
    /// for a recording made in code.
    pub text: String,
}

impl Replay {
    /// A recording made in code (a `ScriptedInput`, a bot's session), named `file` in
    /// diagnostics; its problems have no line.
    pub fn new(recording: InputRecording, file: impl Into<String>) -> Self {
        Self {
            recording,
            file: file.into(),
            text: String::new(),
        }
    }

    /// Reads the text of a recording file named `file` (`InputRecording::from_ron`).
    ///
    /// # Errors
    ///
    /// Every problem of the text, with its line and field (ADR-0051).
    pub fn parse(
        text: impl Into<String>,
        file: impl Into<String>,
    ) -> Result<Self, Vec<Diagnostic>> {
        let text = text.into();
        let file = file.into();
        let recording = InputRecording::from_ron(&text, &file)?;
        Ok(Self {
            recording,
            file,
            text,
        })
    }

    /// The problems of replaying this recording with `bindings` (`InputRecording::check`, at
    /// the recording's own tick rate and look settings, which the replay uses): errors for an
    /// action the bindings do not declare or declare with another kind and for another action
    /// driven by the mouse, a warning for other bindings. They name the file, the field and,
    /// for a recording read from a file, its line.
    pub fn check(&self, bindings: &Bindings) -> Vec<Diagnostic> {
        let recording = &self.recording;
        let mut problems =
            recording.check(bindings, recording.tick_rate, &recording.look, &self.file);
        if !self.text.is_empty() {
            let text = self.text.strip_prefix('\u{feff}').unwrap_or(&self.text);
            let map = SourceMap::new(text);
            for problem in &mut problems {
                place(problem, &map);
            }
        }
        problems
    }
}

/// Gives `problem` the line and column of its field in the file, if it has a field and no
/// position yet.
fn place(problem: &mut Diagnostic, map: &SourceMap<'_>) {
    if problem.line.is_some() {
        return;
    }
    let Some(position) = problem.field.as_deref().and_then(|field| map.locate(field)) else {
        return;
    };
    problem.line = Some(position.line);
    problem.column = Some(position.column);
}

/// The input of an app being built: the source and, for the sources that use them, the game's
/// bindings, read and checked before `build` and installed after it (the source needs
/// `SimTime`).
pub(crate) struct InputSetup {
    input: EngineInput,
    bindings: Option<Bindings>,
}

impl InputSetup {
    /// Reads the game's bindings from `root` if `input` uses them and checks a replay against
    /// them; the warnings of the check go to the log.
    pub(crate) fn prepare(input: EngineInput, root: &ContentRoot) -> Result<Self, EngineError> {
        let bindings = match input {
            EngineInput::None => None,
            EngineInput::Live(_) | EngineInput::Replay(_) | EngineInput::Custom { .. } => {
                Some(game_bindings(root)?)
            }
        };
        if let (EngineInput::Replay(replay), Some(bindings)) = (&input, &bindings) {
            let problems = replay.check(bindings);
            if problems.iter().any(Diagnostic::is_error) {
                return Err(EngineError::Recording(problems));
            }
            for warning in problems {
                tracing::warn!("{warning}");
            }
        }
        Ok(Self { input, bindings })
    }

    /// The tick rate the app must run at: a replay's.
    pub(crate) fn tick_rate(&self) -> Option<TickRate> {
        match &self.input {
            EngineInput::Replay(replay) => Some(replay.recording.tick_rate),
            EngineInput::None | EngineInput::Live(_) | EngineInput::Custom { .. } => None,
        }
    }

    /// Installs the source in `world`, the world of the built app.
    pub(crate) fn install(self, world: &mut World) -> Result<(), EngineError> {
        let Self { input, bindings } = self;
        let bindings = bindings.unwrap_or_else(Bindings::default);
        match input {
            EngineInput::None => {}
            EngineInput::Live(look) => ferro_input::install_live(world, bindings, look),
            EngineInput::Replay(replay) => {
                ferro_input::install_replay(world, replay.recording).map_err(EngineError::Input)?;
            }
            EngineInput::Custom { source, look } => {
                world.insert_resource(bindings);
                install_boxed(world, source, look);
            }
        }
        Ok(())
    }
}

/// What the input of a game's app needs from a snapshot, checked by `App::restore` before
/// anything changes (ADR-0140): the `LookSettings` that `input_look` reads every tick, when the
/// app has them (`World::restore` would remove them, ADR-0092), and, while the app replays a
/// recording, look settings that turn the view like the recording's, which decide the replay
/// (ADR-0051), as `InputRecording::check` requires before the build. A `LookSettings` value that
/// does not read is left to `World::restore`, which reports it at its field.
pub(crate) fn check_snapshot(world: &World, snapshot: &Snapshot) -> Result<(), RestoreError> {
    if !world.contains_resource::<LookSettings>() {
        return Ok(());
    }
    let Some(value) = snapshot.resources.get(LookSettings::NAME) else {
        return Err(RestoreError::MissingEngineResource {
            resource: LookSettings::NAME,
        });
    };
    let Some(source) = world.get_resource::<ActiveSource>() else {
        return Ok(());
    };
    let Some(replay) = source.replay() else {
        return Ok(());
    };
    let header = replay.recording().look;
    match serde_json::from_value::<LookSettings>(value.clone()) {
        Ok(restored) if !header.rotates_like(&restored) => Err(RestoreError::ReplayLook {
            recording: serde_json::to_value(header)
                .map_or_else(|_| format!("{header:?}"), |look| look.to_string()),
            snapshot: value.to_string(),
        }),
        Ok(_) | Err(_) => Ok(()),
    }
}

/// `ferro_input::install_custom` for a source that is already boxed.
fn install_boxed(
    world: &mut World,
    source: Box<dyn InputSource + Send + Sync>,
    look: LookSettings,
) {
    ferro_input::install_custom(world, Boxed(source), look);
}

/// A boxed source as an [`InputSource`] of its own (`ferro_input` implements the trait for
/// concrete sources only).
struct Boxed(Box<dyn InputSource + Send + Sync>);

impl InputSource for Boxed {
    fn frame(&mut self, tick: Tick) -> InputFrame {
        self.0.frame(tick)
    }
}
