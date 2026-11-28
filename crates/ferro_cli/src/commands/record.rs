//! `ferro record <scene> [--out FILE]`: plays a scene in a window and records the session's
//! input (design §8, §9; ADR-0051, ADR-0112). The recording goes to
//! `recordings/<scene>-NNN.input.ron` in the content folder by default (the first free number),
//! where `ferro sim <scene> --input recordings/<scene>-NNN.input.ron` finds it.

use std::path::PathBuf;

use clap::Args;
use ferro_app::session::default_recording;

use crate::cli::GlobalArgs;
use crate::commands::run::{PlayArgs, play};
use crate::games::Project;
use crate::output::{Exit, Failure};

/// Arguments of `ferro record`.
#[derive(Debug, Args)]
pub struct RecordArgs {
    /// What to play and how.
    #[command(flatten)]
    pub play: PlayArgs,

    /// The recording file (default: `recordings/<scene>-NNN.input.ron` in the content folder,
    /// with the first number not taken).
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,

    /// Output directory for run.json, events.jsonl, metrics.jsonl, hashes.jsonl and
    /// snapshot.json.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub run_out: PathBuf,
}

/// Plays the scene, records it and prints the summary.
pub fn run(args: &RecordArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let file = match &args.out {
        Some(file) => file.clone(),
        None => {
            let project = Project::select(global)?;
            let root = project.content()?;
            let scene = project.content_path(&args.play.scene)?;
            default_recording(root, &scene)
        }
    };
    play("record", global, &args.play, &args.run_out, Some(file))
}
