//! Value types of the particle format (ADR-0150): random ranges, piecewise-linear curves over
//! the normalized age and linear HDR color gradients.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Most keys of a [`Curve`] or a [`Gradient`] (WGSL `MAX_CURVE_KEYS`).
pub const MAX_CURVE_KEYS: usize = 8;

/// A closed interval written as a tuple `(min, max)`; every particle draws a value inside it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(from = "(f32, f32)", into = "(f32, f32)")]
pub struct ValueRange {
    /// Smallest value.
    pub min: f32,
    /// Largest value.
    pub max: f32,
}

impl ValueRange {
    /// The range `min..=max`.
    pub const fn new(min: f32, max: f32) -> Self {
        Self { min, max }
    }

    /// A range that always gives `value`.
    pub const fn fixed(value: f32) -> Self {
        Self::new(value, value)
    }

    /// The value at `u` in `[0, 1)`: `min + (max - min) * u` (exactly `min` when both are equal).
    pub fn lerp(self, u: f32) -> f32 {
        self.min + (self.max - self.min) * u
    }
}

impl From<(f32, f32)> for ValueRange {
    fn from((min, max): (f32, f32)) -> Self {
        Self { min, max }
    }
}

impl From<ValueRange> for (f32, f32) {
    fn from(range: ValueRange) -> Self {
        (range.min, range.max)
    }
}

/// A piecewise-linear function of the normalized age (0 at birth, 1 at death), written as a list
/// of `(t, value)` keys with non-decreasing `t` in `0..=1`. Before the first key and after the
/// last one the curve keeps the value of that key; two keys at the same `t` make a step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Curve(pub Vec<(f32, f32)>);

impl Curve {
    /// A curve that is `value` over the whole life.
    pub fn constant(value: f32) -> Self {
        Self(vec![(0.0, value)])
    }

    /// A straight line from `start` at birth to `end` at death.
    pub fn linear(start: f32, end: f32) -> Self {
        Self(vec![(0.0, start), (1.0, end)])
    }

    /// The value at normalized age `t`.
    pub fn sample(&self, t: f32) -> f32 {
        sample_keys(&self.0, t, |a, b, f| a + (b - a) * f).unwrap_or(0.0)
    }

    /// The largest value of the curve (0 without keys).
    pub fn max_value(&self) -> f32 {
        self.0.iter().map(|&(_, v)| v).fold(0.0, f32::max)
    }
}

/// A linear HDR color over the normalized age, as keys `(t, (r, g, b))` like a [`Curve`]: linear
/// RGB radiances, values above 1 glow through the bloom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Gradient(pub Vec<(f32, [f32; 3])>);

impl Gradient {
    /// A gradient that is `color` over the whole life.
    pub fn constant(color: [f32; 3]) -> Self {
        Self(vec![(0.0, color)])
    }

    /// The color at normalized age `t`.
    pub fn sample(&self, t: f32) -> [f32; 3] {
        sample_keys(&self.0, t, |a: [f32; 3], b: [f32; 3], f| {
            [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * f)
        })
        .unwrap_or([0.0; 3])
    }
}

/// The value of `keys` at `t` with `mix` between neighbors; `None` without keys. Mirrors the
/// WGSL `curve_value` and `gradient_value` of the simulation.
fn sample_keys<T: Copy>(keys: &[(f32, T)], t: f32, mix: impl Fn(T, T, f32) -> T) -> Option<T> {
    let (&(first_t, first), rest) = keys.split_first()?;
    if t <= first_t {
        return Some(first);
    }
    let (mut previous_t, mut previous) = (first_t, first);
    for &(key_t, value) in rest {
        if t <= key_t {
            let span = key_t - previous_t;
            let f = if span > 0.0 {
                (t - previous_t) / span
            } else {
                1.0
            };
            return Some(mix(previous, value, f));
        }
        (previous_t, previous) = (key_t, value);
    }
    Some(previous)
}

#[cfg(test)]
mod tests {
    use super::{Curve, Gradient, ValueRange};

    #[test]
    fn curves_interpolate_between_keys_and_hold_the_ends() {
        let curve = Curve(vec![(0.2, 1.0), (0.6, 3.0), (0.6, 0.5), (1.0, 0.0)]);
        assert_eq!(curve.sample(0.0), 1.0, "before the first key");
        assert_eq!(curve.sample(0.2), 1.0);
        assert!((curve.sample(0.4) - 2.0).abs() < 1e-6);
        assert_eq!(
            curve.sample(0.6),
            3.0,
            "a step keeps the left value at its time"
        );
        assert!((curve.sample(0.8) - 0.25).abs() < 1e-6, "after the step");
        assert_eq!(curve.sample(1.0), 0.0);
        assert_eq!(curve.max_value(), 3.0);
        assert_eq!(Curve::constant(0.3).sample(0.7), 0.3);
        assert_eq!(Curve::linear(1.0, 0.0).sample(0.25), 0.75);
        assert_eq!(Curve(Vec::new()).sample(0.5), 0.0);
    }

    #[test]
    fn gradients_mix_every_channel() {
        let gradient = Gradient(vec![(0.0, [8.0, 4.0, 0.0]), (1.0, [0.0, 0.0, 2.0])]);
        assert_eq!(gradient.sample(0.5), [4.0, 2.0, 1.0]);
        assert_eq!(gradient.sample(2.0), [0.0, 0.0, 2.0]);
        assert_eq!(Gradient::constant([1.0; 3]).sample(0.4), [1.0; 3]);
    }

    #[test]
    fn the_schema_describes_ranges_curves_and_gradients_as_written() {
        let range = serde_json::to_value(schemars::schema_for!(ValueRange)).expect("json");
        assert_eq!(range["type"], "array", "{range}");
        assert_eq!(
            (&range["minItems"], &range["maxItems"]),
            (&2.into(), &2.into())
        );
        let curve = serde_json::to_value(schemars::schema_for!(Curve)).expect("json");
        assert_eq!(curve["type"], "array", "{curve}");
        assert_eq!(
            curve["items"]["type"], "array",
            "keys are (t, value) pairs: {curve}"
        );
        let gradient = serde_json::to_value(schemars::schema_for!(Gradient)).expect("json");
        assert_eq!(gradient["items"]["type"], "array", "{gradient}");
    }

    #[test]
    fn ranges_are_tuples() {
        let range: ValueRange = ferro_core::from_ron("(0.5, 2)", "a.ron").expect("tuple");
        assert_eq!(range, ValueRange::new(0.5, 2.0));
        assert_eq!(range.lerp(0.5), 1.25);
        assert_eq!(ValueRange::fixed(3.0).lerp(0.9), 3.0);
        assert_eq!(
            serde_json::to_string(&range).expect("json"),
            "[0.5,2.0]",
            "a pair in JSON too"
        );
    }
}
