//! Stand-in for the engine wiring of ADR-0140 (branch `w3/wiring`), which this branch does not
//! have yet (ADR-0121): what a game's app needs to replay a recording with the FPS controller —
//! the input systems, the input-to-physics bridge, the physics systems, the physics world rebuilt
//! after the scene and after every restore, the game's bindings and a recording checked against
//! them.
//!
//! It mirrors the names and the behaviour of ADR-0140 (`input_bridge`, `Replay`,
//! `game_bindings`), so that at integration [`replay_app`] becomes
//! `Game::scene_app_with(root, scene, seed, EngineOptions { input: EngineInput::Replay(replay),
//! ..EngineOptions::default() })` and this module is deleted. Differences until then: the input
//! and physics systems come after the game's systems of their phases (the trainer has none
//! there), there are no audio systems, and a game without `input/bindings.ron` cannot replay
//! (ADR-0140 falls back to the engine's default bindings).

use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic, SourceMap, TickRate, Transform};
use ferro_ecs::{Entity, With, World};
use ferro_input::{Bindings, InputControlled, InputRecording, InputSetupError, LookSettings};
use ferro_physics::{CharacterController, MoveIntent};
use thiserror::Error;

use crate::builder::AppBuilder;
use crate::game::{Game, SceneApp, SceneAppError};
use crate::phase::Phase;

/// Name of the bridge system (phase `Input`, right after the input systems), as in ADR-0140.
pub const INPUT_BRIDGE: &str = "input_bridge";

/// Name of the restore hook that rebuilds the physics world (ADR-0042, ADR-0097).
pub const PHYSICS_REBUILD: &str = "physics_rebuild";

/// The content path of a game's bindings (ADR-0050).
pub const BINDINGS_FILE: &str = "input/bindings.ron";

/// The `input_bridge` system of ADR-0140: for every entity with `InputControlled`, a
/// `CharacterController` and a view (`ViewAngles`), in entity order, the movement of the tick's
/// input (`ferro_input::move_intent`) becomes its `MoveIntent` component (added if missing):
/// `forward` and `right` in [-1, 1], `jump` pressed during the tick, `crouch` and `walk` held,
/// `yaw_degrees` the view's yaw after the tick's mouse motion. The same yaw becomes the rotation
/// of its `Transform` (yaw only: the pitch belongs to the eye, `crate::gameplay::Eye`). An
/// entity without a view gets nothing and stands still.
///
/// # Panics
///
/// If the `InputFrame` resource is missing (`ferro_input::register` inserts it).
pub fn input_bridge(world: &mut World) {
    let characters: Vec<Entity> = world
        .query_filtered::<&CharacterController, With<InputControlled>>()
        .iter()
        .map(|(entity, _)| entity)
        .collect();
    for entity in characters {
        let Some(input) = ferro_input::move_intent(world, entity) else {
            continue;
        };
        let intent = MoveIntent {
            forward: input.forward,
            right: input.right,
            jump: input.jump,
            crouch: input.crouch,
            walk: input.walk,
            yaw_degrees: input.yaw,
        };
        match world.get_mut::<MoveIntent>(entity) {
            Some(current) => *current = intent,
            None => {
                world
                    .insert(entity, intent)
                    .expect("the query above found the entity alive");
            }
        }
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            transform.rotation = Transform::from_yaw_degrees(input.yaw).rotation;
        }
    }
}

/// The `ferro_app` phase called `name`: the subsystem crates name the phases of their systems
/// (`ferro_input::INPUT_PHASE`, `ferro_physics::ecs::PHYSICS_PHASE` and `EXTRACT_PHASE`).
fn phase_named(name: &str) -> Phase {
    Phase::ALL
        .into_iter()
        .find(|phase| phase.name() == name)
        .expect("the subsystem crates name phases of ferro_app (tested)")
}

/// Adds the systems of the engine's input and physics: the input systems (`Input`), the
/// [`input_bridge`] (`Input`), the physics systems (`Physics`, and `physics_debug_draw` in
/// `Extract`), and the restore hook [`PHYSICS_REBUILD`]. The types are registered by
/// `crate::gameplay::register`, which `Game::builder` runs.
pub fn add_engine_systems(builder: &mut AppBuilder) {
    for &(name, phase, system) in ferro_input::SYSTEMS {
        builder.add_system(phase_named(phase), name, system);
    }
    builder.add_system(Phase::Input, INPUT_BRIDGE, input_bridge);
    for system in ferro_physics::ecs::SYSTEMS {
        builder.add_system(phase_named(system.phase), system.name, system.run);
    }
    builder.add_restore(PHYSICS_REBUILD, ferro_physics::ecs::rebuild);
}

