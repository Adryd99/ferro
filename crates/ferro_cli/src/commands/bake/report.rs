//! The result of `ferro bake` (ADR-0192): the `data` of the JSON envelope and the text printed
//! without `--json`. Times vary between runs; the probe file never holds them.

use std::path::Path;

use ferro_app::render::{BakeInput, LeftOut};
use ferro_core::Hash64;
use ferro_render::bake::{self, BakeEnvironment, BakeSettings, ProbeFile};
use ferro_scene::ProbeVolume;
use serde::Serialize;

/// The scene's probe volume.
#[derive(Debug, Serialize)]
pub struct VolumeLine {
    /// The first probe.
    pub min: [f32; 3],
    /// The last probe.
    pub max: [f32; 3],
    /// The largest distance between neighbouring probes the scene asks for.
    pub spacing: f32,
}

/// The grid that was baked.
#[derive(Debug, Serialize)]
pub struct GridLine {
    /// The first probe.
    pub min: [f32; 3],
    /// The last probe.
    pub max: [f32; 3],
    /// Probes along x, y and z.
    pub counts: [u32; 3],
    /// Probes in all.
    pub probes: usize,
}

/// The quality of the bake.
#[derive(Debug, Serialize)]
pub struct SettingsLine {
    /// Directions traced from every probe.
    pub samples_per_probe: u32,
    /// Reflections per path.
    pub bounces: u32,
    /// Seed of the probes' random numbers.
    pub seed: u64,
}

/// What the bake saw of the scene.
#[derive(Debug, Serialize)]
pub struct InputLine<'a> {
    /// The entities whose meshes were baked, in entity order.
    pub entities: &'a [String],
    /// Their triangles.
    pub triangles: usize,
    /// Their distinct materials.
    pub materials: usize,
    /// Static local lights.
    pub lights: usize,
    /// `sky` (the procedural sky) or `map` (the sky image).
    pub environment: &'static str,
    /// The entities left out, with the reason.
    pub left_out: &'a [LeftOut],
}

/// What the bake did.
#[derive(Debug, Serialize)]
pub struct ResultLine {
    /// Probes found inside geometry and filled from their neighbours.
    pub invalid_probes: usize,
    /// Triangles in the BVH (those without area are left out).
    pub bvh_triangles: usize,
    /// Nodes of the BVH.
    pub bvh_nodes: usize,
    /// Rays traced.
    pub rays: u64,
    /// Worker threads used.
    pub threads: usize,
}

/// Real times.
#[derive(Debug, Serialize)]
pub struct TimingsLine {
    /// Loading the scene and extracting the bake input, in milliseconds.
    pub extract_ms: f64,
    /// Preparing the scene and building the BVH, in seconds.
    pub build_seconds: f64,
    /// Tracing the probes, in seconds.
    pub trace_seconds: f64,
    /// Writing the file, in milliseconds.
    pub write_ms: f64,
    /// Rays per second of tracing.
    pub rays_per_second: f64,
}

/// `data` of `ferro bake --json`.
#[derive(Debug, Serialize)]
pub struct BakeSummary<'a> {
    /// The scene.
    pub scene: &'a str,
    /// The probe file: its content path, or its path on disk outside the content folder.
    pub file: String,
    /// The probe file on disk.
    pub path: String,
    /// Its size.
    pub bytes: u64,
    /// Whether the scene's `environment.probes` names this file.
    pub referenced: bool,
    /// The scene's probe volume.
    pub volume: VolumeLine,
    /// The grid baked.
    pub grid: GridLine,
    /// The quality of the bake.
    pub settings: SettingsLine,
    /// The hash of the input and settings, recorded in the file (ADR-0191).
    pub input_hash: Hash64,
    /// What the bake saw.
    pub input: InputLine<'a>,
    /// What the bake did.
    pub result: ResultLine,
    /// Real times.
    pub timings: TimingsLine,
}

