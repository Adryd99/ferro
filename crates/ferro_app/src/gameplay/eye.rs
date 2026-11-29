//! The eye of an entity with a view: an attached child that takes the pitch of its parent's
//! view, where the camera sits and shots start (ADR-0121).

use ferro_core::math::Quat;
use ferro_ecs::{Component, Entity, With, World};
use ferro_input::ViewAngles;
use ferro_scene::Attachment;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Name of [`eye_pitch`] in the schedule.
pub const EYE_PITCH: &str = "gameplay_eye_pitch";

/// Marks the eye of its parent: an attached child (`player/eye`) whose local rotation is the
/// pitch of the parent's `ViewAngles`, set by [`eye_pitch`]; the parent's body carries the yaw.
/// A plain marker, `{}` in JSON. In a prefab: `(name: "eye", transform: (pos: (0, 1.62, 0)),
/// components: { "Eye": () })`, at the parent's `Hitscan::eye_height`, so the camera sits
/// where shots start.
#[derive(
    Component, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Eye {}

/// The local rotation of an eye for a view: the pitch around the parent's +X axis, positive up
/// (the pitch half of `ViewAngles::rotation`; the yaw half is on the parent).
pub fn eye_rotation(view: ViewAngles) -> Quat {
    Quat::from_rotation_x(view.pitch.to_radians())
}

/// `gameplay_eye_pitch` (phase `PreUpdate`, its first system): for every entity with [`Eye`]
/// and an `Attachment`, in entity order, the local rotation becomes the pitch of the parent's
/// `ViewAngles` ([`eye_rotation`]), the view after the input of this tick; translation and
/// scale stay. `propagate_transforms`, the first system of `PostUpdate`, then gives the eye its
/// world transform: the body's position and yaw, the view's pitch. An eye whose parent has no
/// view keeps its rotation.
pub fn eye_pitch(world: &mut World) {
    let eyes: Vec<(Entity, Entity)> = world
        .query_filtered::<&Attachment, With<Eye>>()
        .iter()
        .map(|(eye, attachment)| (eye, attachment.parent))
        .collect();
    for (eye, parent) in eyes {
        let Some(view) = world.get::<ViewAngles>(parent).map(|view| *view) else {
            continue;
        };
        if let Some(attachment) = world.get_mut::<Attachment>(eye) {
            attachment.local.rotation = eye_rotation(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Quat, Vec3};
    use ferro_ecs::World;
    use ferro_input::ViewAngles;
    use ferro_scene::{Attachment, propagate_transforms};

    use super::{Eye, eye_pitch, eye_rotation};

    fn world() -> World {
        let mut world = World::new();
        ferro_scene::register(&mut world).expect("scene");
        ferro_input::register(&mut world).expect("input");
        world.register::<Eye>().expect("eye");
        world
    }

    #[test]
    fn the_eye_takes_the_pitch_and_the_body_the_yaw() {
        let mut world = world();
        let view = ViewAngles::new(30.0, -20.0);
        let body = world
            .spawn((
                Transform {
                    translation: Vec3::new(1.0, 0.0, -2.0),
                    ..Transform::from_yaw_degrees(view.yaw)
                },
                view,
            ))
            .expect("body");
        let local = Transform::from_translation(Vec3::new(0.0, 1.62, 0.0));
        let eye = world
            .spawn((
                Transform::default(),
                Attachment {
                    parent: body,
                    local,
                },
                Eye {},
            ))
            .expect("eye");
        eye_pitch(&mut world);
        propagate_transforms(&mut world);
        let attachment = *world.get::<Attachment>(eye).expect("attachment");
        assert_eq!(attachment.local.translation, local.translation, "kept");
        assert_eq!(attachment.local.rotation, eye_rotation(view));
        let placed = *world.get::<Transform>(eye).expect("transform");
        assert!(
            placed
                .translation
                .abs_diff_eq(Vec3::new(1.0, 1.62, -2.0), 1e-6),
            "{placed:?}"
        );
        assert!(
            placed.rotation.abs_diff_eq(view.rotation(), 1e-6),
            "the eye looks along the view: {:?} {:?}",
            placed.rotation,
            view.rotation()
        );
        assert!(placed.forward().abs_diff_eq(view.forward(), 1e-6));
    }

    #[test]
    fn only_marked_children_of_a_view_turn() {
        let mut world = world();
        let viewer = world.spawn(ViewAngles::new(0.0, 45.0)).expect("viewer");
        let blind = world.spawn(Transform::default()).expect("no view");
        let tilt = Quat::from_rotation_z(0.3);
        let attached = |parent| Attachment {
            parent,
            local: Transform::from_rotation(tilt),
        };
        let unmarked = world.spawn(attached(viewer)).expect("unmarked");
        let orphan = world.spawn((attached(blind), Eye {})).expect("orphan");
        let marked = world.spawn((attached(viewer), Eye {})).expect("marked");
        eye_pitch(&mut world);
        let rotation = |entity| world.get::<Attachment>(entity).map(|a| a.local.rotation);
        assert_eq!(rotation(unmarked), Some(tilt), "not an eye");
        assert_eq!(rotation(orphan), Some(tilt), "its parent has no view");
        assert_eq!(
            rotation(marked),
            Some(Quat::from_rotation_x(45.0_f32.to_radians()))
        );
    }

    #[test]
    fn the_marker_reads_from_ron_and_is_empty_in_json() {
        let eye: Eye = ferro_core::from_ron("()", "prefabs/player.ron").expect("marker");
        assert_eq!(eye, Eye {});
        assert_eq!(serde_json::to_string(&eye).expect("json"), "{}");
    }
}
