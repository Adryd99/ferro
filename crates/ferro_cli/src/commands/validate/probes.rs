//! The baked light probes in `ferro validate` (ADR-0191, ADR-0192): every `.probes` file parses;
//! a scene that names one has it, with exact letter case; the file is the grid of the scene's
//! probe volume, baked from the scene as it is now; and a probe file no scene uses is reported.

use std::collections::BTreeSet;

use ferro_app::Game;
use ferro_app::render::bake_input;
use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic, Hash64, RonSlice, SourceMap};
use ferro_ecs::Registry;
use ferro_render::bake::{self, BakeRecord, BakeSettings, PROBE_FILE_EXTENSION, ProbeFile};
use ferro_scene::{ContentKind, ProbeVolume};

/// Field of a scene that names its light probes.
const PROBES_FIELD: &str = "environment.probes";

/// Whether `path` is a probe file (the `.probes` extension, any letter case).
pub fn is_probe_file(path: &AssetPath) -> bool {
    path.extension().as_deref() == Some(PROBE_FILE_EXTENSION)
}

/// The problems of the probe file `file`: it must parse (`ProbeFile::parse`: header, counts,
/// payload, hash, coefficients).
pub fn check_file(root: &ContentRoot, file: &AssetPath) -> Vec<Diagnostic> {
    match read(root, file) {
        Ok(_) => Vec::new(),
        Err(diagnostic) => vec![diagnostic],
    }
}

/// The probe file `file`, read and parsed.
fn read(root: &ContentRoot, file: &AssetPath) -> Result<ProbeFile, Diagnostic> {
    let bytes = root.read(file).map_err(|error| error.to_diagnostic())?;
    ProbeFile::parse(&bytes, file.path())
}

/// A scene that names light probes: what `ferro validate` compares with its probe file.
struct SceneProbes {
    /// The scene file.
    scene: AssetPath,
    /// Its text, for the position of the reference.
    text: String,
    /// The probe file it names.
    probes: AssetPath,
    /// Whether the scene loads. One that does not is reported by its own check: it still uses
    /// its probe file, whose reference is checked, but the two are not compared.
    loads: bool,
    /// Its probe volume.
    volume: Option<ProbeVolume>,
}

/// The checks between scenes and probe files: those of the scenes in `scenes` and of the scenes
/// that use the probe files in `probe_files` (every scene and file when `everything`), and a
/// warning for each probe file of `probe_files` that no scene of the content folder uses.
pub fn check_scenes(
    game: &Game,
    root: &ContentRoot,
    registry: &Registry,
    everything: bool,
    (scenes, probe_files): (&[AssetPath], &[AssetPath]),
) -> Vec<Diagnostic> {
    if !everything && scenes.is_empty() && probe_files.is_empty() {
        return Vec::new();
    }
    // A probe file's scenes can be anywhere: then every scene is read.
    let all_scenes;
    let candidates = if everything || !probe_files.is_empty() {
        all_scenes = scene_files(root);
        &all_scenes
    } else {
        scenes
    };
    let selected: BTreeSet<&AssetPath> = scenes.iter().chain(probe_files).collect();
    let mut used = BTreeSet::new();
    let mut diagnostics = Vec::new();
    for found in candidates
        .iter()
        .filter_map(|scene| scene_probes(root, registry, scene))
    {
        // A reference with another letter case means the file on disk: the error at the
        // reference is the one to fix, and it is about that file too, which is therefore not
        // reported as unused as well.
        let on_disk = spelled_on_disk(root, &found.probes);
        let about_selected = selected.contains(&found.scene)
            || selected.contains(&found.probes)
            || on_disk.as_ref().is_some_and(|file| selected.contains(file));
        used.insert(found.probes.clone());
        used.extend(on_disk);
        if everything || about_selected {
            diagnostics.extend(check_scene(game, root, &found));
        }
    }
    for file in probe_files {
        if !used.contains(file) {
            diagnostics.push(
                Diagnostic::warning(format!(
                    "no scene uses the light probes `{file}`: a scene names its probes in \
                     `environment.probes`, and `ferro bake <scene>` writes them"
                ))
                .in_file(file.path()),
            );
        }
    }
    diagnostics
}

/// Every scene file of the content folder (scene files are found by their struct name or their
/// folder, as `ferro validate` finds them).
fn scene_files(root: &ContentRoot) -> Vec<AssetPath> {
    let Ok(listing) = root.list(None, Some("ron")) else {
        return Vec::new();
    };
    listing
        .files
        .into_iter()
        .filter(|file| {
            root.read_to_string(file)
                .is_ok_and(|text| ContentKind::detect(file, &text) == Some(ContentKind::Scene))
        })
        .collect()
}

/// The light probes the scene file `scene` names, if it names some: those of the loaded scene,
/// or, when it does not load (its check reports why), the value written in its
/// `environment.probes`, read on its own.
fn scene_probes(root: &ContentRoot, registry: &Registry, scene: &AssetPath) -> Option<SceneProbes> {
    let text = root.read_to_string(scene).ok()?;
    let (probes, volume, loads) = match ferro_scene::load_scene(root, registry, scene) {
        Ok(data) => (
            data.environment.probes?,
            data.environment.probe_volume,
            true,
        ),
        Err(_) => (written_probes(scene, &text)?, None, false),
    };
    Some(SceneProbes {
        scene: scene.clone(),
        text,
        probes: probes.without_label(),
        loads,
        volume,
    })
}

/// The file on disk that `probes` names with another letter case, if there is one.
fn spelled_on_disk(root: &ContentRoot, probes: &AssetPath) -> Option<AssetPath> {
    match root.resolve(probes) {
        Err(ContentError::WrongCase { actual, .. }) => AssetPath::parse(&actual).ok(),
        _ => None,
    }
}

