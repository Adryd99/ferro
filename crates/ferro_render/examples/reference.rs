//! Renders the style reference scene (ADR-0106) offscreen: one PNG (with its JSON sidecar) per
//! camera, and on request the debug views of those cameras, the contact sheet of the
//! look validation (AgX against ACES fitted and the feature toggles) and per-pass GPU timings.
//!
//! ```text
//! cargo run --release -p ferro_render --example reference -- [OUTPUT_DIR] [--software]
//!     [--size WxH] [--style FILE] [--prefix NAME] [--camera NAME]... [--views] [--sheet]
//!     [--probes] [--timings FRAMES]
//! ```
//!
//! - `--prefix NAME` starts every file name with NAME (`--prefix m4-` gives `m4-overview.png`).
//! - `--camera NAME` renders only the camera NAME (repeatable; default: all four).
//! - `--views` adds `<camera>-<view>.png` for the diagnostic debug views of those cameras.
//! - `--sheet` writes `contact-sheet.png`: the default look (AgX) against ACES fitted, without
//!   shadows, SSAO, bloom or indirect light, and the enemy highlight, for the user's look
//!   validation (M4 DoD); with `--views` also `views-sheet.png`, the final image and the
//!   diagnostic views of the first camera.
//! - `--probes` lights the scene with a 25 x 5 x 25 light probe grid over the courtyard whose
//!   probes all see the sky gradient (the reference scene has none, ADR-0102): the cost of
//!   probe sampling until `ferro bake` (M10) writes real grids.
//! - `--timings FRAMES` renders every camera 3 times to warm up (the first frame compiles the
//!   shaders) and FRAMES more times, then prints the median GPU time of every pass and of the
//!   whole frame (the sum of the passes' timestamps), and writes them to `timings.json`. Build
//!   with `--release` for real numbers; GPU clocks vary between runs, so repeat a measurement.
//!
//! The adapter follows `WGPU_BACKEND` / `WGPU_ADAPTER_NAME` (ADR-0023); `--software` forces the
//! fallback adapter. `--style` applies a style file (ADR-0105). The default output folder is
//! `target/reference`. Logs go to stderr, filtered by `RUST_LOG` (default `warn`).

#[path = "support/look.rs"]
mod look;

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ferro_core::math::Vec3;
use ferro_render::reference::{self, ENEMY, ReferenceScene};
use ferro_render::{
    AdapterRequest, BloomSettings, Capture, DebugView, FrameMetrics, Gpu, Highlight, ProbeGrid,
    ProbeGridHandle, RenderSettings, Renderer, ShadowSettings, SsaoSettings, Tonemapper, sh,
};
use ferro_testkit::{RgbaImage, SheetCell, SheetOptions, contact_sheet};
use look::{init_logging, parse_size};
use serde::Serialize;

const USAGE: &str = "usage: reference [OUTPUT_DIR] [--software] [--size WxH] [--style FILE] \
                     [--prefix NAME] [--camera NAME]... [--views] [--sheet] [--probes] \
                     [--timings FRAMES]";

/// Frames rendered before timing: the first one compiles the pipelines.
const WARMUP_FRAMES: u32 = 3;

struct Options {
    out: PathBuf,
    request: AdapterRequest,
    width: u32,
    height: u32,
    style: Option<PathBuf>,
    prefix: String,
    cameras: Vec<String>,
    views: bool,
    sheet: bool,
    probes: bool,
    timings: Option<u32>,
}

fn options() -> Result<Option<Options>, Box<dyn Error>> {
    let mut options = Options {
        out: PathBuf::from("target/reference"),
        request: AdapterRequest::from_env(),
        width: 960,
        height: 540,
        style: None,
        prefix: String::new(),
        cameras: Vec::new(),
        views: false,
        sheet: false,
        probes: false,
        timings: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--software" => options.request = options.request.software(),
            "--size" => {
                let value = args.next().unwrap_or_default();
                (options.width, options.height) = parse_size(&value)
                    .ok_or_else(|| format!("--size expects WIDTHxHEIGHT, found `{value}`"))?;
            }
            "--style" => options.style = Some(PathBuf::from(args.next().unwrap_or_default())),
            "--prefix" => options.prefix = args.next().unwrap_or_default(),
            "--camera" => options.cameras.push(args.next().unwrap_or_default()),
            "--views" => options.views = true,
            "--sheet" => options.sheet = true,
            "--probes" => options.probes = true,
            "--timings" => {
                let value = args.next().unwrap_or_default();
                let frames: u32 = value
                    .parse()
                    .map_err(|_| format!("--timings expects a frame count, found `{value}`"))?;
                options.timings = Some(frames.max(1));
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            path if !path.starts_with("--") => options.out = PathBuf::from(path),
            other => return Err(format!("unknown option `{other}`; {USAGE}").into()),
        }
    }
    Ok(Some(options))
}

