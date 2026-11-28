//! Children that follow their parent (ADR-0095): the [`Attachment`] component and the
//! [`propagate_transforms`] system. Every `Transform` is in world space; an attached entity's
//! is recomputed from its parent's every tick.

use std::collections::BTreeMap;

use ferro_core::Transform;
use ferro_ecs::{Component, Entity, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Attaches an entity to a parent: the child's world transform is the parent's composed with
/// `local` (`parent.mul_transform(&local)`). Scene children (`bot_1/weapon`) get one; move a
/// child relative to its parent by changing `local`.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    /// The parent entity.
    pub parent: Entity,
    /// The child's transform in the parent's space.
    #[serde(default)]
    pub local: Transform,
}

/// Recomputes the world `Transform` of every attached entity from its parent's (the first
/// system of `PostUpdate` in an app with scene content). Parents are resolved before their
/// children whatever the entity order; a root without a `Transform` counts as the identity.
/// A child whose parent is dead, or that is part of an attachment cycle, keeps its transform.
pub fn propagate_transforms(world: &mut World) {
    let links: BTreeMap<Entity, Attachment> = {
        let mut query = world.query::<&Attachment>();
        query.iter().map(|(entity, link)| (entity, *link)).collect()
    };
    if links.is_empty() {
        return;
    }
    let mut resolved: BTreeMap<Entity, Transform> = BTreeMap::new();
    for &entity in links.keys() {
        if resolved.contains_key(&entity) {
            continue;
        }
        let Some((chain, base)) = chain_to_base(world, &links, &resolved, entity) else {
            continue;
        };
        let mut current = base;
        for link in chain.iter().rev() {
            let Some(attachment) = links.get(link) else {
                break;
            };
            current = current.mul_transform(&attachment.local);
            resolved.insert(*link, current);
        }
    }
    for (entity, transform) in resolved {
        match world.get_mut::<Transform>(entity) {
            Some(slot) => *slot = transform,
            None => {
                // Alive (it has an Attachment), so the insert cannot fail.
                let _ = world.insert(entity, transform);
            }
        }
    }
}

/// The attached entities from `entity` up to (excluding) the first ancestor whose world
/// transform is known, and that transform; `None` for a dead parent or a cycle.
fn chain_to_base(
    world: &World,
    links: &BTreeMap<Entity, Attachment>,
    resolved: &BTreeMap<Entity, Transform>,
    entity: Entity,
) -> Option<(Vec<Entity>, Transform)> {
    let mut chain = vec![entity];
    let mut current = entity;
    loop {
        let parent = links.get(&current)?.parent;
        if let Some(known) = resolved.get(&parent) {
            return Some((chain, *known));
        }
        if !links.contains_key(&parent) {
            if !world.is_alive(parent) {
                return None;
            }
            let root = world
                .get::<Transform>(parent)
                .map_or(Transform::IDENTITY, |transform| *transform);
            return Some((chain, root));
        }
        if chain.contains(&parent) {
            return None;
        }
        chain.push(parent);
        current = parent;
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::Vec3;
    use ferro_ecs::World;

    use super::{Attachment, propagate_transforms};

    fn at(x: f32, y: f32, z: f32) -> Transform {
        Transform::from_translation(Vec3::new(x, y, z))
    }

    #[test]
    fn children_follow_their_parents_whatever_the_entity_order() {
        let mut world = World::new();
        // The grandchild is spawned first: its parent comes later in entity order.
        let grandchild = world.spawn(Transform::IDENTITY).expect("spawn");
        let root = world
            .spawn(Transform::from_yaw_degrees(90.0).with_scale(Vec3::splat(2.0)))
            .expect("spawn");
        let child = world.spawn(Transform::IDENTITY).expect("spawn");
        world
            .insert(
                child,
                Attachment {
                    parent: root,
                    local: at(1.0, 0.0, 0.0),
                },
            )
            .expect("attach");
        world
            .insert(
                grandchild,
                Attachment {
                    parent: child,
                    local: at(0.0, 1.0, 0.0),
                },
            )
            .expect("attach");
        propagate_transforms(&mut world);
        let child_world = *world.get::<Transform>(child).expect("transform");
        // Yaw 90 turns +X into -Z; scale 2 doubles the offset.
        assert!(
            child_world
                .translation
                .abs_diff_eq(Vec3::new(0.0, 0.0, -2.0), 1e-5)
        );
        assert_eq!(child_world.scale, Vec3::splat(2.0));
        let grandchild_world = *world.get::<Transform>(grandchild).expect("transform");
        assert!(
            grandchild_world
                .translation
                .abs_diff_eq(Vec3::new(0.0, 2.0, -2.0), 1e-5)
        );
        // Moving the root moves the whole chain on the next propagation.
        world.get_mut::<Transform>(root).expect("root").translation = Vec3::new(10.0, 0.0, 0.0);
        propagate_transforms(&mut world);
        let moved = world
            .get::<Transform>(grandchild)
            .expect("transform")
            .translation;
        assert!(moved.abs_diff_eq(Vec3::new(10.0, 2.0, -2.0), 1e-5));
    }

    #[test]
    fn roots_without_transform_dead_parents_and_cycles() {
        let mut world = World::new();
        let group = world.spawn(()).expect("spawn");
        let member = world
            .spawn(Attachment {
                parent: group,
                local: at(0.0, 0.0, 3.0),
            })
            .expect("spawn");
        let parent = world.spawn(at(5.0, 0.0, 0.0)).expect("spawn");
        let orphan = world
            .spawn((
                at(7.0, 7.0, 7.0),
                Attachment {
                    parent,
                    local: at(1.0, 0.0, 0.0),
                },
            ))
            .expect("spawn");
        let a = world.spawn(at(1.0, 1.0, 1.0)).expect("spawn");
        let b = world
            .spawn((
                at(2.0, 2.0, 2.0),
                Attachment {
                    parent: a,
                    local: Transform::IDENTITY,
                },
            ))
            .expect("spawn");
        world
            .insert(
                a,
                Attachment {
                    parent: b,
                    local: Transform::IDENTITY,
                },
            )
            .expect("cycle");
        world.despawn(parent);
        propagate_transforms(&mut world);
        assert_eq!(
            world.get::<Transform>(member).map(|t| t.translation),
            Some(Vec3::new(0.0, 0.0, 3.0)),
            "a root without Transform is the identity; the Transform is created"
        );
        assert_eq!(
            world.get::<Transform>(orphan).map(|t| t.translation),
            Some(Vec3::splat(7.0)),
            "the parent is dead: the child stays"
        );
        assert_eq!(
            world.get::<Transform>(a).map(|t| t.translation),
            Some(Vec3::splat(1.0)),
            "a cycle is left alone"
        );
        assert_eq!(
            world.get::<Transform>(b).map(|t| t.translation),
            Some(Vec3::splat(2.0))
        );
    }

    #[test]
    fn attachments_serialize_with_entity_ids() {
        let mut world = World::new();
        world.register::<Attachment>().expect("register");
        let parent = world.spawn(()).expect("spawn");
        let child = world
            .spawn(Attachment {
                parent,
                local: at(0.0, 1.5, 0.0),
            })
            .expect("spawn");
        let json = world.get_json(child, "Attachment").expect("json");
        assert_eq!(json["parent"], "0v0");
        assert_eq!(
            json["local"]["translation"],
            serde_json::json!([0.0, 1.5, 0.0])
        );
    }
}
