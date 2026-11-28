//! Deterministic entity allocator (ADR-0010): new slots in increasing order, freed slots
//! reused first-in first-out with a higher generation, exhausted slots retired.

use std::collections::VecDeque;
use std::iter::Enumerate;
use std::slice;

use crate::entity::Entity;

/// Most slots a world restored from a snapshot may have (2²⁴): far more than a game uses, and a
/// guard against a mistyped `slots` making the allocator take gigabytes.
pub(crate) const MAX_RESTORED_SLOTS: usize = 1 << 24;

/// State of one slot.
#[derive(Debug, Clone, Copy)]
struct Slot {
    /// Generation of the current (or next) occupant.
    generation: u32,
    /// Whether an entity currently lives in the slot.
    alive: bool,
}

/// Hands out entity handles; the same sequence of spawns and despawns always yields the same
/// handles.
#[derive(Debug, Clone, Default)]
pub(crate) struct Entities {
    slots: Vec<Slot>,
    /// Freed slots, oldest first.
    free: VecDeque<u32>,
    alive: usize,
}

impl Entities {
    /// A new live entity: the oldest freed slot, or a new slot.
    ///
    /// # Panics
    ///
    /// If all 2³² slots are in use or retired.
    pub(crate) fn alloc(&mut self) -> Entity {
        self.alive += 1;
        if let Some(index) = self.free.pop_front() {
            let slot = &mut self.slots[index as usize];
            slot.alive = true;
            return Entity::from_raw(index, slot.generation);
        }
        let index = u32::try_from(self.slots.len())
            .expect("entity limit reached: all 2^32 entity slots are in use or retired");
        self.slots.push(Slot {
            generation: 0,
            alive: true,
        });
        Entity::from_raw(index, 0)
    }

    /// Frees `entity`; false if it was not alive. The slot is reused later with the next
    /// generation, or retired forever if its generation is exhausted.
    pub(crate) fn free(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        let index = entity.index();
        let slot = &mut self.slots[index as usize];
        slot.alive = false;
        self.alive -= 1;
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push_back(index);
        }
        true
    }

    /// Whether `entity` is alive (right slot and generation).
    pub(crate) fn is_alive(&self, entity: Entity) -> bool {
        self.slots
            .get(entity.index() as usize)
            .is_some_and(|slot| slot.alive && slot.generation == entity.generation())
    }

    /// Number of live entities.
    pub(crate) fn len(&self) -> usize {
        self.alive
    }

    /// Live entities in increasing index order.
    pub(crate) fn iter(&self) -> AliveEntities<'_> {
        AliveEntities {
            slots: self.slots.iter().enumerate(),
        }
    }

    /// Number of slots ever used (live, free or retired): the index of the next new slot.
    pub(crate) fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// The handles the next spawns reuse, in order (oldest freed slot first, with its next
    /// generation). Dead slots that are not listed are retired.
    pub(crate) fn free_handles(&self) -> impl Iterator<Item = Entity> + '_ {
        self.free
            .iter()
            .map(|&index| Entity::from_raw(index, self.slots[index as usize].generation))
    }

    /// The allocator of a snapshot (ADR-0092): `slots` slots, the `live` entities alive in
    /// theirs, the `free` handles reused next in that order, and every other slot retired.
    /// Fails, saying why, when the parts contradict each other.
    pub(crate) fn from_parts(live: &[Entity], free: &[Entity], slots: u64) -> Result<Self, String> {
        let count = usize::try_from(slots)
            .ok()
            .filter(|&count| count <= MAX_RESTORED_SLOTS)
            .ok_or_else(|| {
                format!(
                    "{slots} slots is more than the {MAX_RESTORED_SLOTS} a restored world may \
                     have"
                )
            })?;
        let mut state: Vec<Option<Slot>> = vec![None; count];
        for &entity in live {
            let slot = state.get_mut(entity.index() as usize).ok_or_else(|| {
                format!("live entity {entity} is beyond the {count} slots ever used")
            })?;
            if slot.is_some() {
                return Err(format!(
                    "slot {} holds two live entities (another one besides {entity})",
                    entity.index()
                ));
            }
            *slot = Some(Slot {
                generation: entity.generation(),
                alive: true,
            });
        }
        let mut queue = VecDeque::with_capacity(free.len());
        for &handle in free {
            let slot = state.get_mut(handle.index() as usize).ok_or_else(|| {
                format!("free handle {handle} is beyond the {count} slots ever used")
            })?;
            match slot {
                Some(Slot { alive: true, .. }) => {
                    return Err(format!(
                        "free handle {handle} names the slot of a live entity"
                    ));
                }
                Some(_) => {
                    return Err(format!(
                        "slot {} is listed twice in the free list",
                        handle.index()
                    ));
                }
                None => {
                    *slot = Some(Slot {
                        generation: handle.generation(),
                        alive: false,
                    });
                }
            }
            queue.push_back(handle.index());
        }
        // Slots neither live nor free were retired: their generation is exhausted.
        let slots = state
            .into_iter()
            .map(|slot| {
                slot.unwrap_or(Slot {
                    generation: u32::MAX,
                    alive: false,
                })
            })
            .collect();
        Ok(Self {
            slots,
            free: queue,
            alive: live.len(),
        })
    }

    /// Test hook: moves a slot to `generation` (to test exhaustion without 2³² spawns).
    #[cfg(test)]
    pub(crate) fn set_generation(&mut self, index: u32, generation: u32) {
        self.slots[index as usize].generation = generation;
    }
}

