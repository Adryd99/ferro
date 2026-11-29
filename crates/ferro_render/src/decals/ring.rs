//! The ring of bullet holes (design §6, ADR-0153): a fixed number of decals in the order they
//! were made, the oldest overwritten by the next one.

use std::collections::VecDeque;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::desc::DecalDesc;
use crate::error::RenderError;

/// Bullet holes a [`DecalRing`] holds by default (design §6).
pub const DEFAULT_BULLET_HOLES: usize = 256;
/// Largest capacity of a [`DecalRing`] in a scene.
pub const MAX_BULLET_HOLES: usize = 1024;

/// The bullet holes of a scene (design §6, ADR-0153): at most [`Self::capacity`] decals in the
/// order they were added; adding one to a full ring overwrites the oldest. They are drawn in
/// that order, after the scene's static decals, so a new hole covers the older ones.
///
/// The caller keeps the ring between frames (in a game, presentation state filled from the
/// shots: never simulated state, ADR-0007) and puts it in every [`crate::RenderScene`].
///
/// ```
/// use ferro_render::decals::{DecalDesc, DecalRing};
///
/// let mut holes = DecalRing::new(2);
/// for start_time in [1.0, 2.0, 3.0] {
///     holes.push(DecalDesc { start_time, ..DecalDesc::default() });
/// }
/// let times: Vec<f64> = holes.iter().map(|hole| hole.start_time).collect();
/// assert_eq!(times, [2.0, 3.0], "the first hole was overwritten");
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecalRing {
    /// Most decals the ring holds.
    capacity: usize,
    /// The decals from the oldest to the newest.
    #[serde(default)]
    decals: VecDeque<DecalDesc>,
}

impl Default for DecalRing {
    /// An empty ring of [`DEFAULT_BULLET_HOLES`] decals.
    fn default() -> Self {
        Self::new(DEFAULT_BULLET_HOLES)
    }
}

impl DecalRing {
    /// An empty ring of `capacity` decals (a scene accepts 1 to [`MAX_BULLET_HOLES`]; a ring of
    /// 0 drops every decal it is given). It allocates nothing until the first decal, so every
    /// `RenderScene::default()` stays free.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            decals: VecDeque::new(),
        }
    }

    /// Most decals the ring holds.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Decals in the ring.
    pub fn len(&self) -> usize {
        self.decals.len()
    }

    /// Whether the ring holds no decal.
    pub fn is_empty(&self) -> bool {
        self.decals.is_empty()
    }

    /// Adds `decal` as the newest; if the ring was full, the oldest leaves it and is returned.
    pub fn push(&mut self, decal: DecalDesc) -> Option<DecalDesc> {
        if self.capacity == 0 {
            return Some(decal);
        }
        let mut overwritten = None;
        while self.decals.len() >= self.capacity {
            overwritten = self.decals.pop_front();
        }
        self.decals.push_back(decal);
        overwritten
    }

    /// Removes every decal (a new round), keeping the capacity.
    pub fn clear(&mut self) {
        self.decals.clear();
    }

    /// The decals from the oldest to the newest: their drawing order.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &DecalDesc> + ExactSizeIterator {
        self.decals.iter()
    }

    /// The most recent decal.
    pub fn newest(&self) -> Option<&DecalDesc> {
        self.decals.back()
    }

    /// Checks the capacity, the count and every decal; errors name the field under
    /// `bullet_holes`.
    pub(crate) fn validate(&self) -> Result<(), RenderError> {
        if !(1..=MAX_BULLET_HOLES).contains(&self.capacity) {
            return Err(RenderError::InvalidScene {
                field: "bullet_holes.capacity".to_owned(),
                expected: format!("1 to {MAX_BULLET_HOLES} decals (ADR-0153)"),
                found: self.capacity.to_string(),
            });
        }
        if self.decals.len() > self.capacity {
            return Err(RenderError::InvalidScene {
                field: "bullet_holes.decals".to_owned(),
                expected: format!("at most the capacity, {} decals", self.capacity),
                found: format!("{} decals", self.decals.len()),
            });
        }
        for (index, decal) in self.decals.iter().enumerate() {
            decal.validate(&|| format!("bullet_holes.decals[{index}]"))?;
        }
        Ok(())
    }
}

/// Whether `ring` is the default one: empty, of the default capacity (scenes omit it).
pub(crate) fn is_default(ring: &DecalRing) -> bool {
    ring.is_empty() && ring.capacity == DEFAULT_BULLET_HOLES
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_BULLET_HOLES, DecalRing, MAX_BULLET_HOLES, is_default};
    use crate::decals::DecalDesc;
    use crate::error::RenderError;

    fn hole(start_time: f64) -> DecalDesc {
        DecalDesc {
            start_time,
            ..DecalDesc::default()
        }
    }

    fn times(ring: &DecalRing) -> Vec<f64> {
        ring.iter().map(|decal| decal.start_time).collect()
    }

    #[test]
    fn a_full_ring_overwrites_its_oldest_decal_in_order() {
        let mut ring = DecalRing::default();
        assert_eq!(ring.capacity(), DEFAULT_BULLET_HOLES);
        assert_eq!(DEFAULT_BULLET_HOLES, 256, "design §6");
        assert_eq!(
            ring.decals.capacity(),
            0,
            "an empty ring allocates nothing: scenes build one every frame"
        );
        for index in 0..DEFAULT_BULLET_HOLES {
            assert_eq!(ring.push(hole(index as f64)), None);
        }
        assert_eq!(ring.len(), 256);
        // Four more: the four oldest leave, one by one, in the order they came.
        for index in 256..260 {
            let gone = ring.push(hole(index as f64)).expect("full");
            assert_eq!(gone.start_time, (index - 256) as f64);
        }
        let expected: Vec<f64> = (4..260).map(|index| index as f64).collect();
        assert_eq!(times(&ring), expected);
        assert_eq!(ring.newest().map(|decal| decal.start_time), Some(259.0));
        assert_eq!(ring.iter().len(), 256);
        assert_eq!(
            ring.iter().next_back().map(|decal| decal.start_time),
            Some(259.0)
        );
        ring.clear();
        assert!(ring.is_empty() && ring.capacity() == 256);
        let mut none = DecalRing::new(0);
        assert_eq!(none.push(hole(1.0)), Some(hole(1.0)), "nowhere to keep it");
        assert!(none.is_empty());
    }

    #[test]
    fn rings_are_checked_and_round_trip_through_json() {
        let mut ring = DecalRing::new(3);
        ring.push(hole(1.0));
        ring.push(hole(2.0));
        assert!(ring.validate().is_ok());
        let json = serde_json::to_string(&ring).expect("json");
        let back: DecalRing = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, ring);
        assert!(is_default(&DecalRing::default()) && !is_default(&ring));
        let field = |ring: &DecalRing| match ring.validate() {
            Err(RenderError::InvalidScene { field, .. }) => field,
            other => panic!("expected an invalid ring, got {other:?}"),
        };
        assert_eq!(field(&DecalRing::new(0)), "bullet_holes.capacity");
        assert_eq!(
            field(&DecalRing::new(MAX_BULLET_HOLES + 1)),
            "bullet_holes.capacity"
        );
        let crowded: DecalRing = serde_json::from_str(
            r#"{"capacity": 1, "decals": [{"start_time": 1.0}, {"start_time": 2.0}]}"#,
        )
        .expect("parse");
        assert_eq!(field(&crowded), "bullet_holes.decals");
        ring.push(DecalDesc {
            opacity: 2.0,
            ..hole(3.0)
        });
        assert_eq!(field(&ring), "bullet_holes.decals[2].opacity");
    }
}
