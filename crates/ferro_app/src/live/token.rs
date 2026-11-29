//! The per-run token of the live protocol (ADR-0210): 128 random bits as 32 hex digits, and a
//! comparison whose time does not depend on where the tokens differ.

use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

/// A new token. Each half is a SipHash with the keys of a fresh `RandomState`, which the
/// standard library seeds from the operating system's random generator, of the round, the
/// process id and the time: unpredictable without new dependencies. The live server is not
/// part of the simulation, so reading the clock here is fine (CLAUDE.md).
pub(crate) fn new_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let mut token = String::with_capacity(32);
    for round in 0..2_u8 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u8(round);
        hasher.write_u32(std::process::id());
        hasher.write_u128(nanos);
        // Writing into a String cannot fail.
        let _ = write!(token, "{:016x}", hasher.finish());
    }
    token
}

/// Whether `given` is `token`, comparing every byte (no early exit on the first difference).
pub(crate) fn same(given: &str, token: &str) -> bool {
    let (given, token) = (given.as_bytes(), token.as_bytes());
    if given.len() != token.len() {
        return false;
    }
    given
        .iter()
        .zip(token)
        .fold(0_u8, |differences, (a, b)| differences | (a ^ b))
        == 0
}

#[cfg(test)]
mod tests {
    use super::{new_token, same};

    #[test]
    fn tokens_are_32_hex_digits_and_differ() {
        let first = new_token();
        let second = new_token();
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()), "{first}");
        assert_ne!(first, second);
        assert!(same(&first, &first.clone()));
        assert!(!same(&first, &second));
        assert!(!same(&first[..31], &first));
        assert!(!same("", &first));
    }
}
