//! Renders the sample HUD, and the settings menu over it, on a flat stand-in backdrop at
//! 1920×1080 and saves `m8-hud.png` and `m8-settings.png` (M8 report):
//!
//! ```sh
//! cargo run -p ferro_ui --example screenshots -- docs/milestones/img
//! ```

use std::error::Error;
use std::path::{Path, PathBuf};

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::AssetPath;
use ferro_ui::{
    Color, DrawList, FontSource, HeadlessGpu, MenuState, Node, OffscreenTarget, ScreenSize,
    UiRenderer, Values, builtin, layout, parse_screen,
};

/// A flat corridor with a bot, standing in for the 3D frame the HUD is drawn over.
const BACKDROP: &str = r##"
Screen(nodes: [
    Rect(color: "#A9C8E6"),
    Rect(offset: (0, 372), size: (1920, 8), color: "#C2B398"),
    Rect(offset: (0, 380), size: (1920, 200), color: "#DCD0BA"),
    Rect(offset: (600, 430), size: (180, 150), color: "#CDBFA6"),
    Rect(offset: (1560, 400), size: (240, 180), color: "#CDBFA6"),
    Rect(offset: (0, 580), size: (1920, 500), color: "#8F8B85"),
    Rect(offset: (0, 580), size: (1920, 22), color: "#7E7A74"),
    Rect(offset: (1240, 410), size: (260, 22), color: "#B48E63"),
    Rect(offset: (1240, 432), size: (260, 218), color: "#9A7650"),
    Rect(offset: (1366, 432), size: (8, 218), color: "#87663F"),
    Rect(offset: (1232, 648), size: (276, 10), color: "#00000033"),
    Rect(offset: (930, 560), size: (60, 128), color: "#D9483B"),
    Rect(offset: (942, 522), size: (36, 36), color: "#EE6E5F"),
    Rect(offset: (922, 686), size: (76, 8), color: "#00000040"),
    Rect(offset: (0, 0), size: (500, 1080), color: "#C9B38F"),
    Rect(offset: (500, 0), size: (20, 1080), color: "#B19A76"),
])
"##;

fn main() -> Result<(), Box<dyn Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("docs/milestones/img"), PathBuf::from);
    let gpu = HeadlessGpu::new()?;
    eprintln!("adapter: {} ({:?})", gpu.adapter.name, gpu.adapter.backend);
    let size = ScreenSize::new(1920, 1080);
    let target = OffscreenTarget::new(&gpu.device, size, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut ui = UiRenderer::new(
        &gpu.device,
        &gpu.queue,
        target.format(),
        &FontSource::System,
    )?;
    eprintln!(
        "font: {}",
        ui.font_family().unwrap_or("none (texts skipped)")
    );

    let icon = AssetPath::parse("ui/icons/target.png")?;
    ui.set_image(&gpu.device, &gpu.queue, icon.clone(), &target_icon(64))?;
    let backdrop = parse_screen(BACKDROP, "examples/backdrop.ron")?;
    let mut hud = parse_screen(builtin::HUD, "ui/hud.ron")?;
    let crosshair = hud.nodes.len() - 1;
    hud.nodes.insert(
        crosshair,
        Node::Image {
            id: Some("ammo_icon".into()),
            anchor: ferro_ui::Anchor::BottomRight,
            offset: [-196.0, -40.0],
            size: Some([40.0, 40.0]),
            image: icon,
            tint: Color::WHITE,
            visible: None,
        },
    );
    let settings = parse_screen(builtin::SETTINGS_MENU, "ui/settings.ron")?;
    let values = sample_values();

    let mut draw = layout(&backdrop, size, &values, None);
    draw.append(layout(&hud, size, &values, None))?;
    save(&gpu, &mut ui, &target, &draw, &out_dir.join("m8-hud.png"))?;

    let focus = MenuState { focus: 1 };
    draw.append(layout(&settings, size, &values, Some(&focus)))?;
    save(
        &gpu,
        &mut ui,
        &target,
        &draw,
        &out_dir.join("m8-settings.png"),
    )?;
    Ok(())
}

fn sample_values() -> Values {
    Values::new()
        .with("stats.accuracy", 72.4)
        .with("stats.reaction_ms", 213.0)
        .with("session.time_left", 42.5)
        .with("stats.kills", 17)
        .with("stats.headshot_rate", 41.0)
        .with("player.health", 64)
        .with("weapon.ammo", 25)
        .with("weapon.reserve", 90)
        .with("fx.headshot", true)
        .with("settings.sensitivity", 0.4)
        .with("settings.fov", 103.0)
        .with("settings.volume", 80.0)
        .with("settings.resolution", "2560x1440")
        .with("settings.frame_cap", 240.0)
}

fn save(
    gpu: &HeadlessGpu,
    ui: &mut UiRenderer,
    target: &OffscreenTarget,
    draw: &DrawList,
    path: &Path,
) -> Result<(), Box<dyn Error>> {
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let stats = ui.render(
        &gpu.device,
        &gpu.queue,
        &mut encoder,
        target.view(),
        draw,
        Some(Color::BLACK),
    )?;
    gpu.queue.submit([encoder.finish()]);
    ui.end_frame();
    let pixels = target.read_rgba8(&gpu.device, &gpu.queue)?;
    let size = target.size();
    image::save_buffer(
        path,
        &pixels,
        size.width,
        size.height,
        image::ExtendedColorType::Rgba8,
    )?;
    eprintln!(
        "{}: {} quads, {} texts, {} draw calls, missing values {:?}",
        path.display(),
        stats.quads,
        stats.texts,
        stats.draw_calls,
        draw.missing_values
    );
    Ok(())
}

/// A target symbol: two white rings around a red dot, antialiased, on transparent pixels.
fn target_icon(size: u32) -> TextureData {
    let center = size as f32 / 2.0;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let d = (dx * dx + dy * dy).sqrt();
            let ring = |radius: f32, half_width: f32| {
                (half_width + 0.5 - (d - radius).abs()).clamp(0.0, 1.0)
            };
            let white = ring(center - 4.0, 2.5).max(ring(center * 0.55, 2.5));
            let red = (center * 0.22 + 0.5 - d).clamp(0.0, 1.0);
            let (rgb, alpha) = if red > 0.0 {
                ([255, 70, 85], red.max(white))
            } else {
                ([255, 255, 255], white)
            };
            pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], (alpha * 255.0).round() as u8]);
        }
    }
    TextureData {
        width: size,
        height: size,
        layers: 1,
        cube: false,
        format: TextureFormat::Rgba8UnormSrgb,
        mips: vec![pixels],
    }
}
