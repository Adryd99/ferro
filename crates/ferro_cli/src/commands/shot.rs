//! `ferro shot <scene> [--camera NAME] [--view VIEW] [--tick N]`: one PNG with its JSON sidecar,
//! of the state right after loading or at tick N (design §9, ADR-0111).

use std::path::PathBuf;

use clap::Args;
use ferro_app::render::{CameraChoice, DEFAULT_SIZE, ShotSpec, View};

use crate::cli::GlobalArgs;
use crate::commands::render::{capture_one, human_summary};
use crate::games::Project;
use crate::offscreen::{self, AdapterLine, RenderOutput, ShotTicks, Warnings};
use crate::output::{self, Exit, Failure};
use crate::scenes;
use crate::set::Assignment;

/// Arguments of `ferro shot`.
#[derive(Debug, Args)]
pub struct ShotArgs {
    /// Scene to capture: a scene file in the content folder (`scenes/range_a.ron`) or
    /// `builtin:<name>`.
    pub scene: String,

    /// Camera entity to render from (default: the scene's primary camera, else the first).
    #[arg(long, value_name = "NAME")]
    pub camera: Option<String>,

    /// What the image shows: `lit` (the final image) or a debug view (`albedo`, `normals`,
    /// `roughness`, `metallic`, `lighting`).
    #[arg(long, value_name = "VIEW", default_value = "lit")]
    pub view: View,

    /// The state at tick N: after the Commands phase of tick N (N + 1 ticks run); without it,
    /// the state right after loading.
    #[arg(long, value_name = "N")]
    pub tick: Option<u64>,

    /// Image width in pixels.
    #[arg(long, value_name = "W", default_value_t = DEFAULT_SIZE.0,
          value_parser = clap::value_parser!(u32).range(1..=16384))]
    pub width: u32,

    /// Image height in pixels.
    #[arg(long, value_name = "H", default_value_t = DEFAULT_SIZE.1,
          value_parser = clap::value_parser!(u32).range(1..=16384))]
    pub height: u32,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Change a field after loading: `[entity:]Component.field=value` or
    /// `Resource.field=value`. Repeatable.
    #[arg(long = "set", value_name = "[ENTITY:]PATH=VALUE")]
    pub set: Vec<Assignment>,

    /// Output directory for the run files and `shots/`.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,
}

/// The ticks to run for the state at `tick` (N + 1), or 0 for the state after loading.
pub(crate) fn ticks_for(tick: Option<u64>) -> Result<u64, Failure> {
    match tick {
        None => Ok(0),
        Some(tick) => tick
            .checked_add(1)
            .ok_or_else(|| Failure::usage(format!("--tick {tick} is too large"))),
    }
}

/// Captures the shot and prints the summary.
pub fn run(args: &ShotArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let ticks = ticks_for(args.tick)?;
    let project = Project::select(global)?;
    let mut loaded = scenes::load_with(&project, &args.scene, args.seed, &args.set)?;
    let mut offscreen = offscreen::open(&project)?;
    let spec = ShotSpec {
        camera: CameraChoice::from_name(args.camera.as_deref()),
        view: args.view,
        width: args.width,
        height: args.height,
    };
    let at = ShotTicks::from([args.tick]);
    let scene = loaded.id.clone();
    let mut warnings = Warnings::default();
    let mut shots = Vec::new();
    let report = offscreen::simulate(&mut loaded, &args.out, ticks, None, &at, {
        let offscreen = &mut offscreen;
        let shots = &mut shots;
        move |world, tick| {
            let (files, line) = capture_one(
                offscreen,
                world,
                &spec,
                &scene,
                tick,
                &args.out,
                &mut warnings,
            )?;
            shots.push(line);
            Ok(files)
        }
    })?;
    let summary = RenderOutput {
        scene: &report.scene,
        seed: report.seed,
        tick_rate: report.tick_rate.hz(),
        ticks: report.completed_ticks,
        final_hash: report.final_hash,
        duration_ms: report.duration_ms,
        out_dir: args.out.display().to_string(),
        files: &report.files,
        adapter: AdapterLine::of(&offscreen),
        shots: &shots,
    };
    if global.json {
        output::print_success("shot", &summary)?;
    } else {
        output::print_text(&human_summary(&summary, &args.out))?;
    }
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::ticks_for;

    #[test]
    fn the_state_at_tick_n_runs_n_plus_one_ticks() {
        assert_eq!(ticks_for(None).ok(), Some(0));
        assert_eq!(ticks_for(Some(0)).ok(), Some(1));
        assert_eq!(ticks_for(Some(127)).ok(), Some(128));
        assert!(ticks_for(Some(u64::MAX)).is_err());
    }
}
