//! Windowed runner hooks (`GameHooks`): live settings, HUD values, run end detection,
//! JSON run summaries and start menu mode/difficulty selection.

use ferro_app::{GameFile, GameHooks, OutputReason};
use ferro_core::ContentRoot;
use ferro_ecs::{Entity, World};
use ferro_ui::{Value, Values};

use crate::arena::{ArenaConfig, ArenaEnded, ArenaMode, ArenaPhase, ArenaState, DifficultyPreset};
use crate::summary::RunSummary;
use crate::{hud, settings};

/// Start menu key choosing the arena mode (`standard`, `blitz`, `endless`).
pub const MODE_CHOICE: &str = "start.mode";

/// Start menu key choosing the difficulty preset (`cadet`, `veteran`, `overdrive`).
pub const DIFFICULTY_CHOICE: &str = "start.difficulty";

/// Output subfolder where JSON run summaries are written.
pub const SUMMARY_FOLDER: &str = "sessions";

/// Hooks registered by [`crate::setup`].
pub fn hooks() -> GameHooks {
    GameHooks {
        live_settings: Some(settings::live_settings),
        hud_values: Some(hud::values),
        session_ended: Some(session_ended),
        output: Some(output),
        launch: Some(launch),
    }
}

/// Returns `true` on the tick an [`ArenaEnded`] event was emitted.
pub fn session_ended(world: &World) -> bool {
    world.contains_event::<ArenaEnded>() && !world.events::<ArenaEnded>().is_empty()
}

/// Produces JSON run summaries on completion or early exit.
///
/// # Errors
///
/// If JSON serialization fails.
pub fn output(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    let arenas: Vec<Entity> = match reason {
        OutputReason::SessionEnded => {
            if !world.contains_event::<ArenaEnded>() {
                return Ok(Vec::new());
            }
            world
                .events::<ArenaEnded>()
                .iter()
                .map(|ev| ev.arena)
                .collect()
        }
        OutputReason::RunEnded => world
            .query::<&ArenaState>()
            .iter()
            .filter(|(_, state)| {
                !matches!(state.phase, ArenaPhase::Victory | ArenaPhase::Defeat) && state.wave > 0
            })
            .map(|(entity, _)| entity)
            .collect(),
    };
    let mut files = Vec::with_capacity(arenas.len());
    for arena in arenas {
        let Some(summary) = RunSummary::of(world, arena) else {
            continue;
        };
        let json = summary.to_json().map_err(|e| e.to_string())?;
        files.push(GameFile {
            folder: SUMMARY_FOLDER.to_owned(),
            extension: "json".to_owned(),
            bytes: json.into_bytes(),
        });
    }
    Ok(files)
}

/// Applies the start menu's mode and difficulty choices before tick 0.
///
/// # Errors
///
/// If a choice carries an unknown value.
pub fn launch(world: &mut World, _root: &ContentRoot, choices: &Values) -> Result<(), String> {
    let mode = match choices.get(MODE_CHOICE) {
        None => None,
        Some(Value::Text(text)) if text.is_empty() => None,
        Some(Value::Text(text)) => Some(match text.as_str() {
            "standard" => ArenaMode::Standard,
            "blitz" => ArenaMode::Blitz,
            "endless" => ArenaMode::Endless,
            other => return Err(format!("unknown `{MODE_CHOICE}` value `{other}`")),
        }),
        Some(other) => return Err(format!("`{MODE_CHOICE}` expects text, found {other}")),
    };

    let difficulty = match choices.get(DIFFICULTY_CHOICE) {
        None => None,
        Some(Value::Text(text)) if text.is_empty() => None,
        Some(Value::Text(text)) => Some(match text.as_str() {
            "cadet" => DifficultyPreset::Cadet,
            "veteran" => DifficultyPreset::Veteran,
            "overdrive" => DifficultyPreset::Overdrive,
            other => return Err(format!("unknown `{DIFFICULTY_CHOICE}` value `{other}`")),
        }),
        Some(other) => return Err(format!("`{DIFFICULTY_CHOICE}` expects text, found {other}")),
    };

    if mode.is_none() && difficulty.is_none() {
        return Ok(());
    }

    for (_, cfg) in &mut world.query::<&mut ArenaConfig>() {
        if let Some(m) = mode {
            cfg.mode = m;
            cfg.total_waves = match m {
                ArenaMode::Standard => 5,
                ArenaMode::Blitz => 3,
                ArenaMode::Endless => 0,
            };
        }
        if let Some(d) = difficulty {
            cfg.difficulty = d;
        }
    }
    Ok(())
}
