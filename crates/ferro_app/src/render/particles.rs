//! Particle effect files as the content tools check them (ADR-0150, ADR-0154): `ferro validate`
//! and the games' content tests read `particles/**/*.ron` with the same rules.

use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice};
use ferro_render::ParticleEffect;
use ferro_render::particles::RenderMode;

/// The particle effect `file` of `root` whose text is `text`, or its problems: those of
/// `ParticleEffect::parse` (syntax, fields and variants with the "did you mean", every limit,
/// with file, line, column and field path), then every texture (`emitters[i].texture`) and mesh
/// (`emitters[i].render`) it names that is not a file of `root` with the same letter case, at
/// its field.
///
/// # Errors
///
/// Every problem found, in the order of the file.
pub fn check_particle_effect(
    root: &ContentRoot,
    file: &AssetPath,
    text: &str,
) -> Result<ParticleEffect, Vec<Diagnostic>> {
    let effect = ParticleEffect::parse(text, file.path())?;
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
    if problems.is_empty() {
        Ok(effect)
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, ContentRoot};

    use super::check_particle_effect;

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
        let problems = check_particle_effect(&root, &file, text).expect_err("missing files");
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
        let broken =
            check_particle_effect(&root, &file, "ParticleEffect(emitters: [(blend: Additve)])")
                .expect_err("a misspelled variant");
        assert_eq!(broken.len(), 1);
        assert!(
            broken[0].message.contains("did you mean `Additive`?"),
            "{}",
            broken[0].message
        );
    }

    #[test]
    fn a_valid_effect_is_returned() {
        let dir = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir_all(dir.path().join("textures")).expect("folder");
        std::fs::write(dir.path().join("textures/puff.png"), b"not read").expect("write");
        let root = ContentRoot::new(dir.path());
        let file = AssetPath::parse("particles/puff.ron").expect("a path");
        let effect = check_particle_effect(
            &root,
            &file,
            "ParticleEffect(emitters: [(spawn: (rate: 2.0), texture: \"textures/puff.png\")])",
        )
        .expect("valid");
        assert_eq!(effect.emitters.len(), 1);
    }
}
