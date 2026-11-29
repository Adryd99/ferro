//! `look_at` (ADR-0162): where the target of a script step is, where the controlled entity looks
//! from, and the mouse motion that turns its view towards the target within one tick.
//!
//! The motion becomes simulated state (the tick's `InputFrame`), so the angles are computed with
//! `libm` in `f64`: the same bits on every platform.

use ferro_app::gameplay::{Eye, Hitscan};
use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_ecs::{Entity, With, World};
use ferro_input::{LookSettings, ViewAngles};
use ferro_physics::{Hitboxes, Pose};
use ferro_scene::{Attachment, Camera};

use crate::scenario::EntityPath;

/// The raw mouse counts (x right, y down) that turn the view of `controlled` from where it is now
/// to `target` in one tick, with the world's `LookSettings`: the state at the end of the last
/// tick, which is what the screen shows when the next one starts.
pub(crate) fn look_counts(
    world: &World,
    controlled: Entity,
    target: &EntityPath,
) -> Result<[f32; 2], String> {
    let label = world.name_of(controlled).unwrap_or("the controlled entity");
    let view = world
        .get::<ViewAngles>(controlled)
        .map(|view| *view)
        .ok_or_else(|| format!("`{label}` has no `ViewAngles`: it has no view to turn"))?;
    let look = world
        .get_resource::<LookSettings>()
        .map(|look| *look)
        .ok_or_else(|| "the world has no `LookSettings`".to_owned())?;
    let eye = eye(world, controlled, label)?;
    let point = target_point(world, target)?;
    let (yaw, pitch) = angles_towards(point - eye)
        .ok_or_else(|| format!("`{target}` is at the eye of `{label}`: there is no direction"))?;
    Ok(counts(view, yaw, pitch, &look))
}

/// Where `controlled` looks from (ADR-0121, ADR-0162, ADR-0200): the world position of its
/// first attached child with a [`Camera`] (in entity order), where the image is taken from;
/// otherwise of its first attached child marked [`Eye`]; otherwise, with a [`Hitscan`], the eye
/// of its weapon (`eye_height` above its pose: where its shots start); otherwise its own
/// position.
fn eye(world: &World, controlled: Entity, label: &str) -> Result<Vec3, String> {
    let camera = world
        .query_filtered::<&Attachment, With<Camera>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == controlled)
        .find_map(|(child, _)| translation(world, child));
    let marked = camera.or_else(|| {
        world
            .query_filtered::<&Attachment, With<Eye>>()
            .iter()
            .filter(|(_, attachment)| attachment.parent == controlled)
            .find_map(|(eye, _)| translation(world, eye))
    });
    if let Some(position) = marked {
        return Ok(position);
    }
    let transform = world
        .get::<Transform>(controlled)
        .map(|transform| *transform)
        .ok_or_else(|| format!("`{label}` has no `Transform`: there is no eye to look from"))?;
    Ok(match world.get::<Hitscan>(controlled) {
        Some(weapon) => weapon.eye(&Pose::from(transform)),
        None => transform.translation,
    })
}

/// The point `target` names: the entity with that whole name, otherwise the hitbox after the
/// last `/` of the entity before it (its centre, at the entity's pose).
fn target_point(world: &World, target: &EntityPath) -> Result<Vec3, String> {
    let name = target.as_str();
    if let Some(entity) = world.find_by_name(name) {
        return translation(world, entity)
            .ok_or_else(|| format!("`{name}` has no `Transform`: there is nothing to look at"));
    }
    let Some((owner_name, part)) = name.rsplit_once('/') else {
        return Err(format!("there is no entity `{name}`"));
    };
    let Some(owner) = world.find_by_name(owner_name) else {
        return Err(format!(
            "there is no entity `{name}`, and no entity `{owner_name}`"
        ));
    };
    let hitboxes = world.get::<Hitboxes>(owner);
    let Some(hitbox) = hitboxes.as_deref().and_then(|hitboxes| hitboxes.get(part)) else {
        let parts: Vec<&str> = hitboxes
            .as_deref()
            .map(|hitboxes| hitboxes.parts.iter().map(|p| p.name.as_str()).collect())
            .unwrap_or_default();
        let listed = if parts.is_empty() {
            "it has none".to_owned()
        } else {
            format!("its hitboxes: {}", parts.join(", "))
        };
        return Err(format!(
            "there is no entity `{name}`, and `{owner_name}` has no hitbox `{part}` ({listed})"
        ));
    };
    let transform = world
        .get::<Transform>(owner)
        .map(|transform| *transform)
        .ok_or_else(|| format!("`{owner_name}` has no `Transform`: its hitboxes are nowhere"))?;
    Ok(Pose::from(transform).transform_point(hitbox.offset.translation))
}

/// The world position of `entity`, if it has a `Transform`.
fn translation(world: &World, entity: Entity) -> Option<Vec3> {
    world
        .get::<Transform>(entity)
        .map(|transform| transform.translation)
}

