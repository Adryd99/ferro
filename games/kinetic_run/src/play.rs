//! Window runner hooks (`GameHooks`): live settings, HUD values, finish detection and JSON
//! speedrun split summaries.

use ferro_app::{GameFile, GameHooks, OutputReason};
use ferro_ecs::{Entity, World};

use crate::components::{CoursePhase, CourseState};
use crate::course::RunFinished;
use crate::summary::SpeedrunSummary;
use crate::{hud, settings};

/// Output subfolder where speedrun summaries are written.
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

/// Returns `true` on the tick [`RunFinished`] was emitted.
pub fn session_ended(world: &World) -> bool {
    world.contains_event::<RunFinished>() && !world.events::<RunFinished>().is_empty()
}

/// Produces JSON speedrun summaries when a run completes or ends early.
///
/// # Errors
///
/// If JSON serialization fails.
pub fn output(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    let courses: Vec<Entity> = match reason {
        OutputReason::SessionEnded => {
            if !world.contains_event::<RunFinished>() {
                return Ok(Vec::new());
            }
            world
                .events::<RunFinished>()
                .iter()
                .map(|ev| ev.course)
                .collect()
        }
        OutputReason::RunEnded => world
            .query::<&CourseState>()
            .iter()
            .filter(|(_, state)| state.phase == CoursePhase::Running)
            .map(|(entity, _)| entity)
            .collect(),
    };
    let mut files = Vec::with_capacity(courses.len());
    for course in courses {
        let Some(summary) = SpeedrunSummary::of(world, course) else {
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