fn main() -> ExitCode {
    init_logging();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Draw calls, triangles and GPU time of every pass, on one line.
fn summary(metrics: &FrameMetrics) -> String {
    let passes = metrics
        .passes
        .iter()
        .map(|pass| match pass.gpu_ms {
            Some(ms) => format!("{} {ms:.3}", pass.name),
            None => format!("{} n/a", pass.name),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{} draw calls, {} triangles, {} instances ({} culled), {} lights, GPU ms: {passes}",
        metrics.draw_calls,
        metrics.triangles,
        metrics.instances,
        metrics.culled_instances,
        metrics.visible_lights
    )
}

struct Shooter<'a> {
    renderer: &'a mut Renderer,
    reference: &'a ReferenceScene,
    options: &'a Options,
}

impl Shooter<'_> {
    fn capture(
        &mut self,
        camera: &str,
        settings: &RenderSettings,
    ) -> Result<Capture, Box<dyn Error>> {
        let scene = self
            .reference
            .seen_from(camera)
            .ok_or_else(|| format!("no reference camera `{camera}`"))?;
        let (width, height) = (self.options.width, self.options.height);
        Ok(self.renderer.capture(&scene, settings, width, height)?)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.options
            .out
            .join(format!("{}{name}.png", self.options.prefix))
    }

    fn write(&self, name: &str, capture: &Capture) -> Result<(), Box<dyn Error>> {
        let path = self.path(name);
        capture.write(&path)?;
        println!("{}: {}", path.display(), summary(&capture.info.metrics));
        Ok(())
    }
}

fn rgba(capture: &Capture) -> Result<RgbaImage, Box<dyn Error>> {
    let image = &capture.image;
    RgbaImage::from_raw(image.width(), image.height(), image.pixels().to_vec())
        .ok_or_else(|| "a capture with an unexpected size".into())
}

/// The contact sheet of the look validation: the default look against ACES fitted and the
/// feature toggles on the overview, the enemy highlight, and both tonemappers on the sign.
fn sheet(shooter: &mut Shooter<'_>, base: &RenderSettings) -> Result<PathBuf, Box<dyn Error>> {
    let aces = RenderSettings {
        tonemapper: Tonemapper::AcesFitted,
        ..base.clone()
    };
    let variants = [
        ("overview", "default look (agx)", base.clone(), false),
        ("overview", "aces_fitted", aces.clone(), false),
        (
            "overview",
            "no shadows",
            RenderSettings {
                shadows: ShadowSettings {
                    enabled: false,
                    ..base.shadows.clone()
                },
                ..base.clone()
            },
            false,
        ),
        (
            "overview",
            "no ssao",
            RenderSettings {
                ssao: SsaoSettings::disabled(),
                ..base.clone()
            },
            false,
        ),
        (
            "overview",
            "no bloom",
            RenderSettings {
                bloom: BloomSettings::disabled(),
                ..base.clone()
            },
            false,
        ),
        (
            "overview",
            "no ibl (indirect 0)",
            RenderSettings {
                indirect_intensity: 0.0,
                ..base.clone()
            },
            false,
        ),
        ("enemy", "enemy highlight (outline)", base.clone(), true),
        ("sign", "sign: agx", base.clone(), false),
        ("sign", "sign: aces_fitted", aces, false),
    ];
    let mut images = Vec::new();
    for (camera, label, settings, highlight) in variants {
        let capture = if highlight {
            // A yellow outline wide enough to survive the sheet's downscaling (the default red
            // one would vanish on the red capsule).
            let mut highlighted = shooter.reference.clone();
            highlighted.set_highlight(
                ENEMY,
                Some(Highlight {
                    color: [1.0, 0.8, 0.1],
                    tint: 0.0,
                    outline_px: 4.0,
                }),
            );
            let scene = highlighted
                .seen_from(camera)
                .ok_or_else(|| format!("no reference camera `{camera}`"))?;
            let (width, height) = (shooter.options.width, shooter.options.height);
            shooter.renderer.capture(&scene, &settings, width, height)?
        } else {
            shooter.capture(camera, &settings)?
        };
        images.push((label.to_owned(), rgba(&capture)?));
    }
    write_sheet(shooter, "contact-sheet", "look validation", &images, 3)
}