impl<'a> BakeSummary<'a> {
    /// The summary of the bake of `scene` written to `(file, path, bytes, referenced)`.
    pub fn new(
        scene: &'a str,
        (file, path, bytes, referenced): (&str, &Path, u64, bool),
        (volume, settings): (&ProbeVolume, &BakeSettings),
        input: &'a BakeInput,
        baked: &bake::BakeOutput,
        probes: &ProbeFile,
        (extract_ms, write_ms): (f64, f64),
    ) -> Self {
        let report = &baked.report;
        Self {
            scene,
            file: file.to_owned(),
            path: path.display().to_string(),
            bytes,
            referenced,
            volume: VolumeLine {
                min: volume.min,
                max: volume.max,
                spacing: volume.spacing,
            },
            grid: GridLine {
                min: baked.grid.min,
                max: baked.grid.max,
                counts: baked.grid.counts,
                probes: report.probes,
            },
            settings: SettingsLine {
                samples_per_probe: settings.samples_per_probe,
                bounces: settings.bounces,
                seed: settings.seed,
            },
            input_hash: probes.bake.map_or_else(
                || bake::input_hash(&input.scene, settings),
                |b| b.input_hash,
            ),
            input: InputLine {
                entities: &input.baked,
                triangles: input.scene.triangles.len(),
                materials: input.scene.materials.len(),
                lights: input.scene.lights.len(),
                environment: match input.scene.environment {
                    BakeEnvironment::Sky(_) => "sky",
                    BakeEnvironment::Map { .. } => "map",
                },
                left_out: &input.left_out,
            },
            result: ResultLine {
                invalid_probes: report.invalid_probes.len(),
                bvh_triangles: report.triangles,
                bvh_nodes: report.bvh_nodes,
                rays: report.rays,
                threads: report.threads,
            },
            timings: TimingsLine {
                extract_ms,
                build_seconds: report.build_seconds,
                trace_seconds: report.trace_seconds,
                write_ms,
                rays_per_second: report.rays_per_second().round(),
            },
        }
    }
}

/// The text printed without `--json`.
pub fn human_summary(summary: &BakeSummary<'_>) -> String {
    let grid = &summary.grid;
    let [x, y, z] = grid.counts;
    let mut text = format!(
        "{}: baked {} probes ({x} x {y} x {z} from {} to {}) in {:.2} s on {} threads",
        summary.scene,
        grid.probes,
        vector(grid.min),
        vector(grid.max),
        summary.timings.build_seconds + summary.timings.trace_seconds,
        summary.result.threads
    );
    let input = &summary.input;
    let sky = if input.environment == "map" {
        "the sky image"
    } else {
        "the procedural sky"
    };
    text.push_str(&format!(
        "\n  input: {} entities, {} triangles, {} materials, {} local lights, {sky}",
        input.entities.len(),
        input.triangles,
        input.materials,
        input.lights
    ));
    if !input.left_out.is_empty() {
        text.push_str(&format!("; left out: {}", left_out(input.left_out)));
    }
    let settings = &summary.settings;
    text.push_str(&format!(
        "\n  {} samples and {} bounces per probe, seed {}: {:.1} M rays/s; {} probes inside \
         geometry took the light of their neighbours",
        settings.samples_per_probe,
        settings.bounces,
        settings.seed,
        summary.timings.rays_per_second / 1e6,
        summary.result.invalid_probes
    ));
    let used = if summary.referenced {
        ""
    } else {
        ", not used by the scene yet"
    };
    text.push_str(&format!(
        "\n  wrote {} ({} bytes{used}), input hash {}",
        summary.file, summary.bytes, summary.input_hash
    ));
    text
}

/// `bot_1/body, bot_1/head (moves (...)), glass (transparent ...)`: consecutive entities with
/// the same reason share it.
fn left_out(entries: &[LeftOut]) -> String {
    let mut groups: Vec<(Vec<&str>, &str)> = Vec::new();
    for entry in entries {
        match groups.last_mut() {
            Some((names, reason)) if *reason == entry.reason => names.push(&entry.entity),
            _ => groups.push((vec![&entry.entity], &entry.reason)),
        }
    }
    groups
        .iter()
        .map(|(names, reason)| format!("{} ({reason})", names.join(", ")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `(1, -0.25, 3.5)`.
fn vector(v: [f32; 3]) -> String {
    format!("({}, {}, {})", v[0], v[1], v[2])
}

#[cfg(test)]
mod tests {
    use ferro_app::render::LeftOut;

    use super::left_out;

    #[test]
    fn entities_left_out_for_the_same_reason_share_it() {
        let entry = |entity: &str, reason: &str| LeftOut {
            entity: entity.to_owned(),
            reason: reason.to_owned(),
        };
        let text = left_out(&[
            entry("bot/body", "moves"),
            entry("bot/head", "moves"),
            entry("glass", "transparent"),
            entry("player", "moves"),
        ]);
        assert_eq!(
            text,
            "bot/body, bot/head (moves), glass (transparent), player (moves)"
        );
    }
}