/// The bindings of the game whose content folder is `root`: its [`BINDINGS_FILE`].
///
/// # Errors
///
/// Every problem of the file (file, line, field), or why it cannot be read; a missing file is an
/// error here (ADR-0140 will fall back to the engine's default bindings).
pub fn game_bindings(root: &ContentRoot) -> Result<Bindings, Vec<Diagnostic>> {
    let path = AssetPath::parse(BINDINGS_FILE).expect("BINDINGS_FILE is a valid content path");
    match root.read_to_string(&path) {
        Ok(text) => Bindings::from_ron(&text, BINDINGS_FILE),
        Err(error @ ContentError::NotFound { .. }) => Err(vec![
            error
                .to_diagnostic()
                .expected("the game's bindings: the actions a recording may contain"),
        ]),
        Err(error) => Err(vec![error.to_diagnostic()]),
    }
}

/// A recording to play back, with the file it comes from for its diagnostics (ADR-0140).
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

    /// The problems of replaying this recording with `bindings` at its own tick rate and look
    /// settings, which a replay uses (ADR-0051): errors for an action the bindings do not declare
    /// or declare with another kind and for another action driven by the mouse, a warning for
    /// other bindings.
    pub fn check(&self, bindings: &Bindings) -> Vec<Diagnostic> {
        let recording = &self.recording;
        self.check_with(bindings, recording.tick_rate, &recording.look)
    }

    /// The problems of replaying this recording with `bindings` in a simulation at `tick_rate`
    /// with `look` (`InputRecording::check`): also errors for another tick rate and for look
    /// settings that turn the view differently. They name the file, the field and, for a
    /// recording read from a file, its line.
    pub fn check_with(
        &self,
        bindings: &Bindings,
        tick_rate: TickRate,
        look: &LookSettings,
    ) -> Vec<Diagnostic> {
        let mut problems = self
            .recording
            .check(bindings, tick_rate, look, &self.file);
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

/// Why an app replaying a recording could not be built ([`replay_app`]).
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ReplayAppError {
    /// The scene has problems, or the app setup failed.
    #[error(transparent)]
    Scene(SceneAppError),
    /// The game's `input/bindings.ron` is missing or has problems.
    #[error("the input bindings cannot be loaded: {}", summary(.0))]
    Bindings(Vec<Diagnostic>),
    /// The recording does not fit the game's bindings.
    #[error("the recording cannot be replayed: {}", summary(.0))]
    Recording(Vec<Diagnostic>),
    /// The replay source could not be installed.
    #[error(transparent)]
    Input(InputSetupError),
}

impl ReplayAppError {
    /// The problems as diagnostics.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::Scene(error) => error.diagnostics(),
            Self::Bindings(diagnostics) | Self::Recording(diagnostics) => diagnostics.clone(),
            Self::Input(error) => vec![Diagnostic::error(error.to_string())],
        }
    }
}

/// `N problem(s), first: <diagnostic>`.
fn summary(diagnostics: &[Diagnostic]) -> String {
    let first = diagnostics
        .first()
        .map_or_else(|| "none".to_owned(), ToString::to_string);
    format!("{} problem(s), first: {first}", diagnostics.len())
}

