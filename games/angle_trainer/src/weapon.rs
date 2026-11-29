//! The player's weapon (ADR-0170): its definition from a weapon file, its state, and the
//! trigger that lets the engine fire only the shots the weapon can fire.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ferro_app::gameplay::Hitscan;
use ferro_core::{SimTime, Tick};
use ferro_ecs::{Component, Entity, Event, With, Without, World};
use ferro_input::{InputControlled, InputFrame};
use ferro_scene::Attachment;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::Health;
use crate::problem::Problem;
use crate::ticks::after;

/// Name of the [`trigger`] system.
pub const TRIGGER: &str = "trainer_trigger";

/// Default action that reloads (`R` in the trainer's bindings).
pub const RELOAD: &str = "Reload";

/// A weapon's definition, the component of a weapon file (`weapons/rifle.ron`), on the
/// shooter's child `weapon` (ADR-0170): damage, rate of fire and ammunition.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Weapon {
    /// Damage of a hit on the body.
    pub damage: u32,
    /// Damage multiplier per hitbox part (`{"head": 4.0}`); a part not listed uses the
    /// `damage_multiplier` of the hitbox hit.
    #[serde(default)]
    pub multipliers: BTreeMap<String, f32>,
    /// Ticks between two shots, at least 1 (a file with 0 does not load): after a shot at tick
    /// T the next fires from tick T + interval.
    pub fire_interval_ticks: NonZeroU32,
    /// Rounds per magazine, at least 1 (a file with 0 does not load).
    pub magazine: NonZeroU32,
    /// Ticks a reload takes.
    pub reload_ticks: u32,
    /// Rounds in reserve beyond the magazine.
    #[serde(default)]
    pub reserve: Reserve,
    /// The `Button` action that reloads.
    #[serde(default = "default_reload_action")]
    pub reload_action: String,
}

fn default_reload_action() -> String {
    RELOAD.to_owned()
}

/// Rounds a weapon has beyond its magazine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum Reserve {
    /// Reloads never run out.
    #[default]
    Infinite,
    /// This many rounds.
    Rounds(u32),
}

impl Weapon {
    /// The damage of a hit on `part`, whose hitbox has `hitbox_multiplier`:
    /// `round(damage × multiplier)`, with the weapon's own multiplier for the part if it has
    /// one. A multiplier that is negative or not a number deals nothing.
    pub fn damage_on(&self, part: &str, hitbox_multiplier: f32) -> u32 {
        let multiplier = self
            .multipliers
            .get(part)
            .copied()
            .unwrap_or(hitbox_multiplier);
        let damage = self.damage as f32 * multiplier;
        if damage.is_nan() || damage <= 0.0 {
            0
        } else {
            // Saturating: an absurd multiplier deals everything.
            damage.round() as u32
        }
    }

    /// The values the weapon cannot use: a damage multiplier that is negative or not finite. A
    /// zero interval or magazine cannot even be written: the file does not load, and
    /// `ferro validate` names its line and field (ADR-0170).
    pub fn problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (part, multiplier) in &self.multipliers {
            if !(multiplier.is_finite() && *multiplier >= 0.0) {
                problems.push(Problem::new(
                    format!("Weapon.multipliers.{part}"),
                    "a finite number >= 0",
                    multiplier,
                ));
            }
        }
        problems
    }
}

/// The state of a weapon (simulated): the trigger adds it with a full magazine the first tick
/// it sees the weapon; a round refills it (ADR-0172).
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WeaponState {
    /// Rounds in the magazine.
    pub ammo: u32,
    /// Rounds in reserve; `None` when the reserve is infinite.
    #[serde(default)]
    pub reserve: Option<u32>,
    /// The first tick a shot can fire.
    #[serde(default)]
    pub next_fire: Tick,
    /// The tick the reload in progress ends; `None` when not reloading.
    #[serde(default)]
    pub reload_until: Option<Tick>,
}

impl WeaponState {
    /// A full magazine and reserve, ready to fire at `now`.
    pub fn full(weapon: &Weapon, now: Tick) -> Self {
        Self {
            ammo: weapon.magazine.get(),
            reserve: match weapon.reserve {
                Reserve::Infinite => None,
                Reserve::Rounds(rounds) => Some(rounds),
            },
            next_fire: now,
            reload_until: None,
        }
    }