/// Yaw (`None` for a direction straight up or down, which has none) and pitch in degrees of a
/// view looking along `direction` (ADR-0050: yaw 0 looks along −Z, positive to the left; pitch
/// positive up); `None` for the zero vector.
fn angles_towards(direction: Vec3) -> Option<(Option<f64>, f64)> {
    let (x, y, z) = (
        f64::from(direction.x),
        f64::from(direction.y),
        f64::from(direction.z),
    );
    let horizontal = libm::sqrt(x * x + z * z);
    if horizontal == 0.0 && y == 0.0 {
        return None;
    }
    let yaw = (horizontal > 0.0).then(|| libm::atan2(-x, -z).to_degrees());
    let pitch = libm::atan2(y, horizontal).to_degrees();
    Some((yaw, pitch))
}

/// The counts that turn `view` to `yaw` (the shortest way round; `None` keeps it) and `pitch`
/// (limited to the pitch limit) with `look`, as `ViewAngles::rotated` applies them.
fn counts(view: ViewAngles, yaw: Option<f64>, pitch: f64, look: &LookSettings) -> [f32; 2] {
    let degrees_per_count = f64::from(look.sensitivity.degrees_per_count());
    let limit = f64::from(look.pitch_limit());
    let turn = yaw.map_or(0.0, |yaw| shortest_turn(yaw - f64::from(view.yaw)));
    let down = (f64::from(view.pitch) - pitch.clamp(-limit, limit)) / degrees_per_count;
    let x = -turn / degrees_per_count;
    let y = if look.invert_y { -down } else { down };
    [plain_zero(x as f32), plain_zero(y as f32)]
}

/// `degrees` as the equivalent turn in [-180, 180).
fn shortest_turn(degrees: f64) -> f64 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// `-0.0` as `0.0`: the state serializes the sign of a zero.
fn plain_zero(value: f32) -> f32 {
    if value == 0.0 { 0.0 } else { value }
}

#[cfg(test)]
mod tests {
    use ferro_app::gameplay::{Eye, Hitscan};
    use ferro_core::Transform;
    use ferro_core::math::{Vec2, Vec3};
    use ferro_ecs::{Entity, Name, World};
    use ferro_input::{LookSettings, ViewAngles};
    use ferro_physics::{Hitbox, Hitboxes, Pose, PrimitiveShape};
    use ferro_scene::{Attachment, Camera};

    use super::{angles_towards, counts, eye, shortest_turn, target_point};
    use crate::scenario::EntityPath;

    fn at(x: f32, y: f32, z: f32) -> Transform {
        Transform::from_translation(Vec3::new(x, y, z))
    }

    /// A child of `parent`, `y` meters above it.
    fn above(parent: Entity, y: f32) -> Attachment {
        Attachment {
            parent,
            local: at(0.0, y, 0.0),
        }
    }

    #[test]
    fn the_eye_is_the_marked_child_then_the_weapon_then_the_entity() {
        let mut world = World::new();
        let player = world
            .spawn((Name::new("player"), at(1.0, 0.0, 1.0)))
            .expect("spawn");
        assert_eq!(eye(&world, player, "player"), Ok(Vec3::new(1.0, 0.0, 1.0)));
        // A weapon's eye: `eye_height` above the pose, where its shots start.
        let weapon = Hitscan {
            eye_height: 1.5,
            ..Hitscan::new(100.0)
        };
        world.insert(player, weapon).expect("a weapon");
        assert_eq!(eye(&world, player, "player"), Ok(Vec3::new(1.0, 1.5, 1.0)));
        // A child called `eye` without the marker, or the marked eye of another entity, is not
        // the player's eye.
        world
            .spawn((
                Name::new("player/eye"),
                above(player, 1.7),
                at(1.0, 1.7, 1.0),
            ))
            .expect("spawn");
        let other = world
            .spawn((Name::new("other"), at(5.0, 0.0, 5.0)))
            .expect("spawn");
        world
            .spawn((
                Name::new("other/eye"),
                above(other, 1.6),
                at(5.0, 1.6, 5.0),
                Eye {},
            ))
            .expect("spawn");
        assert_eq!(eye(&world, player, "player"), Ok(Vec3::new(1.0, 1.5, 1.0)));
        // The marked child wins, whatever its name: the camera sits there.
        world
            .spawn((
                Name::new("player/head"),
                above(player, 1.62),
                at(1.0, 1.62, 1.0),
                Eye {},
            ))
            .expect("spawn");
        assert_eq!(eye(&world, player, "player"), Ok(Vec3::new(1.0, 1.62, 1.0)));
        // A child with a camera wins over the marked eye (ADR-0200): the screenshot is taken
        // from there, so the target ends up in the middle of the image.
        world
            .spawn((
                Name::new("player/camera"),
                above(player, 1.8),
                at(1.0, 1.8, 1.0),
                Camera::default(),
            ))
            .expect("spawn");
        assert_eq!(eye(&world, player, "player"), Ok(Vec3::new(1.0, 1.8, 1.0)));
        let ghost = world.spawn((Name::new("ghost"),)).expect("spawn");
        assert_eq!(
            eye(&world, ghost, "ghost"),
            Err("`ghost` has no `Transform`: there is no eye to look from".to_owned())
        );
    }

