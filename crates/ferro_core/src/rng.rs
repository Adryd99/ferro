//! Deterministic random numbers for the simulation (design §4, ADR-0012).
//!
//! One [`WorldRng`] per world, seeded by the scene or `--seed`; every system draws from its
//! own named stream, derived only from `(seed, name)`, so adding a system never changes the
//! numbers seen by the others.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Range, RangeInclusive};

use rand_core::{Rng as _, SeedableRng as _};
use rand_pcg::Pcg64Dxsm;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use xxhash_rust::xxh3::xxh3_128_with_seed;

/// Domain prefix of the stream derivation; changing it changes every derived stream.
const STREAM_DOMAIN: &[u8] = b"ferro.rng.v1";

/// A deterministic random number generator (PCG64-DXSM): same seed, same numbers, on every
/// platform. Serialized as its 128-bit state and stream in hexadecimal.
#[derive(Clone, PartialEq, Eq)]
pub struct Rng {
    inner: Pcg64Dxsm,
}

impl Rng {
    /// A generator seeded from a single `u64` (rand_core's stable `seed_from_u64`).
    pub fn from_seed(seed: u64) -> Self {
        Self {
            inner: Pcg64Dxsm::seed_from_u64(seed),
        }
    }

    /// The stream called `name` of the world seeded with `seed`: its state depends only on
    /// `(seed, name)` (XXH3-128 of `"ferro.rng.v1" ‖ seed LE ‖ name`).
    pub fn derive(seed: u64, name: &str) -> Self {
        let mut material = Vec::with_capacity(STREAM_DOMAIN.len() + 8 + name.len());
        material.extend_from_slice(STREAM_DOMAIN);
        material.extend_from_slice(&seed.to_le_bytes());
        material.extend_from_slice(name.as_bytes());
        let state = xxh3_128_with_seed(&material, 0);
        let stream = xxh3_128_with_seed(&material, 1);
        Self {
            inner: Pcg64Dxsm::new(state, stream),
        }
    }

    /// The next 32 random bits.
    pub fn next_u32(&mut self) -> u32 {
        self.inner.next_u32()
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.inner.next_u64()
    }

    /// A uniform `f32` in `[0, 1)`: the 24 high bits of [`Self::next_u64`] times 2⁻²⁴.
    pub fn unit_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 * (1.0 / 16_777_216.0)
    }

    /// A uniform value in `range` (`a..b` or `a..=b`, integers or `f32`).
    ///
    /// # Panics
    ///
    /// If the range is empty (or, for `f32`, not finite).
    pub fn range<T, R: SampleRange<T>>(&mut self, range: R) -> T {
        range.sample(self)
    }

    /// A uniform index in `0..len`.
    ///
    /// # Panics
    ///
    /// If `len` is zero.
    pub fn index(&mut self, len: usize) -> usize {
        assert!(
            len > 0,
            "Rng::index: cannot pick an index in an empty range"
        );
        self.below(len as u64) as usize
    }

    /// True with probability `p` (`p <= 0` never, `p >= 1` always).
    pub fn chance(&mut self, p: f32) -> bool {
        self.unit_f32() < p
    }

    /// Shuffles `items` in place (Fisher–Yates, from the last element).
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.index(i + 1);
            items.swap(i, j);
        }
    }

    /// A uniformly chosen element, or `None` if `items` is empty.
    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            None
        } else {
            items.get(self.index(items.len()))
        }
    }

    /// A uniform value in `0..n` without bias (Lemire's method); `n` must not be zero.
    fn below(&mut self, n: u64) -> u64 {
        let mut product = u128::from(self.next_u64()) * u128::from(n);
        let mut low = product as u64;
        if low < n {
            let threshold = n.wrapping_neg() % n;
            while low < threshold {
                product = u128::from(self.next_u64()) * u128::from(n);
                low = product as u64;
            }
        }
        (product >> 64) as u64
    }

    /// A uniform value in `0..=max`.
    fn up_to(&mut self, max: u64) -> u64 {
        if max == u64::MAX {
            self.next_u64()
        } else {
            self.below(max + 1)
        }
    }
}

