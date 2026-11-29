//! The input of a scenario run (ADR-0162): the checks before running, the input source the app
//! is built with, and the driver that feeds a script to that source between two ticks.

use ferro_app::EngineInput;
use ferro_app::engine::{Replay, game_bindings};
use ferro_core::{ContentRoot, Diagnostic, suggest};
use ferro_ecs::World;
use ferro_input::LookSettings;
use ferro_scene::{EntityData, SceneData};
use serde_json::Value;

use super::aim;
use super::script::{Feed, LookProblem, Script};
use crate::scenario::{EntityPath, RunError, Scenario, ScenarioInput};

/// The component that marks the entity a script drives (`ferro_input::InputControlled`).
const CONTROLLED: &str = "InputControlled";

/// The component that holds the view `look_at` turns (`ferro_input::ViewAngles`).
const VIEW: &str = "ViewAngles";

/// The input of a run, ready for `Game::scene_app_with`, with the driver of a script.
pub(crate) struct Prepared {
    /// The source the app is built with.
    pub(crate) engine: EngineInput,
    /// For a script: what feeds that source between ticks.
    pub(crate) driver: Option<Driver>,
}

/// Feeds the frames of a script to the app's input source, one tick ahead.
pub(crate) struct Driver {
    script: Script,
    feed: Feed,
}

impl Driver {
    /// Prepares the frame of `tick` from `world`, the state at the end of the tick before (what
    /// the screen shows when `tick` starts), and gives it to the source. A `look_at` that cannot
    /// be applied is the run error that stops the run.
    pub(crate) fn feed(&self, world: &World, tick: u64) -> Result<(), RunError> {
        let controlled = ferro_input::controlled_entity(world);
        let frame = self
            .script
            .frame(tick, |target| {
                let controlled = controlled.ok_or_else(|| {
                    "there is no controlled entity (`InputControlled`) any more".to_owned()
                })?;
                aim::look_counts(world, controlled, target)
            })
            .map_err(|problem| RunError {
                tick: Some(tick),
                message: describe(&problem),
            })?;
        self.feed.put(frame);
        Ok(())
    }
}

/// `input.Script[2]: look_at `bot_1/head` cannot be applied: there is no entity ...`.
fn describe(problem: &LookProblem) -> String {
    format!(
        "input.Script[{}]: look_at `{}` cannot be applied: {}",
        problem.index, problem.target, problem.reason
    )
}

/// Checks the input of `scenario` (named `file`) against the game's content in `root` and
/// prepares it: no source, the recording to replay, or the script with the source it feeds.
/// Returns the warnings with it, or every problem, warnings included.
pub(crate) fn prepare(
    scenario: &Scenario,
    root: &ContentRoot,
    file: &str,
) -> Result<(Prepared, Vec<Diagnostic>), Vec<Diagnostic>> {
    let none = Prepared {
        engine: EngineInput::None,
        driver: None,
    };
    match &scenario.input {
        ScenarioInput::Script(steps) if steps.is_empty() => Ok((none, Vec::new())),
        ScenarioInput::Script(steps) => {
            let bindings = game_bindings(root).map_err(|error| error.diagnostics())?;
            let script = Script::new(steps, &bindings, file)?;
            let feed = Feed::default();
            let engine = EngineInput::Custom {
                source: Box::new(feed.source()),
                look: LookSettings::default(),
            };
            let driver = Some(Driver { script, feed });
            Ok((Prepared { engine, driver }, Vec::new()))
        }
        ScenarioInput::Recording(path) => {
            let text = root.read_to_string(path).map_err(|error| {
                // Reported where the scenario names the file.
                let mut reference = error.to_diagnostic();
                reference.file = Some(file.to_owned());
                reference.field = Some("input.Recording".to_owned());
                vec![reference]
            })?;
            let replay = Replay::parse(text, path.to_string())?;
            let bindings = game_bindings(root).map_err(|error| error.diagnostics())?;
            let problems = replay.check(&bindings);
            if problems.iter().any(Diagnostic::is_error) {
                return Err(problems);
            }
            let engine = EngineInput::Replay(replay);
            Ok((
                Prepared {
                    engine,
                    driver: None,
                },
                problems,
            ))
        }
    }
}

/// Every problem of the input of `scenario` (named `file`) that the game's content in `root`
/// shows, warnings included (ADR-0162): the game's bindings, when the input uses them; the
/// actions of the script steps (known, `Button` or `Axis1`); the recording (it exists, reads
/// and fits the bindings). Problems of the scenario name its field (`input.Script[2].action`);
/// those of the recording or of the bindings have their own file and line.
pub fn check_input(scenario: &Scenario, root: &ContentRoot, file: &str) -> Vec<Diagnostic> {
    match prepare(scenario, root, file) {
        Ok((_, warnings)) => warnings,
        Err(problems) => problems,
    }
}

