//! Component storage: one sparse set per component type, with dense rows kept sorted by entity
//! index so that every iteration is in entity order (ADR-0010).
//!
//! The sparse index lives outside the `RefCell` of the values: presence checks (filters,
//! `Option`, driver choice) never take a borrow, and only `&mut World` can change it.
//!
//! A type that no entity ever had has no column; queries over it borrow it in
//! [`AbsentBorrows`] instead, so that conflicting borrows panic in both cases. Columns are
//! created only through `&mut World`, which no live borrow allows, so a type is never
//! borrowed in both places at once.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::component::Component;
use crate::entity::Entity;

/// Value of an [`AbsentBorrows`] entry for a type borrowed for writing.
const WRITING: isize = -1;

/// Borrows of component types that have no column yet: per type, the number of readers or
/// [`WRITING`] (the same rule as a `RefCell`).
#[derive(Debug, Default)]
pub(crate) struct AbsentBorrows {
    state: RefCell<BTreeMap<TypeId, isize>>,
}

impl AbsentBorrows {
    /// A shared borrow of the type, or `None` if it is borrowed for writing.
    pub(crate) fn read(&self, type_id: TypeId) -> Option<AbsentBorrow<'_>> {
        let mut state = self.state.borrow_mut();
        let count = state.entry(type_id).or_insert(0);
        if *count == WRITING {
            return None;
        }
        *count += 1;
        Some(AbsentBorrow {
            borrows: self,
            type_id,
        })
    }

    /// An exclusive borrow of the type, or `None` if it is borrowed at all.
    pub(crate) fn write(&self, type_id: TypeId) -> Option<AbsentBorrow<'_>> {
        let mut state = self.state.borrow_mut();
        let count = state.entry(type_id).or_insert(0);
        if *count != 0 {
            return None;
        }
        *count = WRITING;
        Some(AbsentBorrow {
            borrows: self,
            type_id,
        })
    }
}

/// A borrow of a component type without a column, held by a query and released when dropped.
#[derive(Debug)]
pub(crate) struct AbsentBorrow<'w> {
    borrows: &'w AbsentBorrows,
    type_id: TypeId,
}

impl Drop for AbsentBorrow<'_> {
    fn drop(&mut self) {
        let mut state = self.borrows.state.borrow_mut();
        if let Some(count) = state.get_mut(&self.type_id) {
            if *count == WRITING || *count == 1 {
                state.remove(&self.type_id);
            } else {
                *count -= 1;
            }
        }
    }
}

/// The set of entities that have one component type: entity index → dense row, and the rows'
/// entities in increasing index order. Queries use it to check presence without borrowing
/// the component values.
#[derive(Debug, Default)]
pub struct SparseIndex {
    /// `sparse[entity.index]` is the row of the entity, if it has the component.
    sparse: Vec<Option<u32>>,
    /// Entity of each row, sorted by index (one generation per index at a time).
    dense: Vec<Entity>,
}

impl SparseIndex {
    /// An empty index.
    pub(crate) const fn new() -> Self {
        Self {
            sparse: Vec::new(),
            dense: Vec::new(),
        }
    }

    /// Row of `entity`, if it is in this set (same index and generation).
    pub(crate) fn row(&self, entity: Entity) -> Option<usize> {
        let row = (*self.sparse.get(entity.index() as usize)?)? as usize;
        (self.dense.get(row) == Some(&entity)).then_some(row)
    }

    /// Whether `entity` is in the set.
    pub fn contains(&self, entity: Entity) -> bool {
        self.row(entity).is_some()
    }

    /// Number of entities in the set.
    pub fn len(&self) -> usize {
        self.dense.len()
    }

    /// True if no entity is in the set.
    pub fn is_empty(&self) -> bool {
        self.dense.is_empty()
    }

    /// Entities of the set in increasing index order.
    pub fn entities(&self) -> &[Entity] {
        &self.dense
    }

    /// Row where `entity` belongs to keep the rows sorted.
    fn insertion_row(&self, entity: Entity) -> usize {
        self.dense
            .partition_point(|other| other.index() < entity.index())
    }

    /// Inserts `entity` at `row` and shifts the following rows.
    fn insert(&mut self, entity: Entity, row: usize) {
        let slot = entity.index() as usize;
        if self.sparse.len() <= slot {
            self.sparse.resize(slot + 1, None);
        }
        self.dense.insert(row, entity);
        self.renumber_from(row);
    }

    /// Removes the entity at `row` and shifts the following rows.
    fn remove(&mut self, row: usize) {
        let entity = self.dense.remove(row);
        self.sparse[entity.index() as usize] = None;
        self.renumber_from(row);
    }

    /// Rewrites the sparse entries of rows `row..` after a shift. Rows fit in `u32` because
    /// there is at most one row per entity index.
    fn renumber_from(&mut self, row: usize) {
        for (offset, entity) in self.dense[row..].iter().enumerate() {
            self.sparse[entity.index() as usize] = Some((row + offset) as u32);
        }
    }
}

/// Storage of one component type: the sparse index and the values in the same row order.
#[derive(Debug)]
pub(crate) struct Column<T> {
    /// Which entities have the component, and in which row.
    pub(crate) index: SparseIndex,
    /// Values, row by row; borrowed at runtime by queries and `World::get`.
    pub(crate) values: RefCell<Vec<T>>,
}

impl<T: Component> Column<T> {
    fn new() -> Self {
        Self {
            index: SparseIndex::new(),
            values: RefCell::new(Vec::new()),
        }
    }