/// Writes `images` as a labeled contact sheet called `name` with `columns` columns.
fn write_sheet(
    shooter: &Shooter<'_>,
    name: &str,
    title: &str,
    images: &[(String, RgbaImage)],
    columns: u32,
) -> Result<PathBuf, Box<dyn Error>> {
    let cells: Vec<SheetCell<'_>> = images
        .iter()
        .map(|(label, image)| SheetCell::new(label, image))
        .collect();
    let sheet = contact_sheet(
        &cells,
        &SheetOptions {
            columns: Some(columns),
            max_cell: Some([640, 360]),
            title: Some(format!(
                "style reference: {title} ({}x{}, {})",
                shooter.options.width,
                shooter.options.height,
                shooter.renderer.adapter_info().name
            )),
            ..SheetOptions::default()
        },
    )?;
    let path = shooter.path(name);
    ferro_testkit::image_io::save_png(&path, &sheet)?;
    Ok(path)
}

/// The diagnostic views written by `--views`.
const VIEWS: [DebugView; 9] = [
    DebugView::Lighting,
    DebugView::Ao,
    DebugView::ShadowCascades,
    DebugView::LightClusters,
    DebugView::Probes,
    DebugView::Albedo,
    DebugView::Normals,
    DebugView::Overdraw,
    DebugView::Wireframe,
];

/// Writes the final image of camera `name` and, with `--views`, its diagnostic views; returns
/// them labeled, for the views sheet.
fn shoot_camera(
    shooter: &mut Shooter<'_>,
    name: &str,
    base: &RenderSettings,
) -> Result<Vec<(String, RgbaImage)>, Box<dyn Error>> {
    let capture = shooter.capture(name, base)?;
    shooter.write(name, &capture)?;
    let mut images = vec![(format!("{name}: final"), rgba(&capture)?)];
    if shooter.options.views {
        for view in VIEWS {
            let settings = RenderSettings {
                debug_view: view,
                ..base.clone()
            };
            let capture = shooter.capture(name, &settings)?;
            shooter.write(&format!("{name}-{view}"), &capture)?;
            images.push((format!("{name}: {view}"), rgba(&capture)?));
        }
    }
    Ok(images)
}

/// Median GPU times of one camera.
#[derive(Debug, Serialize)]
struct CameraTimings {
    /// Median GPU milliseconds of every pass, in frame order.
    passes: Vec<(String, f64)>,
    /// Median GPU milliseconds of the whole frame (sum of the passes).
    frame_ms: f64,
    /// Counters of the last frame.
    draw_calls: u32,
    triangles: u64,
    instances: u32,
    culled_instances: u32,
    visible_lights: u32,
    texture_bytes: u64,
    target_bytes: u64,
}

#[derive(Debug, Serialize)]
struct Timings {
    adapter: String,
    width: u32,
    height: u32,
    frames: u32,
    cameras: BTreeMap<String, CameraTimings>,
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    match values.len() {
        0 => 0.0,
        n if n % 2 == 1 => values[n / 2],
        n => (values[n / 2 - 1] + values[n / 2]) * 0.5,
    }
}

