//! Content hashes of asset files: xxh3 (64 bit), written as `xxh3:<16 hex digits>` (ADR-0031).

use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

/// xxh3-64 hash of a file's bytes; serialized as the string `"xxh3:0123456789abcdef"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ContentHash(u64);

/// Why a string is not a valid [`ContentHash`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid content hash `{0}`: expected `xxh3:` followed by 16 lowercase hex digits")]
pub struct ContentHashError(pub String);

const PREFIX: &str = "xxh3:";

impl ContentHash {
    /// Wraps a raw xxh3-64 value.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Hash of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(xxh3_64(bytes))
    }

    /// Hash of the file at `path`, read in chunks.
    pub fn of_file(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut hasher = Xxh3Default::new();
        let mut buffer = vec![0; 1 << 16];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(Self(hasher.digest()))
    }

    /// The raw 64-bit value.
    pub const fn value(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{PREFIX}{:016x}", self.0)
    }
}

impl FromStr for ContentHash {
    type Err = ContentHashError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || ContentHashError(text.to_owned());
        let digits = text.strip_prefix(PREFIX).ok_or_else(invalid)?;
        let well_formed = digits.len() == 16
            && digits
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !well_formed {
            return Err(invalid());
        }
        u64::from_str_radix(digits, 16)
            .map(Self)
            .map_err(|_| invalid())
    }
}

impl TryFrom<String> for ContentHash {
    type Error = ContentHashError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<ContentHash> for String {
    fn from(hash: ContentHash) -> Self {
        hash.to_string()
    }
}

impl JsonSchema for ContentHash {
    fn schema_name() -> Cow<'static, str> {
        "ContentHash".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "xxh3-64 hash of the file bytes, `xxh3:` and 16 lowercase hex digits.",
            "pattern": "^xxh3:[0-9a-f]{16}$"
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::ContentHash;

    #[test]
    fn display_and_parse_round_trip() {
        let hash = ContentHash::of(b"ferro");
        let text = hash.to_string();
        assert!(text.starts_with("xxh3:") && text.len() == 21, "{text}");
        assert_eq!(text.parse::<ContentHash>(), Ok(hash));
        assert_eq!(ContentHash::new(0xab).to_string(), "xxh3:00000000000000ab");
    }

    #[test]
    fn rejects_malformed_hashes() {
        for bad in [
            "",
            "xxh3:",
            "xxh3:123",
            "XXH3:00000000000000ab",
            "xxh3:00000000000000AB",
            "xxh3:00000000000000ag",
            "sha1:00000000000000ab",
            "xxh3:+0000000000000ab",
        ] {
            assert!(bad.parse::<ContentHash>().is_err(), "{bad}");
        }
    }

    #[test]
    fn file_hash_equals_slice_hash() {
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut file = tempfile::NamedTempFile::new().expect("temp file");
        file.write_all(&bytes).expect("write");
        assert_eq!(
            ContentHash::of_file(file.path()).expect("hash file"),
            ContentHash::of(&bytes)
        );
    }

    #[test]
    fn serializes_as_a_string() {
        let hash = ContentHash::new(0x0123_4567_89ab_cdef);
        let json = serde_json::to_string(&hash).expect("json");
        assert_eq!(json, "\"xxh3:0123456789abcdef\"");
        assert_eq!(
            serde_json::from_str::<ContentHash>(&json).expect("parse"),
            hash
        );
        assert!(serde_json::from_str::<ContentHash>("\"xxh3:zz\"").is_err());
    }
}
