//! The rules of a game's name (ADR-0161): `[a-z][a-z0-9_]*` up to 64 characters, so that the
//! crate, its folder, the identifier in code (`<name>::GAME`) and `--game` are the same word;
//! no Rust keyword, no name Cargo or Windows reserves, no engine crate and no dependency of
//! the workspace or of the CLI.

use std::collections::BTreeSet;

/// The longest name accepted.
pub const MAX_LEN: usize = 64;

/// Rust keywords, strict and reserved, of every edition (a crate cannot be called so).
const KEYWORDS: [&str; 52] = [
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "union", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// Names Cargo reserves: the crates of the standard library and the folders of `target/`.
const CARGO_RESERVED: [&str; 9] = [
    "alloc",
    "core",
    "std",
    "proc_macro",
    "test",
    "build",
    "deps",
    "examples",
    "incremental",
];

/// Device names Windows reserves for files and folders.
const WINDOWS_RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];

/// Checks `name` against the rules; `taken` holds the names of the dependencies of the
/// workspace and of the CLI. The error says which rule it breaks.
pub fn check(name: &str, taken: &BTreeSet<String>) -> Result<(), String> {
    let rule = "a game name is lowercase ASCII letters, digits and `_`, starting with a letter \
                (it is the crate name, the folder and `--game`)";
    let mut chars = name.chars();
    let starts_with_letter = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    if !starts_with_letter
        || !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(format!("`{name}` is not a valid game name: {rule}"));
    }
    if name.len() > MAX_LEN {
        return Err(format!(
            "`{name}` is too long: at most {MAX_LEN} characters, found {}",
            name.len()
        ));
    }
    if KEYWORDS.contains(&name) {
        return Err(format!(
            "`{name}` is a Rust keyword and cannot name a crate"
        ));
    }
    if CARGO_RESERVED.contains(&name) {
        return Err(format!("`{name}` is a name Cargo reserves"));
    }
    if WINDOWS_RESERVED.contains(&name) || windows_numbered_device(name) {
        return Err(format!(
            "`{name}` is a device name Windows reserves for files"
        ));
    }
    if name == "ferro" || name.starts_with("ferro_") {
        return Err(format!(
            "`{name}` is taken by the engine: `ferro` and `ferro_*` are its crates"
        ));
    }
    if taken.contains(name) {
        return Err(format!(
            "`{name}` is already a dependency of the workspace or of `ferro_cli`: choose \
             another name"
        ));
    }
    Ok(())
}

/// `com1`..`com9`, `lpt1`..`lpt9`.
fn windows_numbered_device(name: &str) -> bool {
    let digit = |rest: &str| rest.len() == 1 && rest.bytes().all(|b| (b'1'..=b'9').contains(&b));
    name.strip_prefix("com").is_some_and(digit) || name.strip_prefix("lpt").is_some_and(digit)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{MAX_LEN, check};

    #[test]
    fn snake_case_names_are_accepted() {
        let taken = BTreeSet::new();
        for name in ["arena_shooter", "g", "trainer2", "a_b_c", "com10", "lpt0"] {
            assert_eq!(check(name, &taken), Ok(()), "{name}");
        }
        assert_eq!(check(&"a".repeat(MAX_LEN), &taken), Ok(()));
    }

    #[test]
    fn every_rule_has_its_message() {
        let taken: BTreeSet<String> = ["clap".to_owned(), "glam".to_owned()].into();
        let error = |name: &str| check(name, &taken).expect_err(name);
        for bad in ["", "Game", "my-game", "2fast", "_game", "über", "a b"] {
            assert!(error(bad).contains("is not a valid game name"), "{bad}");
        }
        assert!(error(&"a".repeat(MAX_LEN + 1)).contains("too long"));
        for keyword in ["fn", "self", "gen", "async", "union"] {
            assert!(error(keyword).contains("Rust keyword"), "{keyword}");
        }
        for reserved in ["std", "test", "deps", "proc_macro"] {
            assert!(error(reserved).contains("Cargo reserves"), "{reserved}");
        }
        for device in ["con", "nul", "com1", "lpt9"] {
            assert!(error(device).contains("Windows reserves"), "{device}");
        }
        for engine in ["ferro", "ferro_core", "ferro_game"] {
            assert!(error(engine).contains("taken by the engine"), "{engine}");
        }
        assert!(error("clap").contains("already a dependency"));
        assert_eq!(check("ferrous", &taken), Ok(()));
    }
}
