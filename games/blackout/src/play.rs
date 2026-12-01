//! Window runner hooks (`GameHooks`): live settings, HUD values, extraction detection and JSON
//! infiltration summaries.

use ferro_app::{GameFile, GameHooks, OutputReason};
use ferro_ecs::{Entity, World};

use crate::components::{MissionPhase, MissionState};
use crate::mission::MissionExtracted;
use crate::summary::MissionSummary;
use crate::{hud, settings};

/// Output subfolder where mission summaries are written.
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

/// Returns `true` on the tick [`MissionExtracted`] was emitted.
pub fn session_ended(world: &World) -> bool {
    world.contains_event::<MissionExtracted>() && !world.events::<MissionExtracted>().is_empty()
}

/// Produces JSON stealth mission summaries on extraction or early exit.
///
/// # Errors
///
/// If JSON serialization fails.
pub fn output(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    let missions: Vec<Entity> = match reason {
        OutputReason::SessionEnded => {
            if !world.contains_event::<MissionExtracted>() {
                return Ok(Vec::new());
            }
            world
                .events::<MissionExtracted>()
                .iter()
                .map(|ev| ev.mission)
                .collect()
        }
        OutputReason::RunEnded => world
            .query::<&MissionState>()
            .iter()
            .filter(|(_, state)| state.phase == MissionPhase::Infiltrating)
            .map(|(entity, _)| entity)
            .collect(),
    };
    let mut files = Vec::with_capacity(missions.len());
    for mission in missions {
        let Some(summary) = MissionSummary::of(world, mission) else {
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
