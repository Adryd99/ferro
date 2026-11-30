//! The hand of the trainer's window-session tests: the raw mouse counts that turn the player's
//! view to a point, computed as the scenario runner's `look_at` computes them (ADR-0162).

use ferro_core::Transform;
use ferro_ecs::World;
use ferro_input::{LookSettings, ViewAngles};

/// The world position of the entity `name`.
pub fn position(world: &World, name: &str) -> ferro_core::math::Vec3 {
    let entity = world
        .find_by_name(name)
        .unwrap_or_else(|| panic!("no entity `{name}`"));
    world
        .get::<Transform>(entity)
        .map(|transform| transform.translation)
        .unwrap_or_else(|| panic!("`{name}` has no transform"))
}

/// The counts (x right, y down) that turn the view of `player` from where it is (the state at
/// the end of the last tick) to the entity `target`, from the eye `eye`, with `look`: `libm` in
/// `f64`, so the same bits on every platform (the counts become simulated state).
pub fn counts_to(
    world: &World,
    player: &str,
    eye: &str,
    target: &str,
    look: &LookSettings,
) -> [f32; 2] {
    let direction = position(world, target) - position(world, eye);
    let entity = world.find_by_name(player).expect("the player");
    let view = *world.get::<ViewAngles>(entity).expect("a view");
    let (x, y, z) = (
        f64::from(direction.x),
        f64::from(direction.y),
        f64::from(direction.z),
    );
    let horizontal = libm::sqrt(x * x + z * z);
    let yaw = libm::atan2(-x, -z).to_degrees();
    let pitch = libm::atan2(y, horizontal).to_degrees();
    let per_count = f64::from(look.sensitivity.degrees_per_count());
    let turn = (yaw - f64::from(view.yaw) + 180.0).rem_euclid(360.0) - 180.0;
    let down = (f64::from(view.pitch) - pitch) / per_count;
    let down = if look.invert_y { -down } else { down };
    [(-turn / per_count) as f32, down as f32]
}

/// The counts that turn the trainer's player to the head of `bot_1`.
pub fn counts_to_head(world: &World, look: &LookSettings) -> [f32; 2] {
    counts_to(world, "player", "player/eye", "bot_1/head", look)
}
