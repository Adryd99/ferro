//! Determinism check (design §4, §10): the same scenario run twice must produce the same
//! state hash at every tick; this compares the two hash sequences.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The first tick at which two runs differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Divergence {
    /// First divergent tick.
    pub tick: u64,
    /// Hash of the first run at that tick (`None` if it stopped earlier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<u64>,
    /// Hash of the second run at that tick (`None` if it stopped earlier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<u64>,
}

/// Result of comparing two per-tick hash sequences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DeterminismReport {
    /// Ticks recorded by the first run.
    pub left_ticks: u64,
    /// Ticks recorded by the second run.
    pub right_ticks: u64,
    /// Leading ticks with equal hashes.
    pub matching_ticks: u64,
    /// Where the runs part, if they do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divergence: Option<Divergence>,
}

impl DeterminismReport {
    /// True when both runs have the same hashes for the same number of ticks.
    pub fn is_deterministic(&self) -> bool {
        self.divergence.is_none()
    }

    /// Asserts inside a `#[test]` that the runs are identical.
    ///
    /// # Panics
    ///
    /// When the runs diverge; the message names the first divergent tick.
    pub fn assert_deterministic(&self) {
        assert!(self.is_deterministic(), "{self}");
    }
}

impl fmt::Display for DeterminismReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hash =
            |h: Option<u64>| h.map_or_else(|| "nothing".to_owned(), |h| format!("{h:#018x}"));
        match self.divergence {
            None => write!(
                f,
                "deterministic: {} ticks with identical hashes",
                self.matching_ticks
            ),
            Some(d) => write!(
                f,
                "not deterministic: first divergent tick {} (run A {}, run B {}); {} matching \
                 ticks before, run A recorded {} ticks, run B {}",
                d.tick,
                hash(d.left),
                hash(d.right),
                self.matching_ticks,
                self.left_ticks,
                self.right_ticks
            ),
        }
    }
}

/// Compares two runs' state hashes, where element `i` is the hash at the end of tick `i`.
pub fn compare_hashes(left: &[u64], right: &[u64]) -> DeterminismReport {
    let matching = left.iter().zip(right).take_while(|(a, b)| a == b).count();
    let divergence = (matching < left.len().max(right.len())).then(|| Divergence {
        tick: to_u64(matching),
        left: left.get(matching).copied(),
        right: right.get(matching).copied(),
    });
    DeterminismReport {
        left_ticks: to_u64(left.len()),
        right_ticks: to_u64(right.len()),
        matching_ticks: to_u64(matching),
        divergence,
    }
}

fn to_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Divergence, compare_hashes};

    #[test]
    fn identical_runs_are_deterministic() {
        let hashes = [1, 2, 3, 4];
        let report = compare_hashes(&hashes, &hashes);
        assert!(report.is_deterministic());
        assert_eq!(report.matching_ticks, 4);
        report.assert_deterministic();
        assert_eq!(
            report.to_string(),
            "deterministic: 4 ticks with identical hashes"
        );
        assert!(compare_hashes(&[], &[]).is_deterministic());
    }

    #[test]
    fn the_first_differing_tick_is_reported() {
        let report = compare_hashes(&[7, 8, 9, 10], &[7, 8, 0xdead, 10]);
        assert_eq!(
            report.divergence,
            Some(Divergence {
                tick: 2,
                left: Some(9),
                right: Some(0xdead)
            })
        );
        assert_eq!(report.matching_ticks, 2);
        assert!(
            report.to_string().contains("first divergent tick 2"),
            "{report}"
        );
        assert!(
            report.to_string().contains("0x000000000000dead"),
            "{report}"
        );
    }

    #[test]
    fn a_shorter_run_diverges_where_it_stops() {
        let report = compare_hashes(&[1, 2, 3], &[1, 2]);
        assert_eq!(
            report.divergence,
            Some(Divergence {
                tick: 2,
                left: Some(3),
                right: None
            })
        );
        assert_eq!((report.left_ticks, report.right_ticks), (3, 2));
        let json = serde_json::to_value(report).expect("json");
        assert_eq!(
            json["divergence"],
            serde_json::json!({"tick": 2, "left": 3})
        );
    }

    #[test]
    #[should_panic(expected = "first divergent tick 0")]
    fn assertion_panics_on_divergence() {
        compare_hashes(&[1], &[2]).assert_deterministic();
    }
}
