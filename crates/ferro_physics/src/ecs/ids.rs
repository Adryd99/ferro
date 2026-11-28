//! The fixed mapping between entities and physics body ids (ADR-0042).

use ferro_ecs::Entity;

/// The body id of `entity`: its index in the high 32 bits, its generation in the low 32 bits.
/// The mapping needs no table, is the same in every run and after a restore, and ascending ids
/// are entity order (ADR-0010), so everything the physics lists by id comes in entity order.
pub const fn body_id(entity: Entity) -> u64 {
    ((entity.index() as u64) << 32) | entity.generation() as u64
}

/// The entity of body `id` (the inverse of [`body_id`]); it may no longer be alive.
pub const fn body_entity(id: u64) -> Entity {
    Entity::from_raw((id >> 32) as u32, id as u32)
}

#[cfg(test)]
mod tests {
    use ferro_ecs::Entity;

    use super::{body_entity, body_id};

    #[test]
    fn ids_round_trip_and_follow_entity_order() {
        let entities = [
            Entity::from_raw(0, 0),
            Entity::from_raw(0, 7),
            Entity::from_raw(1, 0),
            Entity::from_raw(2, u32::MAX),
            Entity::from_raw(u32::MAX, 3),
        ];
        for entity in entities {
            assert_eq!(body_entity(body_id(entity)), entity);
        }
        let ids: Vec<u64> = entities.iter().map(|e| body_id(*e)).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted, "ascending ids are entity order");
        assert_eq!(body_id(Entity::from_raw(3, 1)), (3 << 32) | 1);
        // A stale handle and the entity that reuses its slot have different bodies.
        assert_ne!(
            body_id(Entity::from_raw(4, 0)),
            body_id(Entity::from_raw(4, 1))
        );
    }
}
