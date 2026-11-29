//! Renders the effects reference scene (ADR-0152, ADR-0153) offscreen: one PNG (with its JSON
//! sidecar) per golden frame, `<camera>_<tick>.png`, and on request a contact sheet of the shot
//! over time.
//!
//! ```text
//! cargo run --release -p ferro_render --example effects -- [OUTPUT_DIR] [--software]
//!     [--size WxH] [--style FILE] [--prefix NAME] [--sheet] [--no-decals]
//! ```
//!
//! - `--style FILE` applies a style file (ADR-0105) to every image (the default look
//!   otherwise, as the golden images).
//! - `--prefix NAME` starts every file name with NAME (`--prefix m8-` gives `m8-shot_2.png`).
//! - `--sheet` writes `effects-sheet.png`: the shot at 15 ticks from the trigger to two seconds
//!   later (tick 0 is the shot, 128 ticks per second), the overdraw view of the impact, and the
//!   bullet holes from close by in the final, albedo and normals views.
//! - `--no-decals` draws the scene without its decals (to compare images and pass timings).
//!
//! The adapter follows `WGPU_BACKEND` / `WGPU_ADAPTER_NAME` (ADR-0023); `--software` forces the
//! fallback adapter. The default output folder is `target/effects`. Logs go to stderr, filtered
//! by `RUST_LOG` (default `warn`).

#[path = "support/look.rs"]
mod look;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use ferro_render::effects::{self, EffectsScene};
use ferro_render::{AdapterRequest, Capture, DebugView, Gpu, RenderSettings, Renderer};
use ferro_testkit::{RgbaImage, SheetCell, SheetOptions, contact_sheet};
use look::{init_logging, parse_size};

const USAGE: &str = "usage: effects [OUTPUT_DIR] [--software] [--size WxH] [--style FILE] \
                     [--prefix NAME] [--sheet] [--no-decals]";

/// Ticks of the contact sheet: the trigger, the first frames of the flash and of the impact,
/// then the sparks, dust and blood falling and the smoke going on.
const SHEET_TICKS: [u64; 15] = [0, 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 128, 256];

struct Options {
    out: PathBuf,
    request: AdapterRequest,
    width: u32,
    height: u32,
    style: Option<PathBuf>,
    prefix: String,
    sheet: bool,
    no_decals: bool,
}

fn options() -> Result<Option<Options>, Box<dyn Error>> {
    let mut options = Options {
        out: PathBuf::from("target/effects"),
        request: AdapterRequest::from_env(),
        width: 960,
        height: 540,
        style: None,
        prefix: String::new(),
        sheet: false,
        no_decals: false,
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
            "--sheet" => options.sheet = true,
            "--no-decals" => options.no_decals = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            path => options.out = PathBuf::from(path),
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

/// The scene at `tick` seen by `camera`, captured with `settings`.
fn render_at(
    renderer: &mut Renderer,
    scene: &EffectsScene,
    options: &Options,
    (camera, tick): (&str, u64),
    settings: &RenderSettings,
) -> Result<Capture, Box<dyn Error>> {
    let mut frame = scene
        .frame(camera, effects::tick_time(tick))
        .ok_or_else(|| format!("the effects scene has no camera `{camera}`"))?;
    if options.no_decals {
        frame.decals.clear();
        frame.bullet_holes.clear();
    }
    Ok(renderer.capture(&frame, settings, options.width, options.height)?)
}

fn rgba(capture: &Capture) -> Result<RgbaImage, Box<dyn Error>> {
    let image = &capture.image;
    RgbaImage::from_raw(image.width(), image.height(), image.pixels().to_vec())
        .ok_or_else(|| "the capture is not an RGBA8 image".into())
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
    let scene = effects::build(&mut renderer)?;
    let settings = look::base_settings(options.style.as_deref(), &mut renderer)?;
    for (camera, tick) in effects::FRAMES {
        let capture = render_at(&mut renderer, &scene, &options, (camera, tick), &settings)?;
        let path = options
            .out
            .join(format!("{}{camera}_{tick}.png", options.prefix));
        capture.write(&path)?;
        let metrics = &capture.info.metrics;
        let gpu_ms = |pass: &str| match metrics.pass(pass).and_then(|pass| pass.gpu_ms) {
            Some(ms) => format!("{ms:.3} ms"),
            None => "n/a".to_owned(),
        };
        println!(
            "{}: {} live particles in {} draws, {} decals, {} draw calls; GPU light culling {}, \
             opaque {}, particles {}, transparent {}",
            path.display(),
            metrics.live_particles,
            metrics.particle_draw_calls,
            metrics.visible_decals,
            metrics.draw_calls,
            gpu_ms("light_culling"),
            gpu_ms("opaque"),
            gpu_ms("particles"),
            gpu_ms("transparent")
        );
    }
    if options.sheet {
        let mut images = Vec::new();
        for tick in SHEET_TICKS {
            let capture = render_at(&mut renderer, &scene, &options, ("shot", tick), &settings)?;
            let label = format!(
                "tick {tick} ({:.0} ms): {} particles, {} decals",
                effects::tick_time(tick) * 1000.0,
                capture.info.metrics.live_particles,
                capture.info.metrics.visible_decals
            );
            images.push((label, rgba(&capture)?));
        }
        let with_view = |view| RenderSettings {
            debug_view: view,
            ..settings.clone()
        };
        let overdraw = with_view(DebugView::Overdraw);
        let capture = render_at(&mut renderer, &scene, &options, ("shot", 6), &overdraw)?;
        images.push(("tick 6: overdraw".to_owned(), rgba(&capture)?));
        for view in [DebugView::Final, DebugView::Albedo, DebugView::Normals] {
            let capture = render_at(
                &mut renderer,
                &scene,
                &options,
                ("decals", 640),
                &with_view(view),
            )?;
            images.push((format!("holes at 5 s: {view}"), rgba(&capture)?));
        }
        let cells: Vec<SheetCell<'_>> = images
            .iter()
            .map(|(label, image)| SheetCell::new(label, image))
            .collect();
        let sheet = contact_sheet(
            &cells,
            &SheetOptions {
                columns: Some(4),
                max_cell: Some([480, 270]),
                title: Some(format!(
                    "effects reference: the shot over time and the bullet holes ({}x{}, {})",
                    options.width,
                    options.height,
                    renderer.adapter_info().name
                )),
                ..SheetOptions::default()
            },
        )?;
        let path = options
            .out
            .join(format!("{}effects-sheet.png", options.prefix));
        ferro_testkit::image_io::save_png(&path, &sheet)?;
        println!("{}", path.display());
    }
    Ok(())
}