    #[test]
    fn targets_are_entities_first_then_hitboxes_of_the_entity_before_the_last_slash() {
        let mut world = World::new();
        let chest = Hitbox {
            name: "chest".to_owned(),
            shape: PrimitiveShape::Sphere { radius: 0.2 },
            offset: Pose::from_translation(Vec3::new(0.0, 1.2, 0.5)),
            damage_multiplier: 1.0,
        };
        world
            .spawn((
                Name::new("bot"),
                Transform {
                    translation: Vec3::new(-3.0, 0.0, -3.0),
                    ..Transform::from_yaw_degrees(90.0)
                },
                Hitboxes { parts: vec![chest] },
            ))
            .expect("spawn");
        world
            .spawn((Name::new("bot/chest"), at(9.0, 9.0, 9.0)))
            .expect("spawn");
        let point = |world: &World, name: &str| {
            target_point(world, &EntityPath::parse(name).expect("a path"))
        };
        assert_eq!(
            point(&world, "bot/chest"),
            Ok(Vec3::new(9.0, 9.0, 9.0)),
            "an entity wins"
        );
        let child = world.find_by_name("bot/chest").expect("the child");
        assert!(world.despawn(child));
        let found = point(&world, "bot/chest").expect("the hitbox");
        assert!(
            found.abs_diff_eq(Vec3::new(-2.5, 1.2, -3.0), 1e-6),
            "the offset at the pose: {found}"
        );
        assert_eq!(
            point(&world, "bot/head"),
            Err(
                "there is no entity `bot/head`, and `bot` has no hitbox `head` (its hitboxes: \
                 chest)"
                    .to_owned()
            )
        );
        assert_eq!(
            point(&world, "bot_2/head"),
            Err("there is no entity `bot_2/head`, and no entity `bot_2`".to_owned())
        );
        assert_eq!(
            point(&world, "nobody"),
            Err("there is no entity `nobody`".to_owned())
        );
    }

    /// The view after `counts`, as the tick applies them.
    fn turned(view: ViewAngles, target: Vec3, look: &LookSettings) -> ViewAngles {
        let (yaw, pitch) = angles_towards(target).expect("a direction");
        view.rotated(Vec2::from(counts(view, yaw, pitch, look)), look)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn the_angles_follow_the_view_conventions() {
        let angle = |direction: Vec3| angles_towards(direction).expect("a direction");
        assert_eq!(angle(Vec3::NEG_Z), (Some(0.0), 0.0), "yaw 0 looks along -Z");
        let (left, _) = angle(Vec3::NEG_X);
        assert!((left.expect("a yaw") - 90.0).abs() < 1e-9, "{left:?}");
        let (yaw, up) = angle(Vec3::new(0.0, 1.0, -1.0));
        assert_eq!(yaw, Some(0.0));
        assert!((up - 45.0).abs() < 1e-9, "{up}");
        let (vertical, down) = angle(Vec3::NEG_Y);
        assert_eq!(vertical, None, "straight down has no yaw");
        assert!((down + 90.0).abs() < 1e-9);
        assert_eq!(angles_towards(Vec3::ZERO), None);
    }

    #[test]
    fn the_counts_turn_the_view_onto_the_target_the_short_way() {
        let look = LookSettings::default();
        // From yaw 10 to a target behind on the right (yaw 200 = -160): 150 degrees right.
        let view = ViewAngles::new(10.0, 5.0);
        let target = ViewAngles::new(200.0, -20.0).forward();
        let (yaw, pitch) = angles_towards(target).expect("a direction");
        let [x, _] = counts(view, yaw, pitch, &look);
        assert!(x > 0.0, "a turn to the right is a motion to the right: {x}");
        let after = turned(view, target, &look);
        assert!(
            close(after.yaw, 200.0) && close(after.pitch, -20.0),
            "{after:?}"
        );
        // Inverted mouse, another sensitivity, past the pitch limit.
        let inverted = LookSettings {
            invert_y: true,
            max_pitch: 60.0,
            ..LookSettings::new(ferro_input::Sensitivity::cs2(2.0).expect("valid"))
        };
        let after = turned(view, Vec3::new(1.0, 10.0, -1.0), &inverted);
        assert!(close(after.yaw, 315.0), "{after:?}");
        assert!(close(after.pitch, 60.0), "limited: {after:?}");
        let same = turned(view, view.forward(), &look);
        assert!(close(same.yaw, view.yaw) && close(same.pitch, view.pitch));
    }

    #[test]
    fn a_vertical_target_keeps_the_yaw_and_zeros_have_no_sign() {
        let look = LookSettings::default();
        let view = ViewAngles::new(33.0, 0.0);
        let [x, y] = counts(view, None, 0.0, &look);
        assert_eq!(
            (x.to_bits(), y.to_bits()),
            (0.0_f32.to_bits(), 0.0_f32.to_bits())
        );
        assert_eq!(shortest_turn(190.0), -170.0);
        assert_eq!(shortest_turn(-190.0), 170.0);
        assert_eq!(shortest_turn(180.0), -180.0);
    }
}