    /// Whether a reload could take rounds from the reserve to fill the magazine.
    fn can_reload(&self, weapon: &Weapon) -> bool {
        self.reload_until.is_none()
            && self.ammo < weapon.magazine.get()
            && self.reserve.is_none_or(|rounds| rounds > 0)
    }

    /// Ends the reload in progress if it is due at `now`: the magazine fills from the reserve.
    fn finish_reload(&mut self, weapon: &Weapon, now: Tick) {
        if self.reload_until.is_none_or(|until| until > now) {
            return;
        }
        self.reload_until = None;
        let missing = weapon.magazine.get().saturating_sub(self.ammo);
        let taken = self.reserve.map_or(missing, |rounds| rounds.min(missing));
        self.ammo += taken;
        if let Some(rounds) = &mut self.reserve {
            *rounds -= taken;
        }
    }
}

/// A reload started: by the reload action or by emptying the magazine.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReloadStarted {
    /// The shooter.
    #[event(by)]
    pub by: Entity,
    /// The weapon reloading.
    #[event(entity)]
    pub weapon: Entity,
    /// The tick it started.
    pub tick: Tick,
    /// The tick it ends: the magazine is full at the start of that tick.
    pub until: Tick,
}

/// The weapon of `shooter`: a [`Weapon`] on the shooter itself, otherwise its first child in
/// entity order with one (the `weapon` child of the player's prefab).
pub fn weapon_of(world: &World, shooter: Entity) -> Option<Entity> {
    if world.contains::<Weapon>(shooter) {
        return Some(shooter);
    }
    world
        .query_filtered::<&Attachment, With<Weapon>>()
        .iter()
        .find(|(_, attachment)| attachment.parent == shooter)
        .map(|(weapon, _)| weapon)
}

/// Gives the weapon of `shooter` a full magazine, ready to fire at `now` (a new round).
pub fn refill(world: &mut World, shooter: Entity, now: Tick) {
    let Some(weapon) = weapon_of(world, shooter) else {
        return;
    };
    let Some(definition) = world.get::<Weapon>(weapon).map(|weapon| weapon.clone()) else {
        return;
    };
    // The weapon is alive: `weapon_of` found it.
    let _ = world.insert(weapon, WeaponState::full(&definition, now));
}

/// `trainer_trigger` (phase `PreUpdate`, before the engine fires in `Gameplay`, ADR-0170):
/// gives every new weapon its [`WeaponState`], logging as an error the values it cannot use
/// ([`Weapon::problems`], once: when it adds the state), and ends the reloads that are due;
/// then, for every input-controlled shooter with a `Hitscan` and a weapon, goes through the
/// tick's presses in order: the reload action starts a reload, and a press of the fire action
/// is kept only if the weapon can fire it (shooter alive, not reloading, a round in the
/// magazine, `next_fire` reached), taking a round and starting a reload when the magazine
/// empties. The presses it cannot fire are removed from the `InputFrame`, so the engine's
/// `gameplay_fire_hitscan` fires exactly the shots that went off. A shooter without a weapon is
/// not limited.
pub fn trigger(world: &mut World) {
    let now = world.resource::<SimTime>().tick;
    let new: Vec<(Entity, WeaponState, Vec<Problem>)> = world
        .query_filtered::<&Weapon, Without<WeaponState>>()
        .iter()
        .map(|(entity, weapon)| (entity, WeaponState::full(weapon, now), weapon.problems()))
        .collect();
    for (entity, state, problems) in new {
        if !problems.is_empty() {
            let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
            tracing::error!(
                weapon = world.name_of(entity).unwrap_or("?"),
                problems = %problems.join("; "),
                "the weapon's values cannot be used"
            );
        }
        // Alive: the query just found it.
        let _ = world.insert(entity, state);
    }
    for (_, (weapon, state)) in &mut world.query::<(&Weapon, &mut WeaponState)>() {
        state.finish_reload(weapon, now);
    }
    let current = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now);
    if !current {
        return;
    }
    let shooters: Vec<(Entity, String)> = world
        .query_filtered::<&Hitscan, With<InputControlled>>()
        .iter()
        .map(|(entity, hitscan)| (entity, hitscan.fire_action.clone()))
        .collect();
    for (shooter, fire_action) in shooters {
        if let Some(weapon) = weapon_of(world, shooter) {
            pull(world, shooter, weapon, &fire_action, now);
        }
    }
}

