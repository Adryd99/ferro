//! Stable 64-bit hashing (XXH3) for state hashes and content hashes (ADR-0011).
//!
//! Unlike `std::hash`, the result depends only on the bytes that are hashed: it is the same on
//! every platform, run and Rust version.

use std::borrow::Cow;
use std::fmt;
use std::io;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;
use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

/// A stable 64-bit hash, written as 16 lowercase hexadecimal digits (also in JSON, where a
/// `u64` would not fit exactly in a JavaScript number).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hash64(pub u64);

impl Hash64 {
    /// XXH3-64 (seed 0) of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(xxh3_64(bytes))
    }

    /// The raw 64-bit value.
    pub fn value(self) -> u64 {
        self.0
    }
}

impl fmt::Display for Hash64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// A string that is not 16 hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not a 64-bit hash: expected 16 hexadecimal digits")]
pub struct Hash64ParseError(String);

impl FromStr for Hash64 {
    type Err = Hash64ParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 16 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Hash64ParseError(text.to_owned()));
        }
        u64::from_str_radix(text, 16)
            .map(Self)
            .map_err(|_| Hash64ParseError(text.to_owned()))
    }
}

impl Serialize for Hash64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hash64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = Cow::<str>::deserialize(deserializer)?;
        text.parse().map_err(D::Error::custom)
    }
}

impl JsonSchema for Hash64 {
    fn schema_name() -> Cow<'static, str> {
        "Hash64".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Stable 64-bit hash (XXH3-64) as 16 hexadecimal digits.",
            "pattern": "^[0-9a-fA-F]{16}$"
        })
    }
}

/// Incremental XXH3-64 hasher: the same bytes give the same [`Hash64`] as [`Hash64::of`] on
/// their concatenation, whatever the chunking.
#[derive(Clone, Default)]
pub struct StableHasher {
    inner: Xxh3Default,
}

impl StableHasher {
    /// An empty hasher.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds `bytes`.
    pub fn write(&mut self, bytes: &[u8]) {
        self.inner.update(bytes);
    }

    /// The hash of everything written so far.
    pub fn finish(&self) -> Hash64 {
        Hash64(self.inner.digest())
    }
}

impl fmt::Debug for StableHasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StableHasher")
            .field("digest", &self.finish())
            .finish()
    }
}

impl io::Write for StableHasher {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::{Hash64, StableHasher};

    #[test]
    fn matches_the_reference_xxh3_value() {
        // XXH3_64bits("") from the reference implementation.
        assert_eq!(Hash64::of(b""), Hash64(0x2d06_8005_38d3_94c2));
        assert_ne!(Hash64::of(b"a"), Hash64::of(b"b"));
    }

    #[test]
    fn streaming_equals_one_shot_whatever_the_chunking() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 31 % 251) as u8).collect();
        let mut hasher = StableHasher::new();
        for chunk in data.chunks(7) {
            hasher.write(chunk);
        }
        assert_eq!(hasher.finish(), Hash64::of(&data));
        let mut via_io = StableHasher::new();
        via_io
            .write_all(&data)
            .expect("writing to a hasher cannot fail");
        assert_eq!(via_io.finish(), Hash64::of(&data));
    }

    #[test]
    fn text_form_is_16_hex_digits() {
        let hash = Hash64(0xab);
        assert_eq!(hash.to_string(), "00000000000000ab");
        assert_eq!("00000000000000AB".parse::<Hash64>(), Ok(hash));
        assert!("ab".parse::<Hash64>().is_err());
        assert!("+000000000000000".parse::<Hash64>().is_err());
        assert!("g000000000000000".parse::<Hash64>().is_err());
        let json = serde_json::to_string(&hash).expect("serialize");
        assert_eq!(json, "\"00000000000000ab\"");
        assert_eq!(
            serde_json::from_str::<Hash64>(&json).expect("deserialize"),
            hash
        );
        assert!(serde_json::from_str::<Hash64>("171").is_err());
    }
}