/// The probe file named by the `environment.probes` written in the text of `scene`, if it parses.
fn written_probes(scene: &AssetPath, text: &str) -> Option<AssetPath> {
    RonSlice::document(scene.path(), text)
        .field(PROBES_FIELD)?
        .parse::<Option<AssetPath>>()
        .ok()
        .flatten()
}

/// The problems between the scene `found` and its probe file: missing or with another letter
/// case (an error at the reference), not a probe file (its own error), and, when the scene
/// loads, without a volume to bake it again, baked from another volume or from another scene
/// input (warnings).
fn check_scene(game: &Game, root: &ContentRoot, found: &SceneProbes) -> Vec<Diagnostic> {
    let SceneProbes {
        scene,
        probes,
        loads,
        volume,
        ..
    } = found;
    if let Err(error) = root.resolve(probes) {
        let about = error.to_diagnostic();
        let hint = match error {
            ContentError::NotFound { .. } => format!(" (run `ferro bake {scene}` to bake them)"),
            // `ferro bake` writes no file under another spelling of a name on disk (ADR-0093).
            ContentError::WrongCase { .. } => {
                format!(" (fix the letter case in `{PROBES_FIELD}`, or name another file)")
            }
            _ => String::new(),
        };
        let mut diagnostic = Diagnostic::error(format!("{}{hint}", about.message));
        diagnostic.expected = about.expected;
        diagnostic.found = about.found;
        return vec![at_reference(found, diagnostic)];
    }
    let file = match read(root, probes) {
        Ok(file) => file,
        Err(diagnostic) => return vec![diagnostic],
    };
    if !loads {
        // Its volume and its bake input are unknown until its own errors are fixed.
        return Vec::new();
    }
    let Some(volume) = volume else {
        return vec![at_reference(
            found,
            Diagnostic::warning(format!(
                "the scene names the light probes `{probes}` but has no `probe_volume`: `ferro \
                 bake` cannot bake them again"
            ))
            .expected("a `ProbeVolume(min, max, spacing)` in the environment")
            .found("nothing"),
        )];
    };
    let mut diagnostics = Vec::new();
    let counts = volume.counts(volume.spacing);
    let grid = &file.grid;
    if (grid.min, grid.max, grid.counts) != (volume.min, volume.max, counts) {
        diagnostics.push(
            Diagnostic::warning(format!(
                "the light probes are not the grid of the probe volume of `{scene}` (baked from \
                 another volume, or with --counts or --spacing): run `ferro bake {scene}`"
            ))
            .in_file(probes.path())
            .expected(describe(volume.min, volume.max, counts))
            .found(describe(grid.min, grid.max, grid.counts)),
        );
    }
    if let Some(record) = file.bake
        && let Some(now) = current_hash(game, root, scene, &file, &record)
        && now != record.input_hash
    {
        diagnostics.push(
            Diagnostic::warning(format!(
                "the light probes are older than `{scene}`: its geometry, materials, lights or \
                 sky changed after the bake; run `ferro bake {scene}`"
            ))
            .in_file(probes.path())
            .field("bake.input_hash")
            .expected(format!("{now}, the input hash of the scene as it is now"))
            .found(record.input_hash.to_string()),
        );
    }
    diagnostics
}

/// `diagnostic` about the reference to the probes in the scene: file, line and column of the
/// value of `environment.probes`, and the field.
fn at_reference(found: &SceneProbes, diagnostic: Diagnostic) -> Diagnostic {
    let diagnostic = diagnostic.in_file(found.scene.path()).field(PROBES_FIELD);
    match SourceMap::new(&found.text)
        .find(PROBES_FIELD)
        .and_then(|location| location.value)
    {
        Some(at) => diagnostic.at(at.line, at.column),
        None => diagnostic,
    }
}

/// The input hash of the scene `scene` as it is now, with the grid and quality recorded in
/// `file` (ADR-0191), or `None` when its bake input cannot be made (its problems are reported
/// elsewhere).
fn current_hash(
    game: &Game,
    root: &ContentRoot,
    scene: &AssetPath,
    file: &ProbeFile,
    record: &BakeRecord,
) -> Option<Hash64> {
    let built = game.scene_app(root, scene, None).ok()?;
    let input = bake_input(built.app.world(), root);
    if !input.is_complete() {
        return None;
    }
    let settings = BakeSettings {
        samples_per_probe: record.samples_per_probe,
        bounces: record.bounces,
        seed: record.seed,
        ..BakeSettings::new(file.grid.min, file.grid.max, file.grid.counts)
    };
    Some(bake::input_hash(&input.scene, &settings))
}

/// `(-1, 0, -1) to (1, 2, 1), 3 x 2 x 3 probes`.
fn describe(min: [f32; 3], max: [f32; 3], counts: [u32; 3]) -> String {
    format!(
        "({}, {}, {}) to ({}, {}, {}), {} x {} x {} probes",
        min[0], min[1], min[2], max[0], max[1], max[2], counts[0], counts[1], counts[2]
    )
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{describe, is_probe_file};

    #[test]
    fn probe_files_are_found_by_their_extension() {
        let path = |text: &str| AssetPath::parse(text).expect("path");
        assert!(is_probe_file(&path("baked/range_a.probes")));
        assert!(is_probe_file(&path("baked/A.PROBES")));
        assert!(!is_probe_file(&path("baked/range_a.ron")));
        assert_eq!(
            describe([-1.0, 0.0, -1.0], [1.0, 2.5, 1.0], [3, 2, 3]),
            "(-1, 0, -1) to (1, 2.5, 1), 3 x 2 x 3 probes"
        );
    }
}