fn timings(
    shooter: &mut Shooter<'_>,
    names: &[&'static str],
    base: &RenderSettings,
    frames: u32,
) -> Result<Timings, Box<dyn Error>> {
    let mut cameras = BTreeMap::new();
    for &name in names {
        for _ in 0..WARMUP_FRAMES {
            shooter.capture(name, base)?;
        }
        let mut per_pass: Vec<(String, Vec<f64>)> = Vec::new();
        let mut totals = Vec::new();
        let mut last = FrameMetrics::default();
        for _ in 0..frames {
            let metrics = shooter.capture(name, base)?.info.metrics;
            let mut total = 0.0;
            for (index, pass) in metrics.passes.iter().enumerate() {
                let ms = pass
                    .gpu_ms
                    .ok_or("this adapter has no timestamp queries: no GPU timings")?;
                total += ms;
                if per_pass.len() <= index {
                    per_pass.push((pass.name.clone(), Vec::new()));
                }
                per_pass[index].1.push(ms);
            }
            totals.push(total);
            last = metrics;
        }
        let passes = per_pass
            .into_iter()
            .map(|(pass, mut values)| (pass, median(&mut values)))
            .collect();
        cameras.insert(
            name.to_owned(),
            CameraTimings {
                passes,
                frame_ms: median(&mut totals),
                draw_calls: last.draw_calls,
                triangles: last.triangles,
                instances: last.instances,
                culled_instances: last.culled_instances,
                visible_lights: last.visible_lights,
                texture_bytes: last.texture_bytes,
                target_bytes: last.target_bytes,
            },
        );
    }
    Ok(Timings {
        adapter: shooter.renderer.adapter_info().name.clone(),
        width: shooter.options.width,
        height: shooter.options.height,
        frames,
        cameras,
    })
}

/// The timings as a Markdown table: passes as rows, cameras as columns.
fn timings_table(timings: &Timings) -> String {
    let names: Vec<&String> = timings.cameras.keys().collect();
    let mut table = format!(
        "| Pass (ms) | {} |\n|---|{}\n",
        names
            .iter()
            .map(|n| n.as_str())
            .collect::<Vec<_>>()
            .join(" | "),
        "---|".repeat(names.len())
    );
    let first = timings.cameras.values().next();
    for (index, (pass, _)) in first.map_or(&[][..], |c| &c.passes[..]).iter().enumerate() {
        let row: Vec<String> = timings
            .cameras
            .values()
            .map(|c| format!("{:.3}", c.passes.get(index).map_or(0.0, |p| p.1)))
            .collect();
        table.push_str(&format!("| {pass} | {} |\n", row.join(" | ")));
    }
    let frame: Vec<String> = timings
        .cameras
        .values()
        .map(|c| format!("**{:.3}**", c.frame_ms))
        .collect();
    table.push_str(&format!("| frame | {} |\n", frame.join(" | ")));
    table
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut json = serde_json::to_string_pretty(value)?;
    json.push('\n');
    std::fs::write(path, json)?;
    Ok(())
}

/// The `--probes` grid: 25 x 5 x 25 probes over the courtyard, every one seeing the gradient of
/// the scene's sky (blue above, the warm ground below).
fn courtyard_probes(renderer: &mut Renderer) -> Result<ProbeGridHandle, Box<dyn Error>> {
    let sky = reference::sky_colors();
    let gradient = |d: Vec3| {
        let scale = |c: [f32; 3]| c.map(|v| v * sky.intensity);
        let (zenith, horizon, ground) = (scale(sky.zenith), scale(sky.horizon), scale(sky.ground));
        if d.y >= 0.0 {
            [0, 1, 2].map(|i| horizon[i] + (zenith[i] - horizon[i]) * d.y)
        } else {
            ground
        }
    };
    let grid = ProbeGrid::filled(
        [-12.0, 0.2, -12.0],
        [12.0, 3.4, 12.0],
        [25, 5, 25],
        sh::project(gradient, 16),
    );
    Ok(renderer.add_probe_grid("reference/probes", &grid)?)
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(options) = options()? else {
        return Ok(());
    };
    let gpu = Gpu::new(&options.request)?;
    let info = gpu.info();
    println!(
        "adapter: {} ({:?}, {:?}), driver: {} {}",
        info.name, info.backend, info.device_type, info.driver, info.driver_info
    );
    let mut renderer = Renderer::new(gpu)?;
    let mut reference = reference::build(&mut renderer)?;
    if options.probes {
        reference.scene.probes = Some(courtyard_probes(&mut renderer)?);
    }
    let base = look::base_settings(options.style.as_deref(), &mut renderer)?;
    base.validate()?;
    let names: Vec<&'static str> = reference
        .cameras
        .iter()
        .map(|camera| camera.name)
        .filter(|name| options.cameras.is_empty() || options.cameras.iter().any(|c| c == name))
        .collect();
    if let Some(unknown) = options.cameras.iter().find(|c| {
        !reference
            .cameras
            .iter()
            .any(|camera| camera.name == c.as_str())
    }) {
        return Err(format!("no reference camera `{unknown}`").into());
    }
    let mut shooter = Shooter {
        renderer: &mut renderer,
        reference: &reference,
        options: &options,
    };
    let mut views_of_first = Vec::new();
    for &name in &names {
        let images = shoot_camera(&mut shooter, name, &base)?;
        if views_of_first.is_empty() {
            views_of_first = images;
        }
    }
    if options.sheet {
        let path = sheet(&mut shooter, &base)?;
        println!("{}: contact sheet", path.display());
        if options.views {
            let path = write_sheet(&shooter, "views-sheet", "debug views", &views_of_first, 5)?;
            println!("{}: debug views sheet", path.display());
        }
    }
    if let Some(frames) = options.timings {
        let timings = timings(&mut shooter, &names, &base, frames)?;
        println!(
            "\nmedian GPU times over {frames} frames at {}x{} on {}:\n\n{}",
            timings.width,
            timings.height,
            timings.adapter,
            timings_table(&timings)
        );
        let path = options.out.join(format!("{}timings.json", options.prefix));
        write_json(&path, &timings)?;
        println!("{}: timings", path.display());
    }
    Ok(())
}
