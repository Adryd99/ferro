//! `ferro sheet <scene> [--cameras a,b,c] [--views lit,albedo,normals] [--tick N]`: one contact
//! sheet with a labeled cell per camera and view (design §6, §9, ADR-0111).

use std::path::{Path, PathBuf};

use clap::Args;
use ferro_app::render::{
    CameraChoice, ExtractError, Offscreen, ShotError, ShotSidecar, ShotSpec, View, camera_entities,
    sheet_stem,
};
use ferro_core::{Hash64, Tick};
use ferro_ecs::World;
use ferro_render::AdapterInfo;
use ferro_testkit::{RgbaImage, SheetCell, SheetOptions, contact_sheet};
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::commands::shot::ticks_for;
use crate::games::Project;
use crate::offscreen::{
    self, AdapterLine, RenderOutput, SHOTS_DIR, ShotTicks, Warnings, shot_failure,
};
use crate::output::{self, Exit, Failure};
use crate::scenes;
use crate::set::Assignment;

/// Default cell size: half the golden size, so that a 3 x 3 sheet stays readable at once.
const CELL_SIZE: (u32, u32) = (480, 270);

/// Arguments of `ferro sheet`.
#[derive(Debug, Args)]
pub struct SheetArgs {
    /// Scene to capture: a scene file in the content folder (`scenes/range_a.ron`) or
    /// `builtin:<name>`.
    pub scene: String,

    /// Camera entities, comma separated, one row each (default: every camera, in entity order).
    #[arg(long, value_name = "A,B,...", value_delimiter = ',')]
    pub cameras: Vec<String>,

    /// Views, comma separated, one column each: `lit` and the debug views (`albedo`,
    /// `normals`, `roughness`, `metallic`, `lighting`, `shadow_cascades`, `light_clusters`,
    /// `overdraw`, `wireframe`, `ao`, `probes`).
    #[arg(
        long,
        value_name = "V1,V2,...",
        value_delimiter = ',',
        default_value = "lit"
    )]
    pub views: Vec<View>,

    /// The state at tick N: after the Commands phase of tick N (N + 1 ticks run); without it,
    /// the state right after loading.
    #[arg(long, value_name = "N")]
    pub tick: Option<u64>,

    /// Width of each cell in pixels.
    #[arg(long, value_name = "W", default_value_t = CELL_SIZE.0,
          value_parser = clap::value_parser!(u32).range(1..=4096))]
    pub width: u32,

    /// Height of each cell in pixels.
    #[arg(long, value_name = "H", default_value_t = CELL_SIZE.1,
          value_parser = clap::value_parser!(u32).range(1..=4096))]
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

/// The sheet in the JSON output.
#[derive(Debug, Serialize)]
struct SheetLine {
    tick: Option<u64>,
    /// Rows.
    cameras: Vec<String>,
    /// Columns.
    views: Vec<String>,
    /// Size of each cell.
    width: u32,
    height: u32,
    state_hash: Hash64,
    png: String,
    json: String,
}

/// The JSON written next to the sheet: what each cell shows, with its shot sidecar.
#[derive(Debug, Serialize)]
struct SheetSidecar<'a> {
    scene: &'a str,
    tick: Option<Tick>,
    state_hash: Hash64,
    cameras: &'a [String],
    views: Vec<String>,
    adapter: &'a AdapterInfo,
    cells: Vec<ShotSidecar>,
}

/// What the sheet shows of a world.
struct Layout<'a> {
    cameras: &'a [String],
    views: &'a [View],
    width: u32,
    height: u32,
}

/// The grid of the sheet: one column per view, so one row per camera (ADR-0111), even with a
/// single view, under `title`.
fn sheet_options(views: usize, title: String) -> SheetOptions {
    SheetOptions {
        columns: u32::try_from(views).ok().filter(|columns| *columns > 0),
        title: Some(title),
        ..SheetOptions::default()
    }
}

