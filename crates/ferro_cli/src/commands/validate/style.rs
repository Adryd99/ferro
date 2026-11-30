//! Style files in `ferro validate` (ADR-0105, ADR-0204): `Style::parse`, then the color grading
//! LUT the style names: it exists in the content folder and reads as the extract reads it.

use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice};
use ferro_render::{Lut3d, Style};

/// The problems of the style file `file`, whose text is `text`: those of the style at their
/// positions, a missing LUT at the `lut` field, the problems of the LUT in its own file.
pub fn check(root: &ContentRoot, file: &AssetPath, text: &str) -> Vec<Diagnostic> {
    let name = file.path();
    let style = match Style::parse(text, name) {
        Ok(style) => style,
        Err(diagnostic) => return vec![diagnostic],
    };
    let Some(lut) = style.lut else {
        return Vec::new();
    };
    let lut_text = match root.read_to_string(&lut) {
        Ok(lut_text) => lut_text,
        Err(error) => {
            let mut diagnostic = Diagnostic::error(format!("the color grading LUT {error}"));
            let reference = error.to_diagnostic();
            diagnostic.expected = reference.expected;
            diagnostic.found = reference.found;
            return vec![RonSlice::document(name, text).place(diagnostic, "lut")];
        }
    };
    match Lut3d::parse_cube(&lut_text, lut.path()) {
        Ok(_) => Vec::new(),
        Err(diagnostic) => vec![diagnostic],
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ferro_core::{AssetPath, ContentRoot};

    use super::check;

    /// A 2x2x2 identity LUT.
    const CUBE: &str = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

    fn lines(root: &ContentRoot, text: &str) -> Vec<String> {
        let file = AssetPath::parse("style/test.ron").expect("a path");
        check(root, &file, text)
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn a_style_and_its_lut_are_checked() {
        let dir = tempfile::tempdir().expect("a folder");
        fs::create_dir_all(dir.path().join("luts")).expect("folder");
        fs::write(dir.path().join("luts/warm.cube"), CUBE).expect("write");
        fs::write(
            dir.path().join("luts/broken.cube"),
            "LUT_3D_SIZE 2\n0 0 0\n",
        )
        .expect("write");
        let root = ContentRoot::new(dir.path());
        assert!(lines(&root, "Style(lut: \"luts/warm.cube\")").is_empty());
        assert!(lines(&root, "Style()").is_empty(), "no LUT");
        let missing = lines(
            &root,
            "Style(\n    vignette: 0.1,\n    lut: \"luts/wram.cube\",\n)",
        );
        assert_eq!(missing.len(), 1);
        assert!(
            missing[0].starts_with(
                "style/test.ron:3:5: error: the color grading LUT `luts/wram.cube` does not \
                 exist in the content folder; did you mean `luts/warm.cube`?"
            ),
            "{missing:?}"
        );
        assert!(missing[0].contains("field `lut`"), "{missing:?}");
        let broken = lines(&root, "Style(lut: \"luts/broken.cube\")");
        assert_eq!(broken.len(), 1);
        assert!(broken[0].starts_with("luts/broken.cube:"), "{broken:?}");
        let value = lines(&root, "Style(\n    bloom: (intensity: 9.0),\n)");
        assert_eq!(value.len(), 1);
        assert!(
            value[0].starts_with("style/test.ron:2:"),
            "the position of the field: {value:?}"
        );
        assert!(value[0].contains("bloom.intensity"), "{value:?}");
        let unknown = lines(&root, "Style(exposure: 1.0)");
        assert_eq!(unknown.len(), 1);
        assert!(
            unknown[0].starts_with("style/test.ron:1:") && unknown[0].contains("exposure"),
            "{unknown:?}"
        );
    }
}
