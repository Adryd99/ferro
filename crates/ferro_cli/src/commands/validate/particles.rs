//! Particle effect files, `particles/**/*.ron` (ADR-0150, ADR-0154): read and checked with the
//! renderer's format, then every texture and mesh they name must exist in the content folder.

use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice};
use ferro_render::ParticleEffect;
use ferro_render::particles::RenderMode;

/// The problems of the particle effect `file` whose text is `text`: syntax, fields, variants and
/// every limit with file, line, column and field path (`ParticleEffect::parse`); when it parses,
/// each texture (`emitters[i].texture`) and mesh (`emitters[i].render`) that is not a file of
/// `root` with the same letter case, at its field.
pub fn check(root: &ContentRoot, file: &AssetPath, text: &str) -> Vec<Diagnostic> {
    let effect = match ParticleEffect::parse(text, file.path()) {
        Ok(effect) => effect,
        Err(problems) => return problems,
    };
    let document = RonSlice::document(file.path(), text);
    let mut problems = Vec::new();
    for (index, emitter) in effect.emitters.iter().enumerate() {
        let texture = emitter
            .texture
            .as_ref()
            .map(|path| (format!("emitters[{index}].texture"), path));
        let mesh = match &emitter.render {
            RenderMode::Mesh(path) => Some((format!("emitters[{index}].render"), path)),
            _ => None,
        };
        for (field, path) in texture.into_iter().chain(mesh) {
            if let Err(error) = root.resolve(&path.without_label()) {
                let about = error.to_diagnostic();
                let mut diagnostic = Diagnostic::error(about.message);
                diagnostic.expected = about.expected;
                diagnostic.found = about.found;
                problems.push(document.place(diagnostic, &field));
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, ContentRoot};

    use super::check;

    #[test]
    fn missing_assets_are_reported_at_their_field() {
        let dir = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir_all(dir.path().join("textures")).expect("folder");
        std::fs::write(dir.path().join("textures/puff.png"), b"not read").expect("write");
        let root = ContentRoot::new(dir.path());
        let file = AssetPath::parse("particles/a.ron").expect("a path");
        let text = "ParticleEffect(emitters: [\n    (spawn: (rate: 1.0), texture: \
                    \"textures/puff.png\"),\n    (spawn: (rate: 1.0), texture: \
                    \"textures/puf.png\"),\n    (spawn: (rate: 1.0), render: \
                    Mesh(\"models/chip.glb#mesh0\")),\n])\n";
        let problems = check(&root, &file, text);
        let fields: Vec<(Option<&str>, Option<u32>)> = problems
            .iter()
            .map(|problem| (problem.field.as_deref(), problem.line))
            .collect();
        assert_eq!(
            fields,
            [
                (Some("emitters[1].texture"), Some(3)),
                (Some("emitters[2].render"), Some(4))
            ],
            "{problems:?}"
        );
        assert!(
            problems[0]
                .message
                .contains("did you mean `textures/puff.png`?"),
            "{}",
            problems[0].message
        );
        assert_eq!(problems[1].file.as_deref(), Some("particles/a.ron"));
        let broken = check(&root, &file, "ParticleEffect(emitters: [(blend: Additve)])");
        assert_eq!(broken.len(), 1);
        assert!(
            broken[0].message.contains("did you mean `Additive`?"),
            "{}",
            broken[0].message
        );
    }
}
