//! HUD and results screen values read from the simulated world every frame.

use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{Entity, With, World};
use ferro_input::InputControlled;
use ferro_ui::Values;

use crate::components::{AirDash, CourseConfig, CoursePhase, CourseState, Medal, WallRunState};
use crate::feedback::Feedback;
use crate::ticks::{ms_to_secs, ticks_for_ms};

/// Builds the full [`Values`] map bound by `ui/hud.ron` and `ui/results.ron`.
pub fn values(world: &World) -> Values {
    let mut values = Values::new();
    let (now, rate) = world
        .get_resource::<SimTime>()
        .map_or((Tick(0), TickRate::DEFAULT), |t| (t.tick, t.rate));

    let course_entity: Option<Entity> = world.query::<&CourseState>().entities().into_iter().next();
    let state = course_entity.and_then(|e| world.get::<CourseState>(e));
    let cfg = course_entity.and_then(|e| world.get::<CourseConfig>(e));
    let phase = state.as_ref().map(|s| s.phase);

    values
        .set("course.active", state.is_some())
        .set("course.ready", phase == Some(CoursePhase::Ready))
        .set("course.running", phase == Some(CoursePhase::Running))
        .set("course.finished", phase == Some(CoursePhase::Finished));

    if let Some(s) = state {
        values
            .set("course.net_secs", ms_to_secs(s.net_ms))
            .set("course.raw_secs", ms_to_secs(s.raw_ms))
            .set("course.bonus_secs", ms_to_secs(s.bonus_ms))
            .set("course.has_bonus", s.bonus_ms > 0)
            .set("course.targets_hit", f64::from(s.targets_hit))
            .set("course.targets_total", f64::from(s.targets_total))
            .set("course.checkpoint", f64::from(s.checkpoint_index))
            .set("course.falls", f64::from(s.falls))
            .set("course.speed", f64::from(s.speed_mps))
            .set("course.peak_speed", f64::from(s.peak_speed_mps))
            .set("course.medal", s.medal.label())
            .set("course.medal_ferro", s.medal == Medal::Ferro)
            .set("course.medal_gold", s.medal == Medal::Gold)
            .set("course.medal_silver", s.medal == Medal::Silver)
            .set("course.medal_bronze", s.medal == Medal::Bronze);
    } else {
        values
            .set("course.has_bonus", false)
            .set("course.medal_ferro", false)
            .set("course.medal_gold", false)
            .set("course.medal_silver", false)
            .set("course.medal_bronze", false);
    }

    if let Some(c) = cfg {
        values
            .set("course.title", c.title.as_str())
            .set("course.ferro_secs", ms_to_secs(c.ferro_ms))
            .set("course.gold_secs", ms_to_secs(c.gold_ms));
    }

    let player: Option<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities()
        .into_iter()
        .next();

    values
        .set("player.active", player.is_some())
        .set("dash.active", false)
        .set("dash.ready", false)
        .set("wallrun.active", false)
        .set("feedback.bonus", false)
        .set("feedback.gate", false)
        .set("feedback.split", false);

    if let Some(p) = player {
        if let Some(dash) = world.get::<AirDash>(p) {
            let cd = ticks_for_ms(dash.cooldown_ms, rate).max(1);
            let left = dash.ready_at.0.saturating_sub(now.0);
            let charge = if left == 0 {
                100.0
            } else {
                let elapsed = (f64::from(cd) - left as f64).max(0.0);
                (elapsed / f64::from(cd)) * 100.0
            };
            values
                .set("dash.active", true)
                .set("dash.ready", left == 0)
                .set("dash.charge", charge);
        }

        if let Some(wr) = world.get::<WallRunState>(p) {
            values.set("wallrun.active", wr.side != 0);
        }

        let fb = world.get::<Feedback>(p).map_or_default(|f| *f);
        values
            .set("feedback.bonus", fb.show_bonus(now))
            .set("feedback.bonus_secs", ms_to_secs(fb.last_bonus_ms))
            .set("feedback.gate", fb.show_gate(now))
            .set("feedback.split", fb.show_split(now))
            .set("feedback.split_secs", ms_to_secs(fb.last_split_ms));
    }

    values
}
