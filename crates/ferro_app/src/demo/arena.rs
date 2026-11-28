//! `builtin:arena`: two teams of units wander in a square arena, shoot at the enemies in
//! range and expire; new units arrive at random. It exercises every part of the loop:
//! startup spawns, deferred spawns and despawns, one RNG stream per system, events read by
//! later systems, several registered components and resources.
//!
//! Only `+ - * /`, comparisons, `abs` and `clamp` on `f32` are used: no function of the
//! platform's math library, so the state hash is the same on Windows and Linux.

use ferro_core::math::Vec3;
use ferro_core::{Rng, SimTime, Transform, WorldRng};
use ferro_ecs::{Bundle, Component, EcsError, Entity, Event, Name, Resource, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::builder::AppBuilder;
use crate::phase::Phase;
use crate::scene::BuiltinScene;

/// The scene, `builtin:arena`.
pub const SCENE: BuiltinScene = BuiltinScene {
    name: "arena",
    description: "two teams of units that wander, shoot each other and expire in a square arena",
    setup,
};

/// Default seed of the scene (`--seed` replaces it).
pub const SEED: u64 = 42;

/// Linear velocity in metres per second.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Velocity {
    /// Velocity vector `[x, y, z]`.
    #[schemars(with = "[f32; 3]")]
    pub linear: Vec3,
}

/// Hit points of a unit.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Health {
    /// Current hit points; the unit dies when they drop to zero.
    pub current: i32,
    /// Hit points of a fresh unit.
    pub max: i32,
}

/// Ticks left before the unit leaves the arena.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Lifetime {
    /// Remaining ticks.
    pub ticks_left: u32,
}

/// Team of a unit (0 or 1): units shoot only at the other team.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Team(pub u8);

/// The gun of a unit.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Weapon {
    /// Smallest damage of a hit.
    pub damage_min: i32,
    /// Largest damage of a hit.
    pub damage_max: i32,
    /// Reach in metres.
    pub range: f32,
    /// Ticks between two shots.
    pub cooldown_ticks: u32,
    /// Ticks until the next shot is possible.
    pub ready_in: u32,
}

/// Rules of the arena (a registered resource: part of the state).
#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ArenaRules {
    /// Half the side of the square arena, in metres.
    pub half_extent: f32,
    /// Units created at startup.
    pub initial_units: u32,
    /// Most units alive at once.
    pub max_units: u32,
    /// Chance per tick that a new unit arrives.
    pub spawn_chance: f32,
    /// Chance that a shot hits.
    pub hit_chance: f32,
}

impl Default for ArenaRules {
    fn default() -> Self {
        Self {
            half_extent: 12.0,
            initial_units: 12,
            max_units: 32,
            spawn_chance: 0.03,
            hit_chance: 0.4,
        }
    }
}

/// Counters of the match (a registered resource).
#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArenaStats {
    /// Units created so far (they are named `unit_1`, `unit_2`, ...).
    pub spawned: u32,
    /// Shots fired.
    pub shots: u32,
    /// Units killed.
    pub kills: u32,
    /// Units that reached the end of their lifetime.
    pub expired: u32,
}

/// A unit fired at an enemy.
#[derive(Event, Serialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    /// The unit that fired.
    #[event(entity)]
    pub shooter: Entity,
    /// The enemy aimed at.
    pub target: Entity,
    /// Damage dealt, 0 for a miss.
    pub damage: i32,
}

/// A unit was killed.
#[derive(Event, Serialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kill {
    /// The unit that died.
    #[event(entity)]
    pub victim: Entity,
    /// The unit that fired the last shot.
    pub by: Entity,
}

/// Configures the app of the scene.
fn setup(app: &mut AppBuilder) {
    app.seed(SEED)
        .register::<Transform>()
        .register::<Velocity>()
        .register::<Health>()
        .register::<Lifetime>()
        .register::<Team>()
        .register::<Weapon>()
        .register_resource::<ArenaRules>()
        .register_resource::<ArenaStats>()
        .register_event::<Shot>()
        .register_event::<Kill>()
        .insert_resource(ArenaRules::default())
        .insert_resource(ArenaStats::default())
        .add_startup("populate", populate)
        .add_system(Phase::PreUpdate, "spawn_units", spawn_units)
        .add_system(Phase::PreUpdate, "reload", reload)
        .add_system(Phase::Gameplay, "fire", fire)
        .add_system(Phase::Physics, "integrate", integrate)
        .add_system(Phase::PostUpdate, "apply_damage", apply_damage)
        .add_system(Phase::PostUpdate, "age", age);
}