/// Every problem of the input of `scenario` (named `file`) in `scene`, the scene it runs
/// (ADR-0162): a script with steps needs a controlled entity (the first with
/// `InputControlled`), a `look_at` needs its `ViewAngles`, and every `look_at` target must be
/// in the scene, as an entity or as an entity with that hitbox, and must not be the controlled
/// entity or a part of it (its eye, another child, a hitbox): the view would turn towards the
/// point it looks from, or with it. The diagnostics name their fields.
pub fn check_scene_input(scenario: &Scenario, scene: &SceneData, file: &str) -> Vec<Diagnostic> {
    let ScenarioInput::Script(steps) = &scenario.input else {
        return Vec::new();
    };
    if steps.is_empty() {
        return Vec::new();
    }
    let Some(controlled) = scene
        .entities
        .iter()
        .find(|entity| entity.components.contains_key(CONTROLLED))
    else {
        return vec![
            Diagnostic::error(format!(
                "the scene `{}` has no controlled entity: a script is the input of the first \
                 entity with `{CONTROLLED}`",
                scene.path
            ))
            .in_file(file)
            .field("input")
            .expected(format!("an entity with `{CONTROLLED}` in the scene"))
            .found("none"),
        ];
    };
    let looks: Vec<(usize, &EntityPath)> = steps
        .iter()
        .enumerate()
        .filter_map(|(index, step)| step.look_at.as_ref().map(|target| (index, target)))
        .collect();
    let mut diagnostics = Vec::new();
    if let Some((index, _)) = looks.first()
        && !controlled.components.contains_key(VIEW)
    {
        diagnostics.push(
            Diagnostic::error(format!(
                "the controlled entity `{}` has no `{VIEW}`: `look_at` turns its view, and it \
                 has none",
                controlled.name
            ))
            .in_file(file)
            .field(format!("input.Script[{index}].look_at"))
            .expected(format!("`{VIEW}` on `{}`", controlled.name))
            .found(format!("no `{VIEW}`")),
        );
    }
    for (index, target) in looks {
        let problem =
            own_target(&controlled.name, target).or_else(|| missing_target(scene, target));
        if let Some(problem) = problem {
            diagnostics.push(
                problem
                    .in_file(file)
                    .field(format!("input.Script[{index}].look_at")),
            );
        }
    }
    diagnostics
}

/// The problem of a `look_at` target that is the controlled entity `controlled` or a part of it
/// (`player/eye`, `player/head`: a child or a hitbox, ADR-0090).
fn own_target(controlled: &str, target: &EntityPath) -> Option<Diagnostic> {
    let name = target.as_str();
    let message = if name == controlled {
        format!("`{name}` is the controlled entity: `look_at` turns its view towards another one")
    } else if name
        .strip_prefix(controlled)
        .is_some_and(|rest| rest.starts_with('/'))
    {
        format!(
            "`{name}` is a part of the controlled entity `{controlled}` (its eye, a child or a \
             hitbox): `look_at` turns its view towards another entity"
        )
    } else {
        return None;
    };
    Some(
        Diagnostic::error(message)
            .expected(format!(
                "an entity or hitbox that is not `{controlled}` or a part of it"
            ))
            .found(format!("`{name}`")),
    )
}

/// The problem of a `look_at` target that is neither an entity of `scene` nor a hitbox of one.
fn missing_target(scene: &SceneData, target: &EntityPath) -> Option<Diagnostic> {
    let name = target.as_str();
    if scene.entity(name).is_some() {
        return None;
    }
    let split = name.rsplit_once('/');
    if let Some((owner, part)) = split
        && scene
            .entity(owner)
            .is_some_and(|entity| hitboxes(entity).contains(&part))
    {
        return None;
    }
    let mut candidates: Vec<String> = Vec::new();
    for entity in &scene.entities {
        candidates.push(entity.name.clone());
        for part in hitboxes(entity) {
            candidates.push(format!("{}/{part}", entity.name));
        }
    }
    let hint = suggest(name, candidates.iter().map(String::as_str))
        .map(|close| format!("; did you mean `{close}`?"))
        .unwrap_or_default();
    let hitbox = split.map_or_else(String::new, |(owner, part)| {
        format!(", nor an entity `{owner}` with a hitbox `{part}`")
    });
    Some(
        Diagnostic::error(format!(
            "no entity `{name}` in the scene `{}`{hitbox}{hint}",
            scene.path
        ))
        .expected("an entity of the scene, or an entity and one of its hitboxes (`bot_1/head`)")
        .found(format!("`{name}`")),
    )
}

/// The names of the hitboxes of `entity` (its `Hitboxes` component, in the registry's JSON).
fn hitboxes(entity: &EntityData) -> Vec<&str> {
    entity
        .components
        .get("Hitboxes")
        .and_then(|hitboxes| hitboxes.get("parts"))
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("name").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default()
}
