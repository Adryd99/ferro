//! HUD and extraction screen values read from the simulated world every frame.

use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{Entity, With, World};
use ferro_input::InputControlled;
use ferro_ui::Values;

use crate::components::{EmpPistol, MissionConfig, MissionPhase, MissionState, StealthRating};
use crate::feedback::Feedback;
use crate::ticks::elapsed_secs;

/// Builds the full [`Values`] map bound by `ui/hud.ron` and `ui/results.ron`.
pub fn values(world: &World) -> Values {
    let mut values = Values::new();
    let (now, rate) = world
        .get_resource::<SimTime>()
        .map_or((Tick(0), TickRate::DEFAULT), |t| (t.tick, t.rate));

    let mission_entity: Option<Entity> =
        world.query::<&MissionState>().entities().into_iter().next();
    let state = mission_entity.and_then(|e| world.get::<MissionState>(e));
    let cfg = mission_entity.and_then(|e| world.get::<MissionConfig>(e));
    let phase = state.as_ref().map(|s| s.phase);

    values
        .set("mission.active", state.is_some())
        .set("mission.extracted", phase == Some(MissionPhase::Extracted))
        .set("mission.in_light", false)
        .set("mission.in_shadow", false)
        .set("mission.near_terminal", false)
        .set("mission.flashlight_on", false)
        .set("mission.door_open", false)
        .set("mission.has_suspicion", false)
        .set("mission.rating_ghost", false)
        .set("mission.rating_shadow", false)
        .set("mission.rating_detected", false);

    if let Some(s) = state {
        let end_tick = s.finished_tick.unwrap_or(now);
        let secs = f64::from(elapsed_secs(s.started_tick, end_tick, rate));
        values
            .set("mission.objectives_done", f64::from(s.objectives_done))
            .set("mission.objectives_total", f64::from(s.objectives_total))
            .set("mission.terminals_hacked", f64::from(s.terminals_hacked))
            .set("mission.cores_destroyed", f64::from(s.cores_destroyed))
            .set("mission.emp_disables", f64::from(s.emp_disables))
            .set("mission.alerts", f64::from(s.alerts))
            .set("mission.suspicion_pct", f64::from(s.suspicion_pct))
            .set("mission.has_suspicion", s.suspicion_pct > 0)
            .set("mission.in_light", s.in_light)
            .set("mission.in_shadow", !s.in_light)
            .set("mission.near_terminal", s.near_terminal)
            .set("mission.flashlight_on", s.flashlight_on)
            .set("mission.door_open", s.door_open)
            .set("mission.time_secs", secs)
            .set("mission.rating", s.rating.label())
            .set("mission.rating_ghost", s.rating == StealthRating::Ghost)
            .set("mission.rating_shadow", s.rating == StealthRating::Shadow)
            .set(
                "mission.rating_detected",
                s.rating == StealthRating::Detected,
            );
    }

    if let Some(c) = cfg {
        values.set("mission.title", c.title.as_str());
    }

    let player: Option<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities()
        .into_iter()
        .next();

    values
        .set("emp.active", false)
        .set("emp.charges", 0.0)
        .set("emp.max_charges", 8.0)
        .set("feedback.emp", false)
        .set("feedback.core", false)
        .set("feedback.hack", false)
        .set("feedback.vault", false)
        .set("feedback.alert", false);

    if let Some(p) = player {
        if let Some(pistol) = world.get::<EmpPistol>(p) {
            values
                .set("emp.active", true)
                .set("emp.charges", f64::from(pistol.charges))
                .set("emp.max_charges", f64::from(pistol.max_charges));
        }

        let fb = world.get::<Feedback>(p).map_or_default(|f| *f);
        values
            .set("feedback.emp", fb.show_emp(now))
            .set("feedback.core", fb.show_core(now))
            .set("feedback.hack", fb.show_hack(now))
            .set("feedback.vault", fb.show_vault(now))
            .set("feedback.alert", fb.show_alert(now));
    }

    values
}
