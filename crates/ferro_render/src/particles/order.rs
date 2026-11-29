//! The draw order of the transparent pass (ADR-0151): the `Transparent` mesh instances and the
//! particle emitters in one list, farthest first. Pure CPU code.

use std::ops::Range;

use crate::draw::Batch;

/// One draw of the transparent pass, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TransparentItem {
    /// The instances `instances` (a part of batch `batch` of the plan's transparent list).
    Meshes { batch: usize, instances: Range<u32> },
    /// Emitter draw `index` of the frame's particles (in their sorted order).
    Emitter(usize),
}

/// Merges `batches` (farthest first; `distances[i]` is the distance of the plan's transparent
/// instance `first + i`) with the emitters at `emitters` (farthest first) into `items`. At equal
/// distances meshes come first; a batch is split where an emitter falls between its instances.
pub(crate) fn merge_into(
    items: &mut Vec<TransparentItem>,
    batches: &[Batch],
    distances: &[f32],
    emitters: &[f32],
) {
    items.clear();
    let first = batches.first().map_or(0, |batch| batch.instances.start);
    let mut next = 0;
    for (index, batch) in batches.iter().enumerate() {
        let mut start = batch.instances.start;
        for instance in batch.instances.clone() {
            let distance = distances
                .get((instance - first) as usize)
                .copied()
                .unwrap_or(f32::NEG_INFINITY);
            while next < emitters.len() && emitters[next] > distance {
                if start < instance {
                    items.push(TransparentItem::Meshes {
                        batch: index,
                        instances: start..instance,
                    });
                    start = instance;
                }
                items.push(TransparentItem::Emitter(next));
                next += 1;
            }
        }
        if start < batch.instances.end {
            items.push(TransparentItem::Meshes {
                batch: index,
                instances: start..batch.instances.end,
            });
        }
    }
    items.extend((next..emitters.len()).map(TransparentItem::Emitter));
}

#[cfg(test)]
mod tests {
    use super::{TransparentItem, merge_into};
    use crate::draw::Batch;
    use crate::handle::{MaterialHandle, MeshHandle};
    use crate::material::MaterialModel;

    fn batch(instances: std::ops::Range<u32>) -> Batch {
        Batch {
            model: MaterialModel::Transparent,
            mirrored: false,
            material: MaterialHandle::new(0),
            mesh: MeshHandle::new(0),
            instances,
        }
    }

    fn merge(batches: &[Batch], distances: &[f32], emitters: &[f32]) -> Vec<TransparentItem> {
        let mut items = vec![TransparentItem::Emitter(99)];
        merge_into(&mut items, batches, distances, emitters);
        items
    }

    #[test]
    fn emitters_fall_between_meshes_by_distance() {
        use TransparentItem::{Emitter, Meshes};
        // The transparent instances start at 4 in the plan (after the opaque ones).
        let batches = [batch(4..7), batch(7..8)];
        let distances = [30.0, 20.0, 10.0, 5.0];
        assert_eq!(
            merge(&batches, &distances, &[40.0, 20.0, 15.0, 1.0]),
            [
                Emitter(0),
                Meshes {
                    batch: 0,
                    instances: 4..6
                },
                Emitter(1),
                Emitter(2),
                Meshes {
                    batch: 0,
                    instances: 6..7
                },
                Meshes {
                    batch: 1,
                    instances: 7..8
                },
                Emitter(3),
            ],
            "an emitter at the distance of a mesh draws after it; batches split around emitters"
        );
        assert_eq!(
            merge(&batches, &distances, &[]),
            [
                Meshes {
                    batch: 0,
                    instances: 4..7
                },
                Meshes {
                    batch: 1,
                    instances: 7..8
                }
            ],
            "without particles the batches stay whole"
        );
        assert_eq!(merge(&[], &[], &[3.0, 2.0]), [Emitter(0), Emitter(1)]);
        assert!(merge(&[], &[], &[]).is_empty());
    }
}
