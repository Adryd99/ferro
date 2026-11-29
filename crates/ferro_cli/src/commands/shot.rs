//! `ferro shot <scene> [--camera NAME] [--view VIEW] [--tick N]`: one PNG with its JSON sidecar,
//! of the state right after loading or at tick N (design §9, ADR-0111).

use std::path::PathBuf;

use clap::Args;
use ferro_app::render::{CameraChoice, DEFAULT_SIZE, ShotSpec, View};

use crate::cli::GlobalArgs;
use crate::commands::render::{Shots, shoot};
use crate::offscreen::ShotTicks;
use crate::output::{Exit, Failure};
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
    /// `roughness`, `metallic`, `lighting`, `shadow_cascades`, `light_clusters`, `overdraw`,
    /// `wireframe`, `ao`, `probes`).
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

    /// Replay this input recording (*.input.ron) while simulating: a path in the content folder
    /// (`recordings/a.input.ron`) or on disk. The scene runs at its tick rate.
    #[arg(long, value_name = "RECORDING")]
    pub input: Option<String>,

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
    let shots = Shots {
        spec: ShotSpec {
            camera: CameraChoice::from_name(args.camera.as_deref()),
            view: args.view,
            width: args.width,
            height: args.height,
        },
        ticks: ticks_for(args.tick)?,
        at: ShotTicks::from([args.tick]),
        hash_every: None,
        out: &args.out,
    };
    shoot(
        "shot",
        global,
        (&args.scene, args.seed, &args.set, args.input.as_deref()),
        &shots,
    )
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
