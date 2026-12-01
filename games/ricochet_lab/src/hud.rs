//! HUD and results screen values read from the simulated world every frame.

use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{Entity, With, World};
use ferro_input::InputControlled;
use ferro_ui::Values;

use crate::components::{ChamberConfig, ChamberPhase, ChamberState, LabGrade, OrbLauncher};
use crate::feedback::Feedback;
use crate::ticks::{elapsed_secs, ticks_for_ms};

/// Builds the full [`Values`] map bound by `ui/hud.ron` and `ui/results.ron`.
pub fn values(world: &World) -> Values {
    let mut values = Values::new();
    let (now, rate) = world
        .get_resource::<SimTime>()
        .map_or((Tick(0), TickRate::DEFAULT), |t| (t.tick, t.rate));

    let chamber_entity: Option<Entity> =
        world.query::<&ChamberState>().entities().into_iter().next();
    let state = chamber_entity.and_then(|e| world.get::<ChamberState>(e));
    let cfg = chamber_entity.and_then(|e| world.get::<ChamberConfig>(e));
    let phase = state.as_ref().map(|s| s.phase);

    values
        .set("chamber.active", state.is_some())
        .set("chamber.solved", phase == Some(ChamberPhase::Solved))
        .set("chamber.low_gravity", false)
        .set("chamber.grade_ferro", false)
        .set("chamber.grade_gold", false)
        .set("chamber.grade_silver", false);

    if let Some(s) = state {
        let end_tick = s.finished_tick.unwrap_or(now);
        let secs = f64::from(elapsed_secs(s.started_tick, end_tick, rate));
        let total_actions = s.orbs_fired.saturating_add(s.impulses_fired);
        values
            .set("chamber.objectives_done", f64::from(s.objectives_done))
            .set("chamber.objectives_total", f64::from(s.objectives_total))
            .set("chamber.orbs_fired", f64::from(s.orbs_fired))
            .set("chamber.impulses_fired", f64::from(s.impulses_fired))
            .set("chamber.total_actions", f64::from(total_actions))
            .set("chamber.total_bounces", f64::from(s.total_bounces))
            .set("chamber.max_orb_bounces", f64::from(s.max_orb_bounces))
            .set("chamber.low_gravity", s.low_gravity)
            .set("chamber.resets", f64::from(s.resets))
            .set("chamber.time_secs", secs)
            .set("chamber.grade", s.grade.label())
            .set("chamber.grade_ferro", s.grade == LabGrade::Ferro)
            .set("chamber.grade_gold", s.grade == LabGrade::Gold)
            .set("chamber.grade_silver", s.grade == LabGrade::Silver);
    }

    if let Some(c) = cfg {
        values
            .set("chamber.title", c.title.as_str())
            .set("chamber.par_ferro", f64::from(c.par_ferro))
            .set("chamber.par_gold", f64::from(c.par_gold));
    }

    let player: Option<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities()
        .into_iter()
        .next();

    values
        .set("launcher.active", player.is_some())
        .set("launcher.orb_ready", false)
        .set("launcher.impulse_ready", false)
        .set("launcher.impulse_charge", 100.0)
        .set("feedback.bounce", false)
        .set("feedback.target", false)
        .set("feedback.plate", false)
        .set("feedback.impulse", false)
        .set("feedback.gravity", false);

    if let Some(p) = player {
        if let Some(l) = world.get::<OrbLauncher>(p) {
            let imp_cd = ticks_for_ms(l.impulse_cooldown_ms, rate).max(1);
            let imp_left = l.impulse_ready_at.0.saturating_sub(now.0);
            let charge = if imp_left == 0 {
                100.0
            } else {
                let elapsed = (f64::from(imp_cd) - imp_left as f64).max(0.0);
                (elapsed / f64::from(imp_cd)) * 100.0
            };
            values
                .set("launcher.orb_ready", now >= l.orb_ready_at)
                .set("launcher.impulse_ready", imp_left == 0)
                .set("launcher.impulse_charge", charge);
        }

        let fb = world.get::<Feedback>(p).map_or_default(|f| *f);
        values
            .set("feedback.bounce", fb.show_bounce(now))
            .set("feedback.last_bounces", f64::from(fb.last_bounces))
            .set("feedback.target", fb.show_target(now))
            .set("feedback.plate", fb.show_plate(now))
            .set("feedback.impulse", fb.show_impulse(now))
            .set("feedback.last_pushed", f64::from(fb.last_pushed))
            .set("feedback.gravity", fb.show_gravity(now));
    }

    values
}
