//! Statistics of the series a bench measures (ADR-0203): nearest-rank percentiles, so every
//! value reported (but the mean) is a sample that was measured.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Statistics of a series of times, in milliseconds rounded to the nanosecond.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    /// Number of values.
    pub samples: u64,
    /// Smallest value.
    pub min: f64,
    /// The 50th percentile.
    pub median: f64,
    /// The 95th percentile.
    pub p95: f64,
    /// Largest value.
    pub max: f64,
    /// Arithmetic mean.
    pub mean: f64,
}

impl Summary {
    /// The statistics of `values` (milliseconds); values that are not finite are left out, and
    /// a series without values has none.
    pub fn of(values: &[f64]) -> Option<Self> {
        let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
        sorted.sort_by(f64::total_cmp);
        let (first, last) = (*sorted.first()?, *sorted.last()?);
        let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
        Some(Self {
            samples: sorted.len() as u64,
            min: round_ns(first),
            median: round_ns(nearest_rank(&sorted, 50)),
            p95: round_ns(nearest_rank(&sorted, 95)),
            max: round_ns(last),
            mean: round_ns(mean),
        })
    }

    /// The statistics of durations in nanoseconds, in milliseconds.
    pub fn of_nanos(values: &[u64]) -> Option<Self> {
        let millis: Vec<f64> = values.iter().map(|ns| *ns as f64 / 1e6).collect();
        Self::of(&millis)
    }
}

/// Smallest, median and largest value of a frame counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CounterRange {
    /// Smallest value.
    pub min: u64,
    /// The 50th percentile.
    pub median: u64,
    /// Largest value.
    pub max: u64,
}

impl CounterRange {
    /// The range of `values`; a series without values has none.
    pub fn of(values: &[u64]) -> Option<Self> {
        let mut sorted = values.to_vec();
        sorted.sort_unstable();
        let (first, last) = (*sorted.first()?, *sorted.last()?);
        Some(Self {
            min: first,
            median: nearest_rank(&sorted, 50),
            max: last,
        })
    }
}

/// The value of rank ⌈percent · n / 100⌉ (counted from 1) of `sorted`, which is not empty;
/// integer arithmetic, so the rank never depends on float rounding.
fn nearest_rank<T: Copy>(sorted: &[T], percent: usize) -> T {
    let n = sorted.len();
    let rank = (percent * n).div_ceil(100).clamp(1, n);
    sorted[rank - 1]
}

/// `ms` rounded to the nanosecond (six decimals), without float noise in the JSON.
pub(crate) fn round_ns(ms: f64) -> f64 {
    (ms * 1e6).round() / 1e6
}

#[cfg(test)]
mod tests {
    use super::{CounterRange, Summary, nearest_rank, round_ns};

    #[test]
    fn percentiles_are_samples_of_nearest_rank() {
        let values: Vec<f64> = (1..=20).map(f64::from).collect();
        let summary = Summary::of(&values).expect("values");
        assert_eq!(summary.samples, 20);
        assert_eq!((summary.min, summary.max), (1.0, 20.0));
        assert_eq!(
            summary.median, 10.0,
            "rank 10 of 20: the lower middle value"
        );
        assert_eq!(summary.p95, 19.0, "rank 19 of 20");
        assert_eq!(summary.mean, 10.5);
        // The order of the input does not matter.
        let mut reversed = values.clone();
        reversed.reverse();
        assert_eq!(Summary::of(&reversed), Some(summary));
    }

    #[test]
    fn small_series_and_odd_lengths() {
        let one = Summary::of(&[3.5]).expect("one value");
        assert_eq!(
            (one.min, one.median, one.p95, one.max),
            (3.5, 3.5, 3.5, 3.5)
        );
        let three = Summary::of(&[5.0, 1.0, 3.0]).expect("values");
        assert_eq!((three.median, three.p95), (3.0, 5.0));
        assert_eq!(Summary::of(&[]), None);
        assert_eq!(
            Summary::of(&[f64::NAN, f64::INFINITY]),
            None,
            "only finite values"
        );
        assert_eq!(
            Summary::of(&[f64::NAN, 2.0]).map(|s| s.samples),
            Some(1),
            "a value that is not finite is left out"
        );
        for n in 1..=200 {
            let sorted: Vec<usize> = (1..=n).collect();
            assert_eq!(nearest_rank(&sorted, 100), n, "p100 is the maximum");
            assert_eq!(nearest_rank(&sorted, 50), n.div_ceil(2));
            assert_eq!(nearest_rank(&sorted, 95), (95 * n).div_ceil(100));
            assert_eq!(nearest_rank(&sorted, 0), 1, "p0 is the minimum");
        }
    }

    #[test]
    fn nanoseconds_become_rounded_milliseconds() {
        let summary = Summary::of_nanos(&[1_500, 2_000, 1_234_567]).expect("values");
        assert_eq!((summary.min, summary.median), (0.0015, 0.002));
        assert_eq!(summary.max, 1.234567);
        assert_eq!(
            summary.mean, 0.412689,
            "the mean is rounded to the nanosecond too"
        );
        assert_eq!(round_ns(0.1 + 0.2), 0.3);
    }

    #[test]
    fn counters_have_min_median_and_max() {
        let range = CounterRange::of(&[33, 31, 35, 33]).expect("values");
        assert_eq!((range.min, range.median, range.max), (31, 33, 35));
        assert_eq!(CounterRange::of(&[]), None);
    }
}
