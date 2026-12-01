//! Window runner hooks (`GameHooks`): live settings, HUD values, solve detection and JSON
//! chamber summaries.

use ferro_app::{GameFile, GameHooks, OutputReason};
use ferro_ecs::{Entity, World};

use crate::components::{ChamberPhase, ChamberState};
use crate::objectives::ChamberSolved;
use crate::summary::LabSummary;
use crate::{hud, settings};

/// Output subfolder where chamber summaries are written.
pub const SUMMARY_FOLDER: &str = "sessions";

/// Hooks registered by [`crate::setup`].
pub fn hooks() -> GameHooks {
    GameHooks {
        live_settings: Some(settings::live_settings),
        hud_values: Some(hud::values),
        session_ended: Some(session_ended),
        output: Some(output),
        launch: None,
    }
}

/// Returns `true` on the tick [`ChamberSolved`] was emitted.
pub fn session_ended(world: &World) -> bool {
    world.contains_event::<ChamberSolved>() && !world.events::<ChamberSolved>().is_empty()
}

/// Produces JSON chamber summaries when solved or ended early.
///
/// # Errors
///
/// If JSON serialization fails.
pub fn output(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    let chambers: Vec<Entity> = match reason {
        OutputReason::SessionEnded => {
            if !world.contains_event::<ChamberSolved>() {
                return Ok(Vec::new());
            }
            world
                .events::<ChamberSolved>()
                .iter()
                .map(|ev| ev.chamber)
                .collect()
        }
        OutputReason::RunEnded => world
            .query::<&ChamberState>()
            .iter()
            .filter(|(_, state)| state.phase == ChamberPhase::Active)
            .map(|(entity, _)| entity)
            .collect(),
    };
    let mut files = Vec::with_capacity(chambers.len());
    for chamber in chambers {
        let Some(summary) = LabSummary::of(world, chamber) else {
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
