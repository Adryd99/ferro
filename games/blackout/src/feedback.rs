//! Short-lived stealth HUD feedback banners: EMP disable confirmation, exposed core destroyed,
//! terminal hacked, vault unlocked and security alert flash.

use ferro_core::{SimTime, Tick};
use ferro_ecs::{Component, Entity, With, World};
use ferro_input::InputControlled;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::emp::{CoreDestroyed, DeviceDisabled};
use crate::mission::{TerminalHacked, VaultUnlocked};
use crate::stealth::AlertTriggered;
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`feedback`] system.
pub const FEEDBACK: &str = "blackout_feedback";

const BANNER_MS: u32 = 1_500;
const ALERT_MS: u32 = 1_800;

/// Simulated stealth HUD feedback state stored on the player entity.
#[derive(
    Component, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    /// Last tick the EMP device-disabled notice stays visible.
    pub emp_until: Option<Tick>,
    /// Last tick the security core destroyed notice stays visible.
    pub core_until: Option<Tick>,
    /// Last tick the terminal hacked notice stays visible.
    pub hack_until: Option<Tick>,
    /// Last tick the vault unlocked notice stays visible.
    pub vault_until: Option<Tick>,
    /// Last tick the red security alert warning stays visible.
    pub alert_until: Option<Tick>,
}

impl Feedback {
    /// Whether the EMP disabled banner is active.
    pub fn show_emp(&self, now: Tick) -> bool {
        self.emp_until.is_some_and(|u| now <= u)
    }

    /// Whether the core destroyed banner is active.
    pub fn show_core(&self, now: Tick) -> bool {
        self.core_until.is_some_and(|u| now <= u)
    }

    /// Whether the terminal hacked banner is active.
    pub fn show_hack(&self, now: Tick) -> bool {
        self.hack_until.is_some_and(|u| now <= u)
    }

    /// Whether the vault unlocked banner is active.
    pub fn show_vault(&self, now: Tick) -> bool {
        self.vault_until.is_some_and(|u| now <= u)
    }

    /// Whether the red alert banner is active.
    pub fn show_alert(&self, now: Tick) -> bool {
        self.alert_until.is_some_and(|u| now <= u)
    }
}

/// `blackout_feedback` (`Gameplay`, after `blackout_mission_flow`): updates stealth HUD timers.
pub fn feedback(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let players: Vec<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities();
    if players.is_empty() {
        return;
    }

    let banner_until = after(now, ticks_for_ms(BANNER_MS, time.rate));
    let alert_until = after(now, ticks_for_ms(ALERT_MS, time.rate));

    let emp =
        world.contains_event::<DeviceDisabled>() && !world.events::<DeviceDisabled>().is_empty();
    let core =
        world.contains_event::<CoreDestroyed>() && !world.events::<CoreDestroyed>().is_empty();
    let hack =
        world.contains_event::<TerminalHacked>() && !world.events::<TerminalHacked>().is_empty();
    let vault =
        world.contains_event::<VaultUnlocked>() && !world.events::<VaultUnlocked>().is_empty();
    let alert =
        world.contains_event::<AlertTriggered>() && !world.events::<AlertTriggered>().is_empty();

    for player in players {
        let mut fb = world.get::<Feedback>(player).map_or_default(|f| *f);
        let mut changed = false;
        if emp {
            fb.emp_until = Some(banner_until);
            changed = true;
        }
        if core {
            fb.core_until = Some(banner_until);
            changed = true;
        }
        if hack {
            fb.hack_until = Some(banner_until);
            changed = true;
        }
        if vault {
            fb.vault_until = Some(alert_until);
            changed = true;
        }
        if alert {
            fb.alert_until = Some(alert_until);
            changed = true;
        }
        if changed || !world.contains::<Feedback>(player) {
            let _ = world.insert(player, fb);
        }
    }
}