/// Iterator over live entities in increasing index order.
#[derive(Debug, Clone)]
pub(crate) struct AliveEntities<'a> {
    slots: Enumerate<slice::Iter<'a, Slot>>,
}

impl Iterator for AliveEntities<'_> {
    type Item = Entity;

    fn next(&mut self) -> Option<Entity> {
        self.slots.find_map(|(index, slot)| {
            slot.alive
                .then(|| Entity::from_raw(index as u32, slot.generation))
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.slots.size_hint().1)
    }
}

#[cfg(test)]
mod tests {
    use super::Entities;
    use crate::entity::Entity;

    #[test]
    fn new_slots_in_order_and_freed_slots_reused_fifo() {
        let mut entities = Entities::default();
        let e: Vec<Entity> = (0..4).map(|_| entities.alloc()).collect();
        assert_eq!(
            e,
            (0..4).map(|i| Entity::from_raw(i, 0)).collect::<Vec<_>>()
        );
        assert!(entities.free(e[2]));
        assert!(entities.free(e[0]));
        assert!(!entities.free(e[0]), "double free is refused");
        assert_eq!(entities.len(), 2);
        assert_eq!(
            entities.free_handles().collect::<Vec<_>>(),
            [Entity::from_raw(2, 1), Entity::from_raw(0, 1)],
            "the next spawns, in order"
        );
        assert_eq!(entities.slot_count(), 4);
        // Oldest freed slot first, with the next generation.
        assert_eq!(entities.alloc(), Entity::from_raw(2, 1));
        assert_eq!(entities.alloc(), Entity::from_raw(0, 1));
        assert_eq!(entities.alloc(), Entity::from_raw(4, 0));
        assert_eq!(
            entities.iter().collect::<Vec<_>>(),
            [
                Entity::from_raw(0, 1),
                Entity::from_raw(1, 0),
                Entity::from_raw(2, 1),
                Entity::from_raw(3, 0),
                Entity::from_raw(4, 0),
            ]
        );
    }

    #[test]
    fn stale_handles_never_alias_live_entities() {
        let mut entities = Entities::default();
        let old = entities.alloc();
        entities.free(old);
        let new = entities.alloc();
        assert_eq!(new.index(), old.index());
        assert!(entities.is_alive(new));
        assert!(!entities.is_alive(old), "stale handle");
        assert!(
            !entities.free(old),
            "a stale handle cannot free the new entity"
        );
        assert!(entities.is_alive(new));
        assert!(!entities.is_alive(Entity::from_raw(99, 0)), "unknown slot");
    }

    #[test]
    fn exhausted_slots_are_retired() {
        let mut entities = Entities::default();
        let first = entities.alloc();
        entities.set_generation(first.index(), u32::MAX);
        let last = Entity::from_raw(first.index(), u32::MAX);
        assert!(entities.is_alive(last));
        assert!(entities.free(last));
        // The slot is never reused: a handle with the wrapped generation cannot exist.
        assert_eq!(entities.free_handles().count(), 0, "retired, not free");
        let next = entities.alloc();
        assert_eq!(next, Entity::from_raw(1, 0));
        assert!(!entities.is_alive(Entity::from_raw(0, 0)));
        assert_eq!(entities.iter().collect::<Vec<_>>(), [next]);
    }
}
