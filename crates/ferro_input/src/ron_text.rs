//! Writing input files as RON that diffs well: one list element per line.

use ferro_core::Diagnostic;
use ron::extensions::Extensions;
use ron::ser::PrettyConfig;
use serde::Serialize;

/// Serializes `value` as `name(...)` with fields on their own lines and everything nested deeper
/// than `depth` on one line (with `depth = 2`, each element of a top-level list is one line).
///
/// Struct names are written only for the top-level struct, so the file format does not depend
/// on the names of nested Rust types. Lines end with `\n` on every platform (ron's default is
/// `\r\n` on Windows), so files and their hashes do not depend on the machine that wrote them.
/// Same dialect as [`ferro_core::from_ron`] reads.
pub(crate) fn write<T: Serialize>(
    value: &T,
    name: &str,
    depth: usize,
) -> Result<String, Diagnostic> {
    let config = PrettyConfig::new()
        .depth_limit(depth)
        .indentor("    ")
        .new_line("\n")
        .struct_names(false);
    let body = ron::Options::default()
        .with_default_extension(Extensions::IMPLICIT_SOME)
        .to_string_pretty(value, config)
        .map_err(|err| Diagnostic::error(format!("cannot write RON: {err}")))?;
    Ok(format!("{name}{body}\n"))
}

#[cfg(test)]
mod tests {
    use serde::Serialize;

    use super::write;

    #[derive(Serialize)]
    struct Outer {
        version: u32,
        items: Vec<Inner>,
    }

    #[derive(Serialize)]
    struct Inner {
        a: u32,
        b: Option<[f32; 2]>,
    }

    #[test]
    fn one_element_per_line() {
        let value = Outer {
            version: 1,
            items: vec![
                Inner { a: 1, b: None },
                Inner {
                    a: 2,
                    b: Some([0.1, -3.0]),
                },
            ],
        };
        let text = write(&value, "Outer", 2).expect("serialize");
        assert_eq!(
            text,
            "Outer(\n    version: 1,\n    items: [\n        (a: 1, b: None),\n        (a: 2, b: (0.1, -3.0)),\n    ],\n)\n"
        );
    }
}