/// The presses of one shooter's tick (see [`trigger`]).
fn pull(world: &mut World, shooter: Entity, weapon: Entity, fire_action: &str, now: Tick) {
    let Some(definition) = world.get::<Weapon>(weapon).map(|weapon| weapon.clone()) else {
        return;
    };
    let Some(mut state) = world.get::<WeaponState>(weapon).map(|state| state.clone()) else {
        return;
    };
    let alive = world
        .get::<Health>(shooter)
        .is_none_or(|health| health.is_alive());
    let actions: Vec<String> = world
        .resource::<InputFrame>()
        .presses
        .iter()
        .map(|press| press.action.clone())
        .collect();
    let mut keep = Vec::with_capacity(actions.len());
    let mut reloads = Vec::new();
    for action in &actions {
        let mut kept = true;
        if action == fire_action {
            let ready =
                alive && state.reload_until.is_none() && state.ammo > 0 && now >= state.next_fire;
            if ready {
                state.ammo -= 1;
                state.next_fire = after(now, definition.fire_interval_ticks.get());
                if state.ammo == 0 && state.can_reload(&definition) {
                    reloads.push(start_reload(&mut state, &definition, now));
                }
            } else {
                kept = false;
            }
        } else if *action == definition.reload_action && alive && state.can_reload(&definition) {
            reloads.push(start_reload(&mut state, &definition, now));
        }
        keep.push(kept);
    }
    if keep.contains(&false) {
        let mut frame = world.resource_mut::<InputFrame>();
        let mut flags = keep.into_iter();
        frame.presses.retain(|_| flags.next().unwrap_or(true));
    }
    for until in reloads {
        world.send_event(ReloadStarted {
            by: shooter,
            weapon,
            tick: now,
            until,
        });
    }
    if let Some(slot) = world.get_mut::<WeaponState>(weapon) {
        *slot = state;
    }
}