impl fmt::Debug for Rng {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rng")
            .field("state", &Hex128(self.inner.state()))
            .field("stream", &Hex128(self.inner.stream()))
            .finish()
    }
}

/// A range [`Rng::range`] can sample from: `a..b` and `a..=b` of integers and of `f32`.
pub trait SampleRange<T> {
    /// Draws one uniform value from the range.
    fn sample(self, rng: &mut Rng) -> T;
}

macro_rules! int_ranges {
    ($($t:ty => $u:ty),* $(,)?) => {$(
        impl SampleRange<$t> for RangeInclusive<$t> {
            fn sample(self, rng: &mut Rng) -> $t {
                let (low, high) = self.into_inner();
                assert!(low <= high, "Rng::range: empty range {low}..={high}");
                let span = (high as $u).wrapping_sub(low as $u) as u64;
                (low as $u).wrapping_add(rng.up_to(span) as $u) as $t
            }
        }

        impl SampleRange<$t> for Range<$t> {
            fn sample(self, rng: &mut Rng) -> $t {
                assert!(
                    self.start < self.end,
                    "Rng::range: empty range {}..{}",
                    self.start,
                    self.end
                );
                (self.start..=self.end - 1).sample(rng)
            }
        }
    )*};
}

int_ranges!(
    u8 => u8, u16 => u16, u32 => u32, u64 => u64, usize => usize,
    i8 => u8, i16 => u16, i32 => u32, i64 => u64, isize => usize,
);

impl SampleRange<f32> for Range<f32> {
    fn sample(self, rng: &mut Rng) -> f32 {
        let span = self.end - self.start;
        assert!(
            self.start < self.end && span.is_finite(),
            "Rng::range: empty or infinite range {:?}",
            self
        );
        let value = self.start + span * rng.unit_f32();
        if value < self.end {
            value
        } else {
            self.end.next_down()
        }
    }
}

impl SampleRange<f32> for RangeInclusive<f32> {
    fn sample(self, rng: &mut Rng) -> f32 {
        let (low, high) = self.into_inner();
        let span = high - low;
        assert!(
            low <= high && span.is_finite(),
            "Rng::range: empty or infinite range {low:?}..={high:?}"
        );
        (low + span * rng.unit_f32()).clamp(low, high)
    }
}

/// A 128-bit value written as 32 lowercase hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Hex128(u128);

impl fmt::Debug for Hex128 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl fmt::Display for Hex128 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl Serialize for Hex128 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hex128 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = Cow::<str>::deserialize(deserializer)?;
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(D::Error::custom(format!(
                "expected 32 hexadecimal digits, found `{text}`"
            )));
        }
        u128::from_str_radix(&text, 16)
            .map(Self)
            .map_err(|err| D::Error::custom(format!("invalid hexadecimal `{text}`: {err}")))
    }
}

/// Serialized form of [`Rng`]: PCG state and stream parameter.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RngState {
    state: Hex128,
    stream: Hex128,
}

impl Serialize for Rng {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RngState {
            state: Hex128(self.inner.state()),
            stream: Hex128(self.inner.stream()),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Rng {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let RngState { state, stream } = RngState::deserialize(deserializer)?;
        Ok(Self {
            inner: Pcg64Dxsm::from_state(state.0, stream.0),
        })
    }
}

impl JsonSchema for Rng {
    fn schema_name() -> Cow<'static, str> {
        "Rng".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "object",
            "description": "PCG64-DXSM generator: 128-bit state and stream parameter in hexadecimal.",
            "properties": {
                "state": {"type": "string", "pattern": "^[0-9a-fA-F]{32}$"},
                "stream": {"type": "string", "pattern": "^[0-9a-fA-F]{32}$"}
            },
            "required": ["state", "stream"],
            "additionalProperties": false
        })
    }
}