/// The components of unit number `number`, drawn from `rng`.
fn unit(rng: &mut Rng, rules: &ArenaRules, number: u32, team: u8) -> impl Bundle + use<> {
    let h = rules.half_extent;
    let position = Vec3::new(rng.range(-h..h), 0.0, rng.range(-h..h));
    let velocity = Vec3::new(rng.range(-3.0f32..=3.0), 0.0, rng.range(-3.0f32..=3.0));
    let lifetime = rng.range(640..=1920u32);
    let cooldown = rng.range(48..=96u32);
    let ready_in = rng.range(0..48u32);
    (
        Name::new(format!("unit_{number}")),
        Transform::from_translation(position),
        Velocity { linear: velocity },
        Health {
            current: 100,
            max: 100,
        },
        Lifetime {
            ticks_left: lifetime,
        },
        Team(team),
        Weapon {
            damage_min: 10,
            damage_max: 25,
            range: 6.0,
            cooldown_ticks: cooldown,
            ready_in,
        },
    )
}

/// Startup: the initial units, half per team in shuffled order.
fn populate(world: &mut World) -> Result<(), EcsError> {
    let rules = world.resource::<ArenaRules>().clone();
    let mut teams: Vec<u8> = (0..rules.initial_units).map(|i| (i % 2) as u8).collect();
    let mut units = Vec::with_capacity(teams.len());
    {
        let mut rng = world.resource_mut::<WorldRng>();
        let rng = rng.stream("populate");
        rng.shuffle(&mut teams);
        for (number, team) in (1..).zip(&teams) {
            units.push(unit(rng, &rules, number, *team));
        }
    }
    for unit in units {
        world.spawn(unit)?;
    }
    world.resource_mut::<ArenaStats>().spawned = rules.initial_units;
    Ok(())
}

/// A new unit arrives now and then while the arena is not full (deferred spawn).
fn spawn_units(world: &mut World) {
    let rules = world.resource::<ArenaRules>().clone();
    if world.component_count::<Team>() >= rules.max_units as usize {
        return;
    }
    let mut rng = world.resource_mut::<WorldRng>();
    let rng = rng.stream("spawn_units");
    if !rng.chance(rules.spawn_chance) {
        return;
    }
    let mut stats = world.resource_mut::<ArenaStats>();
    stats.spawned += 1;
    let team = rng.range(0..2u8);
    world
        .commands()
        .spawn(unit(rng, &rules, stats.spawned, team));
}

/// Weapons get closer to their next shot.
fn reload(world: &mut World) {
    for (_, weapon) in &mut world.query::<&mut Weapon>() {
        weapon.ready_in = weapon.ready_in.saturating_sub(1);
    }
}

/// Every ready unit fires at a random enemy in range; the shot hits by chance.
fn fire(world: &mut World) {
    let hit_chance = world.resource::<ArenaRules>().hit_chance;
    let units: Vec<(Entity, Vec3, u8)> = world
        .query::<(&Transform, &Team)>()
        .iter()
        .map(|(entity, (transform, team))| (entity, transform.translation, team.0))
        .collect();
    let mut rng = world.resource_mut::<WorldRng>();
    let rng = rng.stream("fire");
    let mut stats = world.resource_mut::<ArenaStats>();
    let mut targets = Vec::new();
    for (shooter, (weapon, transform, team)) in
        &mut world.query::<(&mut Weapon, &Transform, &Team)>()
    {
        if weapon.ready_in > 0 {
            continue;
        }
        let reach = weapon.range * weapon.range;
        targets.clear();
        targets.extend(
            units
                .iter()
                .filter(|(_, position, other)| {
                    *other != team.0 && distance_squared(*position, transform.translation) <= reach
                })
                .map(|(entity, _, _)| *entity),
        );
        let Some(&target) = rng.choose(&targets) else {
            continue;
        };
        let damage = if rng.chance(hit_chance) {
            rng.range(weapon.damage_min..=weapon.damage_max)
        } else {
            0
        };
        weapon.ready_in = weapon.cooldown_ticks;
        stats.shots += 1;
        world.send_event(Shot {
            shooter,
            target,
            damage,
        });
    }
}

