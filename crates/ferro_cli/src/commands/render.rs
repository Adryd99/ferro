//! `ferro render <scene> --shot T1,T2,...`: runs a scene headless like `ferro sim` and captures
//! a PNG with its JSON sidecar at each listed tick (design §9, ADR-0111).

use std::path::{Path, PathBuf};

use clap::Args;
use ferro_app::render::{
    CameraChoice, DEFAULT_SIZE, Offscreen, ShotSidecar, ShotSpec, View, shot_stem,
};
use ferro_core::Tick;
use ferro_ecs::World;

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::offscreen::{
    self, AdapterLine, RenderOutput, ShotLine, ShotTicks, Warnings, shot_failure,
};
use crate::output::{self, Exit, Failure};
use crate::scenes;
use crate::set::Assignment;

/// Arguments of `ferro render`.
#[derive(Debug, Args)]
pub struct RenderArgs {
    /// Scene to render: a scene file in the content folder (`scenes/range_a.ron`) or
    /// `builtin:<name>`.
    pub scene: String,

    /// Ticks to capture, comma separated: the state at tick T is after tick T runs.
    #[arg(long, value_name = "T1,T2,...", value_delimiter = ',', required = true)]
    pub shot: Vec<u64>,

    /// Camera entity to render from (default: the scene's primary camera, else the first).
    #[arg(long, value_name = "NAME")]
    pub camera: Option<String>,

    /// What the images show: `lit` (the final image) or a debug view (`albedo`, `normals`,
    /// `roughness`, `metallic`, `lighting`, `shadow_cascades`, `light_clusters`, `overdraw`,
    /// `wireframe`, `ao`, `probes`).
    #[arg(long, value_name = "VIEW", default_value = "lit")]
    pub view: View,

    /// Image width in pixels.
    #[arg(long, value_name = "W", default_value_t = DEFAULT_SIZE.0,
          value_parser = clap::value_parser!(u32).range(1..=16384))]
    pub width: u32,

    /// Image height in pixels.
    #[arg(long, value_name = "H", default_value_t = DEFAULT_SIZE.1,
          value_parser = clap::value_parser!(u32).range(1..=16384))]
    pub height: u32,

    /// Ticks to run (default: up to the last shot); every shot must be below it.
    #[arg(long, value_name = "N")]
    pub ticks: Option<u64>,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Replay this input recording (*.input.ron) while simulating: a path in the content folder
    /// (`recordings/a.input.ron`) or on disk. The scene runs at its tick rate.
    #[arg(long, value_name = "RECORDING")]
    pub input: Option<String>,

    /// Change a field before running: `[entity:]Component.field=value` or
    /// `Resource.field=value`. Repeatable.
    #[arg(long = "set", value_name = "[ENTITY:]PATH=VALUE")]
    pub set: Vec<Assignment>,

    /// Output directory for the run files and `shots/`.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,

    /// Also record the state hash every K ticks in hashes.jsonl (the last tick always is).
    #[arg(long, value_name = "K", value_parser = clap::value_parser!(u64).range(1..))]
    pub hash_every: Option<u64>,
}

/// The number of ticks a render runs: `--ticks`, or up to the last shot.
fn ticks_to_run(shots: &[u64], ticks: Option<u64>) -> Result<u64, Failure> {
    let last = shots.iter().copied().max().unwrap_or(0);
    let needed = last
        .checked_add(1)
        .ok_or_else(|| Failure::usage(format!("--shot {last} is too large")))?;
    match ticks {
        None => Ok(needed),
        Some(ticks) if ticks >= needed => Ok(ticks),
        Some(ticks) => Err(Failure::usage(format!(
            "--ticks {ticks} runs ticks 0 to {}, but --shot {last} needs at least {needed}",
            ticks.saturating_sub(1)
        ))),
    }
}

/// Captures one shot of `world` and writes it; returns the files and the line of the output.
fn capture_one(
    offscreen: &mut Offscreen,
    world: &World,
    spec: &ShotSpec,
    scene: &str,
    tick: Option<Tick>,
    out: &Path,
    warnings: &mut Warnings,
) -> Result<(Vec<String>, ShotLine), Failure> {
    let shot = offscreen.capture(world, spec).map_err(shot_failure)?;
    warnings.log(&shot);
    let state_hash = offscreen::state_hash(world)?;
    let sidecar = ShotSidecar::new(scene, tick, state_hash, &shot);
    let stem = shot_stem(&shot.camera, tick, spec.view);
    let [png, json] = offscreen::write_shot(out, &stem, &shot, &sidecar)?;
    tracing::info!(
        tick = tick.map(|tick| tick.0),
        camera = %shot.camera,
        view = %spec.view,
        file = %png,
        "captured"
    );
    let line = ShotLine {
        tick: tick.map(|tick| tick.0),
        camera: shot.camera,
        view: spec.view.name().to_owned(),
        width: spec.width,
        height: spec.height,
        state_hash,
        png: png.clone(),
        json: json.clone(),
    };
    Ok((vec![png, json], line))
}

