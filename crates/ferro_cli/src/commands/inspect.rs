//! `ferro inspect <scene> [--tick N] [--entity NAME] [--out FILE]`: the state of a scene as JSON
//! (design §9, ADR-0092, ADR-0099); the file is accepted by `ferro sim --from` and `ferro diff`.

use std::fs;
use std::path::PathBuf;

use clap::Args;
use ferro_core::{Hash64, suggest};
use ferro_ecs::{EntitySnapshot, Snapshot};
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};
use crate::scenes;
use crate::set::Assignment;
use crate::state;

/// Arguments of `ferro inspect`.
#[derive(Debug, Args)]
pub struct InspectArgs {
    /// Scene: a scene file in the content folder (`scenes/range_a.ron`) or `builtin:<name>`.
    pub scene: String,

    /// The state at tick N: after the Commands phase of tick N (N + 1 ticks run); without it,
    /// the state right after loading.
    #[arg(long, value_name = "N")]
    pub tick: Option<u64>,

    /// Print only this entity (the --out file still has the whole state).
    #[arg(long, value_name = "NAME")]
    pub entity: Option<String>,

    /// Write the whole snapshot to this file (for `ferro sim --from` and `ferro diff`).
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Change a field after loading: `[entity:]Component.field=value` or
    /// `Resource.field=value`. Repeatable.
    #[arg(long = "set", value_name = "[ENTITY:]PATH=VALUE")]
    pub set: Vec<Assignment>,
}

/// `data` of the JSON envelope of `ferro inspect`.
#[derive(Debug, Serialize)]
struct InspectOutput<'a> {
    scene: &'a str,
    tick: Option<u64>,
    next_tick: u64,
    hash: Hash64,
    entities: usize,
    out: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot: Option<&'a Snapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    entity: Option<&'a EntitySnapshot>,
}

/// Loads the scene, runs it to the requested tick and prints (or writes) its state.
pub fn run(args: &InspectArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let mut loaded = scenes::load_with(&project, &args.scene, args.seed, &args.set)?;
    let snapshot = state::snapshot_at(&mut loaded.app, args.tick, &loaded.id)?;
    let entity = match &args.entity {
        Some(name) => Some(find_entity(&snapshot, name)?),
        None => None,
    };
    if let Some(file) = &args.out {
        write(file, &snapshot)?;
    }
    let data = InspectOutput {
        scene: &loaded.id,
        tick: args.tick,
        next_tick: loaded.app.current_tick().0,
        hash: snapshot.hash(),
        entities: snapshot.entities.len(),
        out: args.out.as_ref().map(|file| file.display().to_string()),
        snapshot: (args.out.is_none() && entity.is_none()).then_some(&snapshot),
        entity,
    };
    if global.json {
        output::print_success("inspect", &data)?;
    } else if let Some(entity) = entity {
        output::print_text(&output::pretty(entity)?)?;
    } else if let Some(file) = &data.out {
        output::print_text(&format!(
            "{} {}: {} entities, state hash {}; snapshot written to {file}",
            data.scene,
            state::describe(args.tick),
            data.entities,
            data.hash
        ))?;
    } else {
        output::print_text(snapshot.to_pretty_json().trim_end())?;
    }
    Ok(Exit::Ok)
}

/// The entity called `name` in `snapshot`, or `not_found` with the closest name.
fn find_entity<'a>(snapshot: &'a Snapshot, name: &str) -> Result<&'a EntitySnapshot, Failure> {
    snapshot.entity(name).ok_or_else(|| {
        let names: Vec<&str> = snapshot
            .entities
            .iter()
            .filter_map(|entity| entity.name.as_deref())
            .collect();
        let hint = suggest(name, names.iter().copied())
            .map(|close| format!("did you mean `{close}`? "))
            .unwrap_or_default();
        Failure::not_found(format!(
            "no entity is called `{name}`; {hint}entities: {}",
            names.join(", ")
        ))
    })
}

/// Writes the indented snapshot to `file`, creating its folder.
fn write(file: &std::path::Path, snapshot: &Snapshot) -> Result<(), Failure> {
    if let Some(dir) = file.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|err| {
            Failure::io(format!(
                "cannot create the folder `{}`: {err}",
                dir.display()
            ))
        })?;
    }
    fs::write(file, snapshot.to_pretty_json())
        .map_err(|err| Failure::io(format!("cannot write `{}`: {err}", file.display())))
}