/// Captures every cell of `world`, composes and writes the sheet; returns its files and line.
fn capture_sheet(
    offscreen: &mut Offscreen,
    world: &World,
    layout: &Layout<'_>,
    scene: &str,
    tick: Option<Tick>,
    out: &Path,
    warnings: &mut Warnings,
) -> Result<(Vec<String>, SheetLine), Failure> {
    // Every camera of the world by entity (unnamed ones too), or the ones named.
    let rows: Vec<CameraChoice> = if layout.cameras.is_empty() {
        camera_entities(world)
            .into_iter()
            .map(CameraChoice::Entity)
            .collect()
    } else {
        layout
            .cameras
            .iter()
            .map(|name| CameraChoice::Named(name.clone()))
            .collect()
    };
    if rows.is_empty() {
        return Err(shot_failure(ShotError::Camera(ExtractError::NoCamera)));
    }
    let state_hash = offscreen::state_hash(world)?;
    let mut cameras = Vec::with_capacity(rows.len());
    let mut images = Vec::new();
    let mut cells = Vec::new();
    for camera in rows {
        let mut name = None;
        for view in layout.views {
            let spec = ShotSpec {
                camera: camera.clone(),
                view: *view,
                width: layout.width,
                height: layout.height,
            };
            let shot = offscreen.capture(world, &spec).map_err(shot_failure)?;
            warnings.log(&shot);
            let image = &shot.capture.image;
            let rgba = RgbaImage::from_raw(image.width(), image.height(), image.pixels().to_vec())
                .ok_or_else(|| Failure::internal("a captured image has an unexpected size"))?;
            images.push((format!("{} {view}", shot.camera), rgba));
            cells.push(ShotSidecar::new(scene, tick, state_hash, &shot));
            name = Some(shot.camera);
        }
        cameras.extend(name);
    }
    let sheet_cells: Vec<SheetCell<'_>> = images
        .iter()
        .map(|(label, image)| SheetCell::new(label, image))
        .collect();
    let tick_label = tick.map_or_else(
        || "after loading".to_owned(),
        |tick| format!("tick {}", tick.0),
    );
    let options = sheet_options(layout.views.len(), format!("{scene} {tick_label}"));
    let sheet = contact_sheet(&sheet_cells, &options)
        .map_err(|error| Failure::usage(format!("cannot compose the sheet: {error}")))?;
    let stem = sheet_stem(tick);
    let png = format!("{SHOTS_DIR}/{stem}.png");
    let json = format!("{SHOTS_DIR}/{stem}.json");
    ferro_testkit::image_io::save_png(&offscreen::on_disk(out, &png), &sheet)
        .map_err(|error| Failure::io(error.to_string()))?;
    let views: Vec<String> = layout
        .views
        .iter()
        .map(|view| view.name().to_owned())
        .collect();
    let sidecar = SheetSidecar {
        scene,
        tick,
        state_hash,
        cameras: &cameras,
        views: views.clone(),
        adapter: offscreen.adapter(),
        cells,
    };
    let mut text = serde_json::to_string_pretty(&sidecar)
        .map_err(|error| Failure::internal(format!("cannot serialize the sidecar: {error}")))?;
    text.push('\n');
    offscreen::write_text(&offscreen::on_disk(out, &json), &text)?;
    tracing::info!(tick = tick.map(|tick| tick.0), file = %png, "contact sheet written");
    let line = SheetLine {
        tick: tick.map(|tick| tick.0),
        cameras,
        views,
        width: layout.width,
        height: layout.height,
        state_hash,
        png: png.clone(),
        json: json.clone(),
    };
    Ok((vec![png, json], line))
}

/// Captures the sheet and prints the summary.
pub fn run(args: &SheetArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let ticks = ticks_for(args.tick)?;
    let project = Project::select(global)?;
    let mut loaded = scenes::load_with_input(
        &project,
        &args.scene,
        args.seed,
        &args.set,
        args.input.as_deref(),
    )?;
    let mut offscreen = offscreen::open(&project)?;
    // Effects and their pipelines before the first capture (ADR-0193).
    offscreen.preload(loaded.app.world());
    let layout = Layout {
        cameras: &args.cameras,
        views: &args.views,
        width: args.width,
        height: args.height,
    };
    let at = ShotTicks::from([args.tick]);
    let scene = loaded.id.clone();
    let mut warnings = Warnings::default();
    let mut sheets = Vec::new();
    let report = offscreen::simulate(&mut loaded, &args.out, ticks, None, &at, {
        let offscreen = &mut offscreen;
        let sheets = &mut sheets;
        move |world, tick| {
            let (files, line) = capture_sheet(
                offscreen,
                world,
                &layout,
                &scene,
                tick,
                &args.out,
                &mut warnings,
            )?;
            sheets.push(line);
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
        shots: &sheets,
    };
    if global.json {
        output::print_success("sheet", &summary)?;
    } else {
        let mut text = format!(
            "{}: {} ticks, rendered on {} ({:?})",
            summary.scene, summary.ticks, summary.adapter.name, summary.adapter.backend
        );
        for sheet in &sheets {
            text.push_str(&format!(
                "\n  {} ({} x {}: cameras {}, views {})",
                offscreen::on_disk(&args.out, &sheet.png).display(),
                sheet.cameras.len(),
                sheet.views.len(),
                sheet.cameras.join(", "),
                sheet.views.join(", ")
            ));
        }
        text.push_str(&format!("\nrun files in {}", summary.out_dir));
        output::print_text(&text)?;
    }
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use ferro_testkit::{Rgba, RgbaImage, SheetCell, contact_sheet};

    use super::sheet_options;

    #[test]
    fn rows_are_cameras_and_columns_are_views() {
        let cell = RgbaImage::from_pixel(96, 54, Rgba([90, 120, 200, 255]));
        let sheet = |cameras: usize, views: usize| {
            let cells: Vec<SheetCell<'_>> = (0..cameras * views)
                .map(|_| SheetCell::new("cam lit", &cell))
                .collect();
            contact_sheet(&cells, &sheet_options(views, "scene".to_owned()))
                .expect("a sheet")
                .dimensions()
        };
        // One view: the cameras go down one column, not into a square-ish grid.
        let (width, height) = sheet(2, 1);
        assert!(width < 2 * 96 && height > 2 * 54, "{width}x{height}");
        let (width, height) = sheet(3, 1);
        assert!(width < 2 * 96 && height > 3 * 54, "{width}x{height}");
        // Three views: three columns for each camera row.
        let (width, height) = sheet(1, 3);
        assert!(width > 3 * 96 && height < 2 * 54 + 60, "{width}x{height}");
    }
}