/// Moves the units and bounces them on the walls.
fn integrate(world: &mut World) {
    let dt = world.resource::<SimTime>().dt();
    let half = world.resource::<ArenaRules>().half_extent;
    for (_, (transform, velocity)) in &mut world.query::<(&mut Transform, &mut Velocity)>() {
        let mut position = transform.translation + velocity.linear * dt;
        for axis in [0, 2] {
            if position[axis].abs() > half {
                position[axis] = position[axis].clamp(-half, half);
                velocity.linear[axis] = -velocity.linear[axis];
            }
        }
        transform.translation = position;
    }
}

/// Applies the hits of this tick; a unit that drops to zero dies (deferred despawn).
fn apply_damage(world: &mut World) {
    let mut healths = world.query::<&mut Health>();
    let mut stats = world.resource_mut::<ArenaStats>();
    for shot in world.events::<Shot>().iter() {
        if shot.damage == 0 {
            continue;
        }
        let Some(health) = healths.get(shot.target) else {
            continue;
        };
        let was_alive = health.current > 0;
        health.current -= shot.damage;
        if was_alive && health.current <= 0 {
            stats.kills += 1;
            world.send_event(Kill {
                victim: shot.target,
                by: shot.shooter,
            });
            world.commands().despawn(shot.target);
        }
    }
}

/// Units leave the arena at the end of their lifetime (unless they just died).
fn age(world: &mut World) {
    let mut stats = world.resource_mut::<ArenaStats>();
    for (entity, (lifetime, health)) in &mut world.query::<(&mut Lifetime, &Health)>() {
        lifetime.ticks_left = lifetime.ticks_left.saturating_sub(1);
        if lifetime.ticks_left == 0 && health.current > 0 {
            stats.expired += 1;
            world.commands().despawn(entity);
        }
    }
}

/// Squared distance with plain multiplications and additions.
fn distance_squared(a: Vec3, b: Vec3) -> f32 {
    let d = a - b;
    d.x * d.x + d.y * d.y + d.z * d.z
}

#[cfg(test)]
mod tests {
    use ferro_ecs::{Despawned, Spawned};

    use super::{ArenaStats, Kill, SCENE, Shot, Team};

    #[test]
    fn the_arena_spawns_fights_and_despawns() {
        let mut app = SCENE.build(None).expect("the scene builds");
        assert_eq!(app.seed(), super::SEED);
        assert_eq!(app.world().component_count::<Team>(), 12, "initial units");
        let (mut spawned, mut despawned, mut shots, mut kills) = (0, 0, 0, 0);
        for _ in 0..3_000 {
            let report = app.tick();
            assert!(
                report.commands.errors.is_empty(),
                "{:?}",
                report.commands.errors
            );
            let world = app.world();
            spawned += world.events::<Spawned>().len();
            despawned += world.events::<Despawned>().len();
            shots += world.events::<Shot>().len();
            kills += world.events::<Kill>().len();
        }
        let world = app.world();
        let stats = world.resource::<ArenaStats>().clone();
        assert!(spawned > 50 && despawned > 50, "{spawned} / {despawned}");
        assert!(shots > 500 && kills > 20, "{shots} shots, {kills} kills");
        assert_eq!(stats.kills as usize, kills);
        assert_eq!(stats.shots as usize, shots);
        assert_eq!(
            stats.spawned as usize,
            12 + spawned,
            "startup spawns are not logged"
        );
        assert_eq!(stats.kills + stats.expired, despawned as u32);
        assert_eq!(
            world.entity_count(),
            (stats.spawned - stats.kills - stats.expired) as usize
        );
        assert!(world.entity_count() <= 32);
    }
}
