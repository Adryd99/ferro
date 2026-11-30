//! The trainer in a window (ADR-0176, ADR-0178): the hooks it gives the runners.
//!
//! - live settings: `settings.ron` ([`crate::settings::live_settings`]);
//! - HUD values: [`crate::hud::values`];
//! - the end of a session: a [`SessionEnded`] in the tick just run ([`session_ended`]);
//! - files: the JSON summary of every session that ended, and of a session still open when the
//!   world ends, in `sessions/` of the run's output folder ([`output`]);
//! - the start menu: `start.difficulty` replaces the bot of the scene's sessions with a preset
//!   of `difficulty/`, keeping the peeks the scene chose ([`launch`]).

use ferro_app::{GameFile, GameHooks, OutputReason};
use ferro_core::{AssetPath, ContentRoot, RonSlice};
use ferro_ecs::{Entity, World};
use ferro_ui::{Value, Values};

use crate::difficulty::Difficulty;
use crate::session::{SessionEnded, SessionPhase, SessionPlan, SessionState, difficulty_of};
use crate::summary::SessionSummary;
use crate::{hud, prefab_file, settings};

/// The start menu's choice of the bot's preset: a content path (`difficulty/pro.ron`), or an
/// empty text for the scene's own.
pub const DIFFICULTY_CHOICE: &str = "start.difficulty";

/// The folder of the run's output folder where the summaries of the sessions go.
pub const SUMMARY_FOLDER: &str = "sessions";

/// The trainer's hooks, which its setup registers.
pub fn hooks() -> GameHooks {
    GameHooks {
        live_settings: Some(settings::live_settings),
        hud_values: Some(hud::values),
        session_ended: Some(session_ended),
        output: Some(output),
        launch: Some(launch),
    }
}

/// Whether a session ended in the tick just run: it sent [`SessionEnded`].
pub fn session_ended(world: &World) -> bool {
    world.contains_event::<SessionEnded>() && !world.events::<SessionEnded>().is_empty()
}

/// The summaries to write: of the sessions that ended in the tick just run
/// ([`OutputReason::SessionEnded`]), or of the sessions still open that played at least a
/// round when the world ends ([`OutputReason::RunEnded`]: the player left in the middle).
///
/// # Errors
///
/// If a summary cannot be written as JSON.
pub fn output(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    let sessions: Vec<Entity> = match reason {
        OutputReason::SessionEnded => {
            if !world.contains_event::<SessionEnded>() {
                return Ok(Vec::new());
            }
            world
                .events::<SessionEnded>()
                .iter()
                .map(|ended| ended.session)
                .collect()
        }
        OutputReason::RunEnded => world
            .query::<&SessionState>()
            .iter()
            .filter(|(_, state)| state.phase != SessionPhase::Finished && state.round > 0)
            .map(|(entity, _)| entity)
            .collect(),
    };
    let mut files = Vec::with_capacity(sessions.len());
    for session in sessions {
        let Some(summary) = SessionSummary::of(world, session) else {
            continue;
        };
        let json = summary.to_json().map_err(|error| error.to_string())?;
        files.push(GameFile {
            folder: SUMMARY_FOLDER.to_owned(),
            extension: "json".to_owned(),
            bytes: json.into_bytes(),
        });
    }
    Ok(files)
}

/// The start menu's choices for a world about to be played: with [`DIFFICULTY_CHOICE`] set to a
/// preset, the bot of every session of the scene gets the preset's values except its peeks
/// (`peek_weights`), which stay the scene's: a drill keeps its one peek, the map its mix
/// (ADR-0178). An empty choice keeps the scene's bot.
///
/// # Errors
///
/// A choice that is not a content path, a preset file that does not load or that a session
/// cannot use, or a session without a `Difficulty`.
pub fn launch(world: &mut World, root: &ContentRoot, choices: &Values) -> Result<(), String> {
    let preset = match choices.get(DIFFICULTY_CHOICE) {
        None => return Ok(()),
        Some(Value::Text(text)) if text.is_empty() => return Ok(()),
        Some(Value::Text(text)) => text.clone(),
        Some(other) => {
            return Err(format!(
                "`{DIFFICULTY_CHOICE}` expects the content path of a preset, found {other}"
            ));
        }
    };
    let preset = load_preset(root, &preset)?;
    let sessions: Vec<Entity> = world.query::<&SessionPlan>().entities();
    for session in sessions {
        let name = world.name_of(session).unwrap_or("?").to_owned();
        let entity = difficulty_of(world, session)
            .ok_or_else(|| format!("the session `{name}` has no `Difficulty` to replace"))?;
        let difficulty = world
            .get_mut::<Difficulty>(entity)
            .expect("difficulty_of finds an entity with a Difficulty");
        *difficulty = Difficulty {
            peek_weights: difficulty.peek_weights,
            ..preset.clone()
        };
        tracing::info!(session = %name, "the bot of the session has the preset of the start menu");
    }
    Ok(())
}

/// Reads the preset `path` of the content folder `root` (`difficulty/pro.ron`).
///
/// # Errors
///
/// Why it cannot be read, its problems with file, line and field, or the values a session
/// cannot use.
pub fn load_preset(root: &ContentRoot, path: &str) -> Result<Difficulty, String> {
    let asset = AssetPath::parse(path).map_err(|error| format!("`{path}`: {error}"))?;
    let text = root
        .read_to_string(&asset)
        .map_err(|error| error.to_diagnostic().to_string())?;
    let document = RonSlice::document(path, &text);
    let (preset, _): (Difficulty, _) =
        prefab_file::component(&document, "Difficulty").map_err(|problems| {
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        })?;
    let problems = preset.problems();
    if problems.is_empty() {
        Ok(preset)
    } else {
        Err(format!(
            "{path}: {}",
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        ))
    }
}
