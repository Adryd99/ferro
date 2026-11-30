//! Particle effect files, `particles/**/*.ron` (ADR-0150, ADR-0154): read and checked with the
//! renderer's format, then every texture and mesh they name must exist in the content folder
//! (`ferro_app::render::check_particle_effect`, which the games' content tests use too).

use ferro_app::render::check_particle_effect;
use ferro_core::{AssetPath, ContentRoot, Diagnostic};

/// The problems of the particle effect `file` whose text is `text`: syntax, fields, variants and
/// every limit with file, line, column and field path (`ParticleEffect::parse`); when it parses,
/// each texture (`emitters[i].texture`) and mesh (`emitters[i].render`) that is not a file of
/// `root` with the same letter case, at its field.
pub fn check(root: &ContentRoot, file: &AssetPath, text: &str) -> Vec<Diagnostic> {
    check_particle_effect(root, file, text)
        .err()
        .unwrap_or_default()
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
                    \"textures/puf.png\"),\n])\n";
        let problems = check(&root, &file, text);
        let fields: Vec<(Option<&str>, Option<u32>)> = problems
            .iter()
            .map(|problem| (problem.field.as_deref(), problem.line))
            .collect();
        assert_eq!(
            fields,
            [(Some("emitters[1].texture"), Some(3))],
            "{problems:?}"
        );
        let valid =
            "ParticleEffect(emitters: [(spawn: (rate: 1.0), texture: \"textures/puff.png\")])";
        assert!(check(&root, &file, valid).is_empty());
        let broken = check(&root, &file, "ParticleEffect(emitters: [(blend: Additve)])");
        assert_eq!(broken.len(), 1);
        assert!(
            broken[0].message.contains("did you mean `Additive`?"),
            "{}",
            broken[0].message
        );
    }
}
