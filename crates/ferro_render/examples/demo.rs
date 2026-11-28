//! Renders the built-in demo scene offscreen and writes one PNG (plus its JSON sidecar) per
//! view: `demo.png` (default settings), `demo-<view>.png` for every debug view and
//! `demo-tonemap-<name>.png` for the tonemappers that are not the default.
//!
//! ```text
//! cargo run -p ferro_render --example demo -- [OUTPUT_DIR] [--software] [--size WxH]
//!     [--exposure EV] [--tonemapper none|agx|aces_fitted]
//! ```
//!
//! The adapter follows `WGPU_BACKEND` / `WGPU_ADAPTER_NAME` (ADR-0023); `--software` forces
//! the fallback adapter (lavapipe, WARP). `--exposure` and `--tonemapper` change the base
//! settings of every image. The default output folder is `target/demo`. Logs (including
//! wgpu's and the Vulkan validation layer's) go to stderr, filtered by `RUST_LOG` (default
//! `warn`).

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use ferro_render::{AdapterRequest, DebugView, Gpu, RenderSettings, Renderer, Tonemapper, demo};

const USAGE: &str = "usage: demo [OUTPUT_DIR] [--software] [--size WxH] [--exposure EV] \
                     [--tonemapper none|agx|aces_fitted]";

struct Options {
    out: PathBuf,
    request: AdapterRequest,
    width: u32,
    height: u32,
    base: RenderSettings,
}

fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn options() -> Result<Option<Options>, Box<dyn Error>> {
    let mut options = Options {
        out: PathBuf::from("target/demo"),
        request: AdapterRequest::from_env(),
        width: 960,
        height: 540,
        base: RenderSettings::default(),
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
            "--exposure" => {
                let value = args.next().unwrap_or_default();
                options.base.exposure_ev = value
                    .parse()
                    .map_err(|_| format!("--exposure expects stops (EV), found `{value}`"))?;
            }
            "--tonemapper" => {
                options.base.tonemapper = args.next().unwrap_or_default().parse()?;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            path => options.out = PathBuf::from(path),
        }
    }
    options.base.validate()?;
    Ok(Some(options))
}

fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

/// File names and settings of every image the example writes, derived from `base`.
fn shots(base: &RenderSettings) -> Vec<(String, RenderSettings)> {
    let mut shots = vec![("demo.png".to_owned(), base.clone())];
    for view in DebugView::ALL.into_iter().skip(1) {
        let settings = RenderSettings {
            debug_view: view,
            ..base.clone()
        };
        shots.push((format!("demo-{view}.png"), settings));
    }
    for tonemapper in Tonemapper::ALL {
        if tonemapper != base.tonemapper {
            let settings = RenderSettings {
                tonemapper,
                ..base.clone()
            };
            shots.push((format!("demo-tonemap-{tonemapper}.png"), settings));
        }
    }
    shots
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
    let scene = demo::build(&mut renderer)?;
    for (name, settings) in shots(&options.base) {
        let capture = renderer.capture(&scene, &settings, options.width, options.height)?;
        let path = options.out.join(name);
        capture.write(&path)?;
        let metrics = &capture.info.metrics;
        let gpu_ms = metrics
            .passes
            .iter()
            .map(|pass| match pass.gpu_ms {
                Some(ms) => format!("{} {ms:.3} ms", pass.name),
                None => format!("{} n/a", pass.name),
            })
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "{}: {} draw calls, {} triangles, GPU {gpu_ms}",
            path.display(),
            metrics.draw_calls,
            metrics.triangles
        );
    }
    Ok(())
}
