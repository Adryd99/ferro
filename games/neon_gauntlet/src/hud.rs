//! HUD and results screen values read from the simulated world every frame.

use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{Entity, With, World};
use ferro_input::InputControlled;
use ferro_ui::Values;

use crate::arena::{ArenaConfig, ArenaMode, ArenaPhase, ArenaState};
use crate::components::{DashAbility, Health};
use crate::feedback::Feedback;
use crate::ticks::{elapsed_secs, remaining_secs, ticks_for_ms};
use crate::weapon::{PulseWeapon, WeaponState, weapon_of};

/// Builds the full [`Values`] map bound by `ui/hud.ron` and `ui/results.ron`.
pub fn values(world: &World) -> Values {
    let mut values = Values::new();
    let (now, rate) = world
        .get_resource::<SimTime>()
        .map_or((Tick(0), TickRate::DEFAULT), |time| (time.tick, time.rate));

    let arena_entity: Option<Entity> = world.query::<&ArenaState>().entities().into_iter().next();
    let arena_state = arena_entity.and_then(|e| world.get::<ArenaState>(e));
    let arena_cfg = arena_entity.and_then(|e| world.get::<ArenaConfig>(e));

    let phase = arena_state.as_ref().map(|s| s.phase);
    let endless = arena_cfg.is_some_and(|c| c.mode == ArenaMode::Endless);

    values
        .set("arena.active", arena_state.is_some())
        .set("arena.countdown", phase == Some(ArenaPhase::Countdown))
        .set("arena.fighting", phase == Some(ArenaPhase::Fighting))
        .set("arena.wave_clear", phase == Some(ArenaPhase::WaveClear))
        .set("arena.victory", phase == Some(ArenaPhase::Victory))
        .set("arena.defeat", phase == Some(ArenaPhase::Defeat))
        .set("arena.finite_waves", arena_state.is_some() && !endless)
        .set("arena.endless", arena_state.is_some() && endless);

    if let Some(state) = arena_state {
        let accuracy = if state.shots_fired > 0 {
            (state.shots_hit as f64 / state.shots_fired as f64) * 100.0
        } else {
            0.0
        };
        let crit_rate = if state.kills > 0 {
            (state.crits as f64 / state.kills as f64) * 100.0
        } else {
            0.0
        };
        let end_tick = state.finished_tick.unwrap_or(now);
        let run_secs = f64::from(elapsed_secs(state.started_tick, end_tick, rate));
        let next_in = f64::from(remaining_secs(now, state.phase_until, rate));
        let combo_active = state.combo > 1 && now <= state.combo_until;

        values
            .set("arena.wave", f64::from(state.wave))
            .set("arena.total_waves", f64::from(state.total_waves))
            .set(
                "arena.enemies_remaining",
                f64::from(state.enemies_remaining),
            )
            .set("arena.enemies_in_wave", f64::from(state.enemies_in_wave))
            .set("arena.score", f64::from(state.score))
            .set("arena.combo", f64::from(state.combo))
            .set("arena.combo_active", combo_active)
            .set("arena.max_combo", f64::from(state.max_combo))
            .set("arena.kills", f64::from(state.kills))
            .set("arena.crits", f64::from(state.crits))
            .set("arena.barrel_kills", f64::from(state.barrel_kills))
            .set("arena.accuracy", accuracy)
            .set("arena.crit_rate", crit_rate)
            .set("arena.time_secs", run_secs)
            .set("arena.next_in", next_in);
    } else {
        values.set("arena.combo_active", false);
    }

    let player: Option<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities()
        .into_iter()
        .next();

    let dead = player
        .and_then(|p| world.get::<Health>(p))
        .is_some_and(|h| !h.is_alive());
    let weapon = player.and_then(|p| weapon_of(world, p));

    values
        .set("player.active", player.is_some())
        .set("player.dead", dead)
        .set("weapon.active", weapon.is_some())
        .set("weapon.reloading", false)
        .set("dash.active", false)
        .set("dash.ready", false);

    if let Some(player_entity) = player {
        if let Some(health) = world.get::<Health>(player_entity) {
            values
                .set("player.health", f64::from(health.current))
                .set("player.health_max", f64::from(health.max));
        }

        if let Some(dash) = world.get::<DashAbility>(player_entity) {
            let cooldown = ticks_for_ms(dash.cooldown_ms, rate).max(1);
            let left = dash.ready_at.0.saturating_sub(now.0);
            let charge = if left == 0 {
                100.0
            } else {
                let elapsed = (f64::from(cooldown) - left as f64).max(0.0);
                (elapsed / f64::from(cooldown)) * 100.0
            };
            values
                .set("dash.active", true)
                .set("dash.ready", left == 0)
                .set("dash.charge", charge);
        }

        let fb = world.get::<Feedback>(player_entity).map_or_default(|f| *f);
        values
            .set("feedback.hit", fb.show_hit(now))
            .set("feedback.crit", fb.show_crit(now))
            .set("feedback.kill", fb.show_kill(now))
            .set("feedback.kill_crit", fb.show_kill_crit(now))
            .set("feedback.kill_blast", fb.show_kill_blast(now))
            .set("feedback.hurt", fb.show_hurt(now))
            .set("feedback.wave_banner", fb.show_wave(now))
            .set("feedback.wave_number", f64::from(fb.wave_number));
    } else {
        values
            .set("feedback.hit", false)
            .set("feedback.crit", false)
            .set("feedback.kill", false)
            .set("feedback.kill_crit", false)
            .set("feedback.kill_blast", false)
            .set("feedback.hurt", false)
            .set("feedback.wave_banner", false);
    }

    if let Some(weapon_entity) = weapon
        && let Some(def) = world.get::<PulseWeapon>(weapon_entity)
    {
        let (ammo, reloading) = match world.get::<WeaponState>(weapon_entity) {
            Some(state) => (state.ammo, state.reload_until.is_some()),
            None => (def.magazine.get(), false),
        };
        values
            .set("weapon.ammo", f64::from(ammo))
            .set("weapon.magazine", f64::from(def.magazine.get()))
            .set("weapon.reloading", reloading);
    }

    values
}