/// The random numbers of a world (an ECS resource): the seed and one stream per name, created
/// on first use from `(seed, name)` alone (ADR-0012).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorldRng {
    /// Seed of the world, from the scene or `--seed`.
    seed: u64,
    /// Streams created so far, by name.
    streams: BTreeMap<String, Rng>,
}

impl WorldRng {
    /// The random numbers of a world seeded with `seed`; no stream exists yet.
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            streams: BTreeMap::new(),
        }
    }

    /// Seed of the world.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The stream called `name` (one per system, e.g. `"spawner"`), created on first use.
    pub fn stream(&mut self, name: &str) -> &mut Rng {
        if !self.streams.contains_key(name) {
            self.streams
                .insert(name.to_owned(), Rng::derive(self.seed, name));
        }
        self.streams
            .get_mut(name)
            .expect("the stream was inserted just above")
    }

    /// The streams created so far, in name order.
    pub fn streams(&self) -> impl Iterator<Item = (&str, &Rng)> {
        self.streams.iter().map(|(name, rng)| (name.as_str(), rng))
    }
}

#[cfg(test)]
mod tests {
    use super::{Rng, WorldRng};

    fn first_values(mut rng: Rng) -> [u64; 3] {
        [rng.next_u64(), rng.next_u64(), rng.next_u64()]
    }

    #[test]
    fn same_seed_same_numbers_different_seed_different_numbers() {
        assert_eq!(
            first_values(Rng::from_seed(42)),
            first_values(Rng::from_seed(42))
        );
        assert_ne!(
            first_values(Rng::from_seed(42)),
            first_values(Rng::from_seed(43))
        );
        assert_eq!(
            first_values(Rng::derive(42, "spawner")),
            first_values(Rng::derive(42, "spawner"))
        );
        assert_ne!(
            first_values(Rng::derive(42, "spawner")),
            first_values(Rng::derive(42, "bots"))
        );
        assert_ne!(
            first_values(Rng::derive(42, "spawner")),
            first_values(Rng::derive(7, "spawner"))
        );
    }

    #[test]
    fn values_are_pinned_across_platforms_and_versions() {
        // Reference values (identical on Windows and Linux): if they change, every state
        // hash changes (ADR-0012).
        assert_eq!(
            first_values(Rng::from_seed(42)),
            [
                5_290_638_277_422_242_151,
                2_176_531_698_530_976_598,
                7_134_917_983_168_747_288,
            ]
        );
        assert_eq!(
            first_values(Rng::derive(42, "spawner")),
            [
                10_270_883_405_550_804_145,
                4_180_241_953_010_590_242,
                4_283_794_256_672_966_233,
            ]
        );
    }

    #[test]
    fn world_streams_do_not_depend_on_request_order() {
        let mut a = WorldRng::new(9);
        let mut b = WorldRng::new(9);
        let a1 = a.stream("first").next_u64();
        let a2 = a.stream("second").next_u64();
        let b2 = b.stream("second").next_u64();
        let b1 = b.stream("first").next_u64();
        assert_eq!((a1, a2), (b1, b2));
        assert_eq!(a, b);
        assert_eq!(a.seed(), 9);
        let names: Vec<&str> = a.streams().map(|(name, _)| name).collect();
        assert_eq!(names, ["first", "second"]);
        // A stream continues where it stopped.
        let next = a.stream("first").next_u64();
        let mut fresh = Rng::derive(9, "first");
        fresh.next_u64();
        assert_eq!(next, fresh.next_u64());
    }

    #[test]
    fn unit_floats_stay_in_the_half_open_interval() {
        let mut rng = Rng::from_seed(1);
        for _ in 0..10_000 {
            let x = rng.unit_f32();
            assert!((0.0..1.0).contains(&x), "{x}");
        }
    }