/// Starts a reload of `weapon` at `now` and returns its end; one that takes no time ends now.
fn start_reload(state: &mut WeaponState, weapon: &Weapon, now: Tick) -> Tick {
    let until = after(now, weapon.reload_ticks);
    state.reload_until = Some(until);
    state.finish_reload(weapon, now);
    until
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::num::NonZeroU32;

    use ferro_app::gameplay::Hitscan;
    use ferro_core::{SimTime, Tick, Transform};
    use ferro_ecs::{Entity, World};
    use ferro_input::{InputControlled, InputFrame, Press, ViewAngles};
    use ferro_scene::Attachment;

    use super::{RELOAD, ReloadStarted, Reserve, Weapon, WeaponState, refill, trigger, weapon_of};
    use crate::components::Health;

    /// `value`, which the tests never give as 0.
    pub(crate) fn nonzero(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).expect("not 0")
    }

    pub(crate) fn rifle() -> Weapon {
        Weapon {
            damage: 40,
            multipliers: BTreeMap::from([("head".to_owned(), 4.0), ("legs".to_owned(), 0.85)]),
            fire_interval_ticks: nonzero(13),
            magazine: nonzero(3),
            reload_ticks: 10,
            reserve: Reserve::Rounds(4),
            reload_action: RELOAD.to_owned(),
        }
    }

    /// A world with a controlled shooter holding `weapon` as its child.
    fn world(weapon: Weapon) -> (World, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(SimTime::default());
        ferro_input::register(&mut world).expect("input");
        world.register_event::<ReloadStarted>().expect("event");
        let shooter = world
            .spawn((
                Transform::default(),
                InputControlled {},
                ViewAngles::default(),
                Hitscan::new(100.0),
                Health::new(100),
            ))
            .expect("shooter");
        let child = world
            .spawn((
                weapon,
                Attachment {
                    parent: shooter,
                    local: Transform::default(),
                },
            ))
            .expect("weapon");
        (world, shooter, child)
    }

    /// Runs the trigger in `tick` with presses of `actions`; returns the actions kept.
    fn tick(world: &mut World, tick: u64, actions: &[&str]) -> Vec<String> {
        world.resource_mut::<SimTime>().tick = Tick(tick);
        let mut frame = InputFrame::empty(Tick(tick));
        for (i, action) in actions.iter().enumerate() {
            frame.presses.push(Press {
                at: i as f32 / 10.0,
                ..Press::new(*action)
            });
        }
        world.insert_resource(frame);
        world.clear_events();
        trigger(world);
        world
            .resource::<InputFrame>()
            .presses
            .iter()
            .map(|press| press.action.clone())
            .collect()
    }

    fn state(world: &World, weapon: Entity) -> WeaponState {
        world.get::<WeaponState>(weapon).expect("state").clone()
    }

    #[test]
    fn damage_uses_the_weapons_multiplier_then_the_hitboxes() {
        let rifle = rifle();
        assert_eq!(
            rifle.damage_on("head", 1.0),
            160,
            "the weapon's multiplier wins"
        );
        assert_eq!(rifle.damage_on("legs", 0.75), 34);
        assert_eq!(rifle.damage_on("body", 1.0), 40, "the hitbox's multiplier");
        assert_eq!(rifle.damage_on("arm", 0.5), 20);
        assert_eq!(rifle.damage_on("arm", f32::NAN), 0);
        assert_eq!(rifle.damage_on("arm", -1.0), 0);
        assert!(rifle.problems().is_empty());
        let broken = Weapon {
            multipliers: BTreeMap::from([
                ("head".to_owned(), -1.0),
                ("legs".to_owned(), f32::INFINITY),
                ("body".to_owned(), 0.0),
            ]),
            ..rifle
        };
        let problems: Vec<String> = broken.problems().iter().map(ToString::to_string).collect();
        assert_eq!(
            problems,
            [
                "`Weapon.multipliers.head`: expected a finite number >= 0, found -1",
                "`Weapon.multipliers.legs`: expected a finite number >= 0, found inf"
            ]
        );
    }

    #[test]
    fn a_weapon_without_rounds_or_interval_does_not_load() {
        let file = |magazine: u32, interval: u32| {
            format!(
                "(damage: 40, fire_interval_ticks: {interval}, magazine: {magazine}, \
                 reload_ticks: 10)"
            )
        };
        let weapon: Weapon = ferro_core::from_ron(&file(25, 13), "weapons/w.ron").expect("valid");
        assert_eq!(
            (weapon.magazine.get(), weapon.fire_interval_ticks.get()),
            (25, 13)
        );
        assert_eq!(weapon.reserve, Reserve::Infinite);
        assert_eq!(weapon.reload_action, RELOAD);
        for (magazine, interval) in [(0, 13), (25, 0)] {
            let error = ferro_core::from_ron::<Weapon>(&file(magazine, interval), "weapons/w.ron")
                .expect_err("a zero");
            let text = error.to_string();
            assert!(
                text.starts_with("weapons/w.ron:1:") && text.contains("nonzero"),
                "{text}"
            );
        }
    }

    #[test]
    fn the_trigger_reports_a_weapon_it_cannot_use_once() {
        let weapon = Weapon {
            multipliers: BTreeMap::from([("head".to_owned(), f32::NAN)]),
            ..rifle()
        };
        let (mut world, _, child) = world(weapon);
        // Reported as an error when the state is added, not again; the weapon still fires.
        let logged = crate::logs::errors(|| {
            assert_eq!(tick(&mut world, 0, &["Fire"]), ["Fire"]);
            tick(&mut world, 1, &[]);
        });
        assert_eq!(state(&world, child).ammo, 2);
        assert_eq!(logged.len(), 1, "{logged:?}");
        assert!(
            logged[0].starts_with("the weapon's values cannot be used; weapon=?; problems=")
                && logged[0].contains("`Weapon.multipliers.head`: expected a finite number"),
            "{logged:?}"
        );
    }

    #[test]
    fn one_shot_per_fire_interval() {
        let (mut world, shooter, weapon) = world(rifle());
        assert_eq!(weapon_of(&world, shooter), Some(weapon));
        assert_eq!(
            tick(&mut world, 0, &["Fire", "Fire", "Jump"]),
            ["Fire", "Jump"]
        );
        assert_eq!(state(&world, weapon).ammo, 2);
        assert_eq!(state(&world, weapon).next_fire, Tick(13));
        assert!(tick(&mut world, 12, &["Fire"]).is_empty(), "one tick early");
        assert_eq!(tick(&mut world, 13, &["Fire"]), ["Fire"]);
        assert_eq!(state(&world, weapon).ammo, 1);
    }

    #[test]
    fn an_empty_magazine_reloads_from_the_reserve() {
        let slow = Weapon {
            reload_ticks: 20,
            ..rifle()
        };
        let (mut world, _, weapon) = world(slow);
        for at in [0, 13, 26] {
            assert_eq!(tick(&mut world, at, &["Fire"]), ["Fire"], "tick {at}");
        }
        let empty = state(&world, weapon);
        assert_eq!((empty.ammo, empty.reload_until), (0, Some(Tick(46))));
        assert_eq!(
            world.events::<ReloadStarted>().first().map(|e| e.until),
            Some(Tick(46)),
            "the shot that empties the magazine starts the reload"
        );
        assert!(
            tick(&mut world, 45, &["Fire"]).is_empty(),
            "still reloading, after the fire interval"
        );
        assert_eq!(
            tick(&mut world, 46, &["Fire"]),
            ["Fire"],
            "full at its start"
        );
        let reloaded = state(&world, weapon);
        assert_eq!((reloaded.ammo, reloaded.reserve), (2, Some(1)));
    }

    #[test]
    fn the_reload_action_and_a_finite_reserve() {
        let (mut world, _, weapon) = world(rifle());
        assert_eq!(
            tick(&mut world, 0, &["Reload"]),
            ["Reload"],
            "kept: not a shot"
        );
        assert_eq!(
            state(&world, weapon).reload_until,
            None,
            "the magazine is full"
        );
        tick(&mut world, 1, &["Fire"]);
        assert_eq!(tick(&mut world, 2, &["Reload", "Fire"]), ["Reload"]);
        assert_eq!(state(&world, weapon).reload_until, Some(Tick(12)));
        assert_eq!(world.events::<ReloadStarted>().len(), 1);
        tick(&mut world, 12, &[]);
        assert_eq!(state(&world, weapon).ammo, 3);
        assert_eq!(state(&world, weapon).reserve, Some(3));
        // Empty the reserve: 3 + 3 rounds, then nothing reloads any more.
        let mut at = 14;
        for _ in 0..7 {
            tick(&mut world, at, &["Fire"]);
            at += 13;
        }
        let dry = state(&world, weapon);
        assert_eq!(
            (dry.ammo, dry.reserve, dry.reload_until),
            (0, Some(0), None)
        );
        assert_eq!(tick(&mut world, at, &["Reload", "Fire"]), ["Reload"]);
        assert_eq!(state(&world, weapon).reload_until, None);
    }

    #[test]
    fn an_infinite_reserve_and_an_instant_reload() {
        let weapon = Weapon {
            magazine: nonzero(1),
            reload_ticks: 0,
            fire_interval_ticks: nonzero(1),
            reserve: Reserve::Infinite,
            ..rifle()
        };
        let (mut world, _, child) = world(weapon);
        for at in 0..5 {
            assert_eq!(tick(&mut world, at, &["Fire"]), ["Fire"], "tick {at}");
        }
        assert_eq!(state(&world, child).reserve, None);
        assert_eq!(state(&world, child).ammo, 1);
    }

    #[test]
    fn a_dead_shooter_fires_nothing_and_one_without_a_weapon_is_not_limited() {
        let (mut world, shooter, weapon) = world(rifle());
        world.get_mut::<Health>(shooter).expect("health").take(100);
        assert_eq!(tick(&mut world, 0, &["Fire", "Reload"]), ["Reload"]);
        assert_eq!(state(&world, weapon).ammo, 3);
        assert!(world.despawn(weapon));
        assert_eq!(tick(&mut world, 1, &["Fire", "Fire"]), ["Fire", "Fire"]);
        // A frame of another tick is left alone.
        let (mut stale, _, _) = self::world(rifle());
        stale.insert_resource(InputFrame {
            presses: vec![Press::new("Fire"), Press::new("Fire")],
            ..InputFrame::empty(Tick(4))
        });
        stale.resource_mut::<SimTime>().tick = Tick(5);
        trigger(&mut stale);
        assert_eq!(stale.resource::<InputFrame>().presses.len(), 2);
    }

    #[test]
    fn a_refill_gives_a_full_magazine_ready_now() {
        let (mut world, shooter, weapon) = world(rifle());
        tick(&mut world, 0, &["Fire"]);
        refill(&mut world, shooter, Tick(5));
        let full = state(&world, weapon);
        assert_eq!(
            (full.ammo, full.next_fire, full.reserve),
            (3, Tick(5), Some(4))
        );
    }
}
