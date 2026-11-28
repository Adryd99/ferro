//! The state of a scene at a tick (ADR-0072, ADR-0099), shared by `inspect` and `query`.

use ferro_app::{App, RunOptions, run_headless};
use ferro_ecs::Snapshot;

use crate::output::Failure;

/// Runs `app` (right after loading) to the state at `tick` — the world after the `Commands`
/// phase of tick N, so N + 1 ticks run — or keeps the state right after loading for `None`,
/// and returns the snapshot of that state. `scene` names the scene in the log.
pub fn snapshot_at(app: &mut App, tick: Option<u64>, scene: &str) -> Result<Snapshot, Failure> {
    if let Some(tick) = tick {
        let ticks = tick
            .checked_add(1)
            .ok_or_else(|| Failure::usage(format!("--tick {tick} is too large")))?;
        let options = RunOptions {
            ticks,
            scene: scene.to_owned(),
            ..RunOptions::default()
        };
        let report = run_headless(app, &options).map_err(|err| Failure::io(err.to_string()))?;
        if let Some(failure) = report.failure() {
            let at = failure
                .tick
                .map_or_else(String::new, |tick| format!(" at tick {}", tick.0));
            let system = failure
                .system
                .as_deref()
                .map_or_else(String::new, |system| format!(" in system `{system}`"));
            return Err(Failure::internal(format!(
                "the simulation stopped{at}{system}: {}",
                failure.message
            )));
        }
    }
    app.world()
        .snapshot()
        .map_err(|err| Failure::internal(format!("cannot snapshot the state: {err}")))
}

/// How the state is named in messages: `at tick 12` or `right after loading`.
pub fn describe(tick: Option<u64>) -> String {
    match tick {
        Some(tick) => format!("at tick {tick}"),
        None => "right after loading".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;

    use super::{describe, snapshot_at};

    #[test]
    fn the_state_at_tick_n_is_after_n_plus_one_ticks() {
        let mut app = ferro_app::demo::arena::SCENE.build(None).expect("build");
        let loaded = snapshot_at(&mut app, None, "builtin:arena").expect("snapshot");
        assert_eq!(app.current_tick(), Tick(0));
        let at_two = snapshot_at(&mut app, Some(2), "builtin:arena").expect("snapshot");
        assert_eq!(app.current_tick(), Tick(3), "ticks 0, 1 and 2 ran");
        assert_ne!(loaded, at_two);
        assert_eq!(describe(Some(2)), "at tick 2");
        assert_eq!(describe(None), "right after loading");
    }
}
