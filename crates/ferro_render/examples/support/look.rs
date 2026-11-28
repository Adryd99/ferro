//! Shared by the examples: the base settings from an optional style file (ADR-0105).

use std::error::Error;
use std::path::Path;

use ferro_render::{Lut3d, RenderSettings, Renderer, Style};

/// The default settings with the look of the style file at `path`, if any, its LUT uploaded to
/// `renderer`. The `lut` path of the style is read relative to the folder above the style
/// file's folder (the `content/` of `content/style/look.ron`).
pub fn base_settings(
    path: Option<&Path>,
    renderer: &mut Renderer,
) -> Result<RenderSettings, Box<dyn Error>> {
    let base = RenderSettings::default();
    let Some(path) = path else {
        return Ok(base);
    };
    let file = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|err| format!("{file}: {err}"))?;
    let style = Style::parse(&text, &file).map_err(|diagnostic| diagnostic.to_string())?;
    let lut = match &style.lut {
        Some(lut_path) => {
            let content = path
                .parent()
                .and_then(Path::parent)
                .unwrap_or(Path::new("."));
            let lut_file = content.join(lut_path.path());
            let name = lut_file.display().to_string();
            let text =
                std::fs::read_to_string(&lut_file).map_err(|err| format!("{name}: {err}"))?;
            let lut = Lut3d::parse_cube(&text, &name).map_err(|d| d.to_string())?;
            Some(renderer.add_lut(&name, &lut)?)
        }
        None => None,
    };
    Ok(style.apply(base, lut))
}

/// Width and height from `WIDTHxHEIGHT`.
pub fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// Installs the stderr log filtered by `RUST_LOG` (default `warn`).
pub fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}
