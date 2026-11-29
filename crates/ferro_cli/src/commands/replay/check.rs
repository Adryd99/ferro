//! The comparison of `ferro replay --check` (ADR-0122): the state hash after every tick the
//! reference has, until the first difference.

use ferro_core::{Hash64, Tick};
use ferro_ecs::World;
use serde::Serialize;

use super::reference::Reference;
use crate::output::Failure;

/// The first tick whose state differs from the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Divergence {
    /// The tick.
    pub tick: Tick,
    /// The hash of the state at that tick in the reference.
    pub expected: Hash64,
    /// The hash of the state at that tick in this replay.
    pub found: Hash64,
}

/// What the check found: `data.check` of the JSON envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckOutcome {
    /// The reference file.
    pub reference: String,
    /// Hashes in the reference.
    pub hashes: u64,
    /// Ticks compared and found identical.
    pub identical: u64,
    /// The first tick found identical.
    pub first_tick: Option<Tick>,
    /// The last tick found identical.
    pub last_tick: Option<Tick>,
    /// The first tick whose state differs, if one does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub divergence: Option<Divergence>,
}

/// A check in progress.
#[derive(Debug)]
pub struct Check {
    reference: Reference,
    outcome: CheckOutcome,
}

impl Check {
    /// A check against `reference`, before the first tick.
    pub fn new(reference: Reference) -> Self {
        let outcome = CheckOutcome {
            reference: reference.file.clone(),
            hashes: reference.count() as u64,
            identical: 0,
            first_tick: None,
            last_tick: None,
            divergence: None,
        };
        Self { reference, outcome }
    }

    /// Compares the state of `world` after `tick` with the reference, if it has that tick;
    /// `false` once the states differ (the replay should stop there).
    ///
    /// # Errors
    ///
    /// An `internal` failure if the state cannot be hashed.
    pub fn observe(&mut self, tick: Tick, world: &World) -> Result<bool, Failure> {
        let Some(expected) = self.reference.at(tick) else {
            return Ok(true);
        };
        let found = world.state_hash().map_err(|error| {
            Failure::internal(format!("cannot hash the state at tick {}: {error}", tick.0))
        })?;
        if found != expected {
            self.outcome.divergence = Some(Divergence {
                tick,
                expected,
                found,
            });
            return Ok(false);
        }
        self.outcome.identical += 1;
        self.outcome.first_tick.get_or_insert(tick);
        self.outcome.last_tick = Some(tick);
        Ok(true)
    }

    /// What the check found.
    pub fn outcome(self) -> CheckOutcome {
        self.outcome
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Hash64, Tick};
    use ferro_ecs::World;

    use super::{Check, Divergence};
    use crate::commands::replay::reference::Reference;

    #[test]
    fn identical_ticks_are_counted_until_the_first_difference() {
        let world = World::new();
        let hash = world.state_hash().expect("hash");
        let text = format!(
            "{{\"tick\":1,\"hash\":\"{hash}\"}}\n{{\"tick\":2,\"hash\":\"{hash}\"}}\n\
             {{\"tick\":4,\"hash\":\"0000000000000001\"}}\n"
        );
        let mut check = Check::new(Reference::parse(&text, "ref.jsonl").expect("valid"));
        assert!(
            check
                .observe(Tick(0), &world)
                .expect("not in the reference")
        );
        assert!(check.observe(Tick(1), &world).expect("identical"));
        assert!(check.observe(Tick(2), &world).expect("identical"));
        assert!(!check.observe(Tick(4), &world).expect("different"));
        let outcome = check.outcome();
        assert_eq!(
            (
                outcome.hashes,
                outcome.identical,
                outcome.first_tick,
                outcome.last_tick
            ),
            (3, 2, Some(Tick(1)), Some(Tick(2)))
        );
        assert_eq!(
            outcome.divergence,
            Some(Divergence {
                tick: Tick(4),
                expected: Hash64(1),
                found: hash,
            })
        );
    }
}