/// Builds an app of `game` from the scene file `scene` under `root` that replays `replay`:
/// `Game::builder` with [`add_engine_systems`], the scene loaded and checked first, the seed of
/// the scene replaced by `seed` (`--seed`), the recording's tick rate, a startup function
/// `scene` that spawns the scene and one `physics` that rebuilds the physics world from it, then
/// `ferro_input::install_replay` (the recording's look settings). The recording is checked
/// against the game's bindings first; warnings go to the log.
///
/// # Errors
///
/// [`ReplayAppError`] with every problem found.
pub fn replay_app(
    game: &Game,
    root: &ContentRoot,
    scene: &AssetPath,
    seed: Option<u64>,
    replay: Replay,
) -> Result<SceneApp, ReplayAppError> {
    let bindings = game_bindings(root).map_err(ReplayAppError::Bindings)?;
    let problems = replay.check(&bindings);
    if problems.iter().any(Diagnostic::is_error) {
        return Err(ReplayAppError::Recording(problems));
    }
    for warning in problems {
        tracing::warn!("{warning}");
    }
    let mut builder = game.builder();
    add_engine_systems(&mut builder);
    let data = ferro_scene::load_scene(root, builder.registry(), scene)
        .map_err(|error| ReplayAppError::Scene(SceneAppError::Load(error)))?;
    if let Some(seed) = data.seed {
        builder.seed(seed);
    }
    if let Some(seed) = seed {
        builder.seed(seed);
    }
    builder.tick_rate(replay.recording.tick_rate);
    let spawn = data.clone();
    builder
        .add_startup("scene", move |world| spawn.spawn(world).map(drop))
        .add_startup("physics", |world| {
            ferro_physics::ecs::rebuild(world);
            Ok(())
        });
    let mut app = builder
        .build()
        .map_err(|error| ReplayAppError::Scene(SceneAppError::Build(error)))?;
    ferro_input::install_replay(app.world_mut(), replay.recording)
        .map_err(ReplayAppError::Input)?;
    Ok(SceneApp { app, scene: data })
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, TickRate, Transform};
    use ferro_ecs::World;
    use ferro_input::{
        Bindings, InputControlled, LookSettings, ScriptedInput, TickStartView, ViewAngles,
        install_replay,
    };
    use ferro_physics::{CharacterController, MoveIntent};

    use super::{Replay, add_engine_systems, input_bridge, phase_named};
    use crate::app::App;
    use crate::phase::Phase;

    const BINDINGS: &str = r#"Bindings(
        actions: [
            (name: "Jump", kind: Button),
            (name: "Walk", kind: Button),
            (name: "MoveForward", kind: Axis1),
            (name: "MoveRight", kind: Axis1),
            (name: "Look", kind: Axis2),
        ],
        bindings: [
            (action: "Jump", input: Key("Space")),
            (action: "Walk", input: Key("ShiftLeft")),
            (action: "MoveForward", input: Key("KeyW")),
            (action: "MoveRight", input: Key("KeyD")),
            (action: "Look", input: MouseMotion),
        ],
    )"#;

    fn bindings() -> Bindings {
        Bindings::from_ron(BINDINGS, "input/bindings.ron").expect("valid bindings")
    }

    fn script() -> ScriptedInput {
        ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
    }

    /// A world with the input state, replaying `script`.
    fn world(script: ScriptedInput) -> World {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        ferro_input::register(&mut world).expect("register");
        let recording = script.build(&bindings()).expect("a valid script");
        install_replay(&mut world, recording).expect("same tick rate");
        world
    }

    /// The input systems, then the bridge, as the `Input` phase runs them.
    fn input_phase(world: &mut World) {
        for (_, _, system) in ferro_input::SYSTEMS {
            system(world);
        }
        input_bridge(world);
        world.resource_mut::<SimTime>().advance();
    }

    #[test]
    fn the_input_of_the_tick_becomes_the_intent_and_the_facing() {
        let script = script()
            .axis(0, "MoveForward", 1.0)
            .axis(0, "MoveRight", -0.5)
            .press(0, "Walk")
            .press(1, "Jump")
            .release(2, "Jump")
            .mouse(1, -1000.0, 0.0); // 28 degrees to the left at 0.028 degrees per count
        let mut world = world(script);
        let player = world
            .spawn((
                Transform::from_translation(Vec3::new(1.0, 0.0, 2.0)),
                CharacterController::default(),
                InputControlled {},
                ViewAngles::new(0.0, 10.0),
            ))
            .expect("spawn");
        input_phase(&mut world);
        let intent = *world
            .get::<MoveIntent>(player)
            .expect("added by the bridge");
        assert_eq!(
            intent,
            MoveIntent {
                forward: 1.0,
                right: -0.5,
                jump: false,
                crouch: false,
                walk: true,
                yaw_degrees: 0.0,
            }
        );
        input_phase(&mut world);
        let intent = *world.get::<MoveIntent>(player).expect("intent");
        assert!(intent.jump, "pressed during tick 1");
        assert!((intent.yaw_degrees - 28.0).abs() < 1e-4, "{intent:?}");
        let transform = *world.get::<Transform>(player).expect("transform");
        let expected = Transform::from_yaw_degrees(intent.yaw_degrees).rotation;
        assert_eq!(transform.rotation, expected, "yaw only");
        assert_eq!(transform.translation, Vec3::new(1.0, 0.0, 2.0));
        assert_eq!(
            world
                .get::<TickStartView>(player)
                .map(|start| start.angles().yaw),
            Some(0.0)
        );
        input_phase(&mut world);
        let intent = *world.get::<MoveIntent>(player).expect("intent");
        assert!(!intent.jump, "a press jumps once");
        assert!(intent.walk && intent.forward == 1.0, "held values stay");
    }

    #[test]
    fn only_controlled_characters_with_a_view_get_an_intent() {
        let mut world = world(script().axis(0, "MoveForward", 1.0));
        let bot = world
            .spawn((
                Transform::default(),
                CharacterController::default(),
                ViewAngles::new(90.0, 0.0),
            ))
            .expect("a bot");
        let blind = world
            .spawn((
                Transform::default(),
                CharacterController::default(),
                InputControlled {},
            ))
            .expect("no view");
        let camera = world
            .spawn((
                Transform::default(),
                InputControlled {},
                ViewAngles::new(45.0, 0.0),
            ))
            .expect("not a character");
        input_phase(&mut world);
        for entity in [bot, blind, camera] {
            assert!(world.get::<MoveIntent>(entity).is_none(), "{entity}");
            assert_eq!(
                world.get::<Transform>(entity).map(|t| t.rotation),
                Some(Transform::IDENTITY.rotation),
                "{entity}"
            );
        }
    }

    #[test]
    fn the_engine_systems_follow_the_order_of_adr_0140() {
        let mut builder = App::builder();
        crate::gameplay::add_gameplay(&mut builder);
        add_engine_systems(&mut builder);
        let app = builder.build().expect("build");
        let order: Vec<(Phase, String)> = app
            .systems()
            .into_iter()
            .map(|system| (system.phase, system.name))
            .collect();
        let expected = [
            (Phase::Input, "gameplay_record_poses"),
            (Phase::Input, "input_read"),
            (Phase::Input, "input_record"),
            (Phase::Input, "input_look"),
            (Phase::Input, "input_bridge"),
            (Phase::PreUpdate, "gameplay_eye_pitch"),
            (Phase::Gameplay, "gameplay_fire_hitscan"),
            (Phase::Physics, "physics_sync"),
            (Phase::Physics, "physics_characters"),
            (Phase::Physics, "physics_step"),
            (Phase::Physics, "physics_write_back"),
            (Phase::Commands, "apply_commands"),
            (Phase::Extract, "physics_debug_draw"),
        ];
        let expected: Vec<(Phase, String)> = expected
            .into_iter()
            .map(|(phase, name)| (phase, name.to_owned()))
            .collect();
        assert_eq!(order, expected);
        assert_eq!(app.restore_hooks(), ["physics_rebuild"]);
        for (_, phase, _) in ferro_input::SYSTEMS {
            assert_eq!(phase_named(phase), Phase::Input);
        }
        for system in ferro_physics::ecs::SYSTEMS {
            assert_eq!(phase_named(system.phase).name(), system.phase);
        }
    }

    #[test]
    fn a_replay_is_checked_against_the_bindings_and_the_simulation() {
        let recording = script()
            .axis(0, "MoveForward", 1.0)
            .mouse(2, 5.0, 0.0)
            .build(&bindings())
            .expect("valid");
        let text = recording.to_ron().expect("ron");
        let replay = Replay::parse(text.clone(), "recordings/walk.input.ron").expect("parses");
        assert_eq!(replay.recording, recording);
        assert!(replay.check(&bindings()).is_empty(), "the same bindings");

        // Another tick rate and other look settings are errors placed on their header lines.
        let slower = TickRate::new(64).expect("rate");
        let look = LookSettings {
            invert_y: true,
            ..LookSettings::default()
        };
        let problems = replay.check_with(&bindings(), slower, &look);
        let errors: Vec<_> = problems.iter().filter(|p| p.is_error()).collect();
        assert_eq!(errors.len(), 2, "{problems:?}");
        let line_of = |needle: &str| {
            text.lines()
                .position(|line| line.contains(needle))
                .map(|index| index as u32 + 1)
        };
        assert_eq!(errors[0].line, line_of("tick_rate:"), "{:?}", errors[0]);
        assert_eq!(errors[1].line, line_of("look:"), "{:?}", errors[1]);

        // An action the bindings do not declare.
        let fewer = Bindings::from_ron(
            r#"Bindings(actions: [(name: "Look", kind: Axis2)],
                        bindings: [(action: "Look", input: MouseMotion)])"#,
            "input/bindings.ron",
        )
        .expect("valid bindings");
        let problems = replay.check(&fewer);
        assert!(
            problems
                .iter()
                .any(|p| p.is_error() && p.message.contains("MoveForward")),
            "{problems:?}"
        );
    }
}