    /// Inserts or replaces the value of `entity`; returns the previous value.
    pub(crate) fn insert(&mut self, entity: Entity, value: T) -> Option<T> {
        let values = self.values.get_mut();
        if let Some(row) = self.index.row(entity) {
            return Some(std::mem::replace(&mut values[row], value));
        }
        let row = self.index.insertion_row(entity);
        self.index.insert(entity, row);
        values.insert(row, value);
        None
    }

    /// Removes the value of `entity`.
    pub(crate) fn remove(&mut self, entity: Entity) -> Option<T> {
        let row = self.index.row(entity)?;
        self.index.remove(row);
        Some(self.values.get_mut().remove(row))
    }

    /// The value of `entity`, through `&mut` (no runtime borrow).
    pub(crate) fn get_mut(&mut self, entity: Entity) -> Option<&mut T> {
        let row = self.index.row(entity)?;
        self.values.get_mut().get_mut(row)
    }
}

/// Type-erased operations on a column, for despawn and counts.
pub(crate) trait AnyColumn: Any + Send {
    /// Drops the component of `entity`, if any.
    fn remove_entity(&mut self, entity: Entity) -> bool;
}

impl<T: Component> AnyColumn for Column<T> {
    fn remove_entity(&mut self, entity: Entity) -> bool {
        self.remove(entity).is_some()
    }
}

/// All columns, in creation order, found by type, and the borrows of types without one.
#[derive(Default)]
pub(crate) struct Columns {
    by_type: BTreeMap<TypeId, usize>,
    columns: Vec<Box<dyn AnyColumn>>,
    absent: AbsentBorrows,
}

impl Columns {
    /// Borrows of the component types that have no column.
    pub(crate) fn absent(&self) -> &AbsentBorrows {
        &self.absent
    }

    /// The column of `T`, if one was created.
    pub(crate) fn get<T: Component>(&self) -> Option<&Column<T>> {
        let position = *self.by_type.get(&TypeId::of::<T>())?;
        let column: &dyn Any = self.columns[position].as_ref();
        column.downcast_ref::<Column<T>>()
    }

    /// The column of `T`, mutably, if one was created.
    pub(crate) fn get_mut<T: Component>(&mut self) -> Option<&mut Column<T>> {
        let position = *self.by_type.get(&TypeId::of::<T>())?;
        let column: &mut dyn Any = self.columns[position].as_mut();
        column.downcast_mut::<Column<T>>()
    }

    /// The column of `T`, created on first use.
    pub(crate) fn get_or_create<T: Component>(&mut self) -> &mut Column<T> {
        let position = match self.by_type.get(&TypeId::of::<T>()) {
            Some(&position) => position,
            None => {
                self.columns.push(Box::new(Column::<T>::new()));
                let position = self.columns.len() - 1;
                self.by_type.insert(TypeId::of::<T>(), position);
                position
            }
        };
        let column: &mut dyn Any = self.columns[position].as_mut();
        column
            .downcast_mut::<Column<T>>()
            .expect("the column registered for a type stores that type")
    }

    /// Every column, in creation order.
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Box<dyn AnyColumn>> {
        self.columns.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;

    use super::{AbsentBorrows, Column, SparseIndex};
    use crate::entity::Entity;
    use crate::test_util::{Health, Position};

    #[test]
    fn absent_borrows_follow_the_refcell_rule() {
        let borrows = AbsentBorrows::default();
        let health = TypeId::of::<Health>();
        let first = borrows.read(health).expect("read");
        let second = borrows.read(health).expect("two readers");
        assert!(borrows.write(health).is_none(), "no writer while reading");
        let other = borrows.write(TypeId::of::<Position>()).expect("other type");
        drop((first, second));
        let writer = borrows.write(health).expect("free again");
        assert!(borrows.read(health).is_none(), "no reader while writing");
        assert!(borrows.write(health).is_none(), "one writer at a time");
        drop((writer, other));
        assert!(borrows.read(health).is_some());
        assert!(
            borrows.state.borrow().is_empty(),
            "released borrows leave nothing"
        );
    }

    fn e(index: u32) -> Entity {
        Entity::from_raw(index, 0)
    }

    #[test]
    fn rows_stay_sorted_by_entity_index_whatever_the_insertion_order() {
        let mut column = Column::<Health>::new();
        for index in [5, 1, 9, 3, 7] {
            column.insert(e(index), Health::new(index as i32));
        }
        assert_eq!(column.index.entities(), [e(1), e(3), e(5), e(7), e(9)]);
        let values: Vec<i32> = column.values.borrow().iter().map(|h| h.current).collect();
        assert_eq!(values, [1, 3, 5, 7, 9]);
        assert_eq!(column.remove(e(3)).map(|h| h.current), Some(3));
        assert_eq!(column.remove(e(3)), None);
        assert_eq!(column.index.entities(), [e(1), e(5), e(7), e(9)]);
        for (row, entity) in column.index.entities().iter().enumerate() {
            assert_eq!(column.index.row(*entity), Some(row));
        }
        assert_eq!(
            column.insert(e(5), Health::new(50)).map(|h| h.current),
            Some(5)
        );
        assert_eq!(column.get_mut(e(5)).map(|h| h.current), Some(50));
    }

    #[test]
    fn rows_check_the_generation() {
        let mut index = SparseIndex::new();
        index.insert(Entity::from_raw(2, 1), 0);
        assert_eq!(index.row(Entity::from_raw(2, 1)), Some(0));
        assert_eq!(index.row(Entity::from_raw(2, 0)), None, "stale generation");
        assert_eq!(
            index.row(Entity::from_raw(40, 0)),
            None,
            "beyond the sparse array"
        );
        assert_eq!(index.len(), 1);
    }
}