/// What `ferro render` and `ferro shot` capture.
pub(crate) struct Shots<'a> {
    /// The camera, view and size of every image.
    pub(crate) spec: ShotSpec,
    /// Ticks to run.
    pub(crate) ticks: u64,
    /// When to capture.
    pub(crate) at: ShotTicks,
    /// Hash interval of `hashes.jsonl`.
    pub(crate) hash_every: Option<u64>,
    /// The output directory.
    pub(crate) out: &'a Path,
}

/// Loads `scene`, opens the GPU, runs the scene capturing `shots` and prints the summary of
/// `command`.
pub(crate) fn shoot(
    command: &str,
    global: &GlobalArgs,
    (scene, seed, set, input): (&str, Option<u64>, &[Assignment], Option<&str>),
    shots: &Shots<'_>,
) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let mut loaded = scenes::load_with_input(&project, scene, seed, set, input)?;
    let mut offscreen = offscreen::open(&project)?;
    // Effects and their pipelines before the first capture (ADR-0193).
    offscreen.preload(loaded.app.world());
    let id = loaded.id.clone();
    let mut warnings = Warnings::default();
    let mut lines = Vec::new();
    let report = offscreen::simulate(
        &mut loaded,
        shots.out,
        shots.ticks,
        shots.hash_every,
        &shots.at,
        |world, tick| {
            let (files, line) = capture_one(
                &mut offscreen,
                world,
                &shots.spec,
                &id,
                tick,
                shots.out,
                &mut warnings,
            )?;
            lines.push(line);
            Ok(files)
        },
    )?;
    let summary = RenderOutput {
        scene: &report.scene,
        seed: report.seed,
        tick_rate: report.tick_rate.hz(),
        ticks: report.completed_ticks,
        final_hash: report.final_hash,
        duration_ms: report.duration_ms,
        out_dir: shots.out.display().to_string(),
        files: &report.files,
        adapter: AdapterLine::of(&offscreen),
        shots: &lines,
    };
    if global.json {
        output::print_success(command, &summary)?;
    } else {
        output::print_text(&human_summary(&summary, shots.out))?;
    }
    Ok(Exit::Ok)
}

/// Runs the scene, captures the shots and prints the summary.
pub fn run(args: &RenderArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let shots = Shots {
        spec: ShotSpec {
            camera: CameraChoice::from_name(args.camera.as_deref()),
            view: args.view,
            width: args.width,
            height: args.height,
        },
        ticks: ticks_to_run(&args.shot, args.ticks)?,
        at: args.shot.iter().map(|tick| Some(*tick)).collect(),
        hash_every: args.hash_every,
        out: &args.out,
    };
    shoot(
        "render",
        global,
        (&args.scene, args.seed, &args.set, args.input.as_deref()),
        &shots,
    )
}

/// The text printed without `--json`.
fn human_summary(summary: &RenderOutput<'_, &Vec<ShotLine>>, out: &Path) -> String {
    let hash = summary
        .final_hash
        .map_or_else(|| "none".to_owned(), |hash| hash.to_string());
    let mut text = format!(
        "{}: {} ticks at {} Hz, seed {}, final hash {hash}\nrendered on {} ({:?})",
        summary.scene,
        summary.ticks,
        summary.tick_rate,
        summary.seed,
        summary.adapter.name,
        summary.adapter.backend
    );
    for shot in summary.shots {
        let tick = shot
            .tick
            .map_or_else(|| "after loading".to_owned(), |tick| format!("tick {tick}"));
        text.push_str(&format!(
            "\n  {} ({tick}, {}, {}, {}x{})",
            offscreen::on_disk(out, &shot.png).display(),
            shot.camera,
            shot.view,
            shot.width,
            shot.height
        ));
    }
    text.push_str(&format!("\nrun files in {}", summary.out_dir));
    text
}

#[cfg(test)]
mod tests {
    use super::ticks_to_run;

    #[test]
    fn a_render_runs_up_to_its_last_shot_unless_told_otherwise() {
        assert_eq!(ticks_to_run(&[64, 0, 12], None).ok(), Some(65));
        assert_eq!(ticks_to_run(&[0], None).ok(), Some(1));
        assert_eq!(ticks_to_run(&[10], Some(100)).ok(), Some(100));
        let short = ticks_to_run(&[10], Some(10)).expect_err("too short");
        assert_eq!(
            short.message,
            "--ticks 10 runs ticks 0 to 9, but --shot 10 needs at least 11"
        );
        assert!(ticks_to_run(&[u64::MAX], None).is_err());
    }
}