    #[test]
    fn integer_ranges_cover_their_bounds_only() {
        let mut rng = Rng::from_seed(2);
        let mut seen = [false; 5];
        for _ in 0..1_000 {
            let x: i32 = rng.range(-2..3);
            assert!((-2..3).contains(&x));
            seen[(x + 2) as usize] = true;
            let y: u8 = rng.range(250..=255);
            assert!(y >= 250);
            let z: usize = rng.range(7..8);
            assert_eq!(z, 7);
        }
        assert!(seen.iter().all(|&s| s), "every value appears: {seen:?}");
        // Full ranges do not overflow.
        let _: i64 = rng.range(i64::MIN..=i64::MAX);
        let _: u64 = rng.range(0..=u64::MAX);
        let _: i8 = rng.range(i8::MIN..=i8::MAX);
    }

    #[test]
    fn integer_ranges_are_unbiased() {
        let mut rng = Rng::from_seed(3);
        let mut counts = [0u32; 3];
        for _ in 0..30_000 {
            counts[rng.range(0..3usize)] += 1;
        }
        for count in counts {
            assert!((9_500..10_500).contains(&count), "{counts:?}");
        }
    }

    #[test]
    fn float_ranges_respect_their_bounds() {
        let mut rng = Rng::from_seed(4);
        for _ in 0..10_000 {
            let x = rng.range(-1.5f32..2.5);
            assert!((-1.5..2.5).contains(&x), "{x}");
            let y = rng.range(1.0f32..=1.0);
            assert_eq!(y, 1.0);
        }
        // A range one ulp wide never returns its end.
        let start = 1.0f32;
        let end = start.next_up();
        for _ in 0..1_000 {
            assert_eq!(rng.range(start..end), start);
        }
    }

    #[test]
    #[should_panic(expected = "empty range 3..3")]
    fn empty_integer_ranges_panic() {
        let _: u32 = Rng::from_seed(0).range(3..3);
    }

    #[test]
    #[should_panic(expected = "empty or infinite range")]
    fn empty_float_ranges_panic() {
        let _ = Rng::from_seed(0).range(2.0f32..1.0);
    }

    #[test]
    fn chance_shuffle_and_choose() {
        let mut rng = Rng::from_seed(5);
        assert!((0..1_000).all(|_| !rng.chance(0.0)));
        assert!((0..1_000).all(|_| rng.chance(1.0)));
        let hits = (0..10_000).filter(|_| rng.chance(0.25)).count();
        assert!((2_300..2_700).contains(&hits), "{hits}");

        let mut items: Vec<u32> = (0..20).collect();
        rng.shuffle(&mut items);
        let mut sorted = items.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>(), "a permutation");
        assert_ne!(items, sorted, "20 items almost surely move");

        let shuffled_with = |seed| {
            let mut items: Vec<u32> = (0..20).collect();
            Rng::from_seed(seed).shuffle(&mut items);
            items
        };
        assert_eq!(shuffled_with(6), shuffled_with(6), "same seed, same order");
        assert_ne!(shuffled_with(6), shuffled_with(8));

        assert_eq!(rng.choose::<u32>(&[]), None);
        assert!([1, 2, 3].contains(rng.choose(&[1, 2, 3]).expect("non-empty")));
    }

    #[test]
    fn serialization_round_trips_and_continues_identically() {
        let mut world = WorldRng::new(77);
        world.stream("bots").next_u64();
        let json = serde_json::to_string(&world).expect("serialize");
        let mut back: WorldRng = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, world);
        assert_eq!(
            back.stream("bots").next_u64(),
            world.stream("bots").next_u64()
        );
        let value: serde_json::Value = serde_json::from_str(&json).expect("json");
        let state = value["streams"]["bots"]["state"]
            .as_str()
            .expect("hex state");
        assert_eq!(state.len(), 32);
        assert!(
            serde_json::from_str::<Rng>(r#"{"state":"12","stream":"34"}"#).is_err(),
            "short hex is rejected"
        );
        assert!(
            format!("{:?}", Rng::from_seed(0)).starts_with("Rng { state: "),
            "debug shows the state"
        );
    }
}
