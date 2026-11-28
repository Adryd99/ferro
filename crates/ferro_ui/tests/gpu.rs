//! GPU tests: screens rendered offscreen with a headless device, compared pixel by pixel with a
//! CPU rasterization of the same draw list. Without any GPU adapter every test prints `skipped`
//! and passes; a broken setup (a `WGPU_ADAPTER_NAME` that matches nothing, a device that cannot
//! be created) fails. Text checks also skip when no font is available.

use std::path::PathBuf;

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::AssetPath;
use ferro_ui::color::{linear_to_srgb, srgb_to_linear};
use ferro_ui::render::SYSTEM_FAMILIES;
use ferro_ui::{
    Color, DrawList, FontSource, HeadlessError, HeadlessGpu, MAX_RENDERS_PER_FRAME, NoValues,
    OffscreenTarget, RenderStats, Screen, ScreenSize, UiError, UiRenderer, ValueSource, Values,
    crosshair_geometry, layout, parse_screen,
};
use glyphon::fontdb;

const SRGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const UNORM: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The headless device, or `None` (test skipped) when the machine has no adapter at all.
fn gpu() -> Option<HeadlessGpu> {
    match HeadlessGpu::new() {
        Ok(gpu) => Some(gpu),
        Err(err @ HeadlessError::NoAdapter(_)) => {
            eprintln!("skipped: {err}");
            None
        }
        Err(err) => panic!("the GPU test setup is broken: {err}"),
    }
}

/// Read-back pixels of a target.
struct Pixels {
    data: Vec<u8>,
    size: ScreenSize,
}

impl Pixels {
    fn at(&self, x: i32, y: i32) -> [u8; 4] {
        let i = (y as usize * self.size.width as usize + x as usize) * 4;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    fn rgb(&self, x: i32, y: i32) -> [u8; 3] {
        let [r, g, b, _] = self.at(x, y);
        [r, g, b]
    }
}

fn close(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
}

fn rgb(color: Color) -> [u8; 3] {
    [color.r, color.g, color.b]
}

/// Renders `draw` over `background` as one frame and reads the target back.
fn render_list(
    gpu: &HeadlessGpu,
    ui: &mut UiRenderer,
    draw: &DrawList,
    background: Color,
) -> Result<(Pixels, RenderStats), UiError> {
    let target = OffscreenTarget::new(&gpu.device, draw.size, ui.format());
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let stats = ui.render(
        &gpu.device,
        &gpu.queue,
        &mut encoder,
        target.view(),
        draw,
        Some(background),
    )?;
    gpu.queue.submit([encoder.finish()]);
    ui.end_frame();
    Ok((read(gpu, &target), stats))
}

fn read(gpu: &HeadlessGpu, target: &OffscreenTarget) -> Pixels {
    Pixels {
        data: target
            .read_rgba8(&gpu.device, &gpu.queue)
            .expect("readback"),
        size: target.size(),
    }
}

fn renderer(gpu: &HeadlessGpu, format: wgpu::TextureFormat) -> UiRenderer {
    UiRenderer::new(&gpu.device, &gpu.queue, format, &FontSource::System).expect("renderer")
}

/// The expected image of a list of opaque quads: each quad replaces the pixels it covers.
fn paint_opaque(draw: &DrawList, background: Color) -> Vec<[u8; 3]> {
    let (w, h) = (draw.size.width as i32, draw.size.height as i32);
    let mut image = vec![rgb(background); (w * h) as usize];
    for quad in draw.quads() {
        assert_eq!(
            quad.color.a, 255,
            "reference painter handles opaque quads only"
        );
        for y in quad.rect.y0.max(0)..quad.rect.y1.min(h) {
            for x in quad.rect.x0.max(0)..quad.rect.x1.min(w) {
                image[(y * w + x) as usize] = rgb(quad.color);
            }
        }
    }
    image
}

const OPAQUE_SCREEN: &str = r##"
    Screen(nodes: [
        Rect(id: "panel", anchor: TopLeft, offset: (24, 24), size: (301, 117), color: "#123456"),
        Rect(id: "corner", anchor: BottomRight, offset: (-10, -10), size: (33.3, 33.3), color: "#FF8000"),
        Bar(id: "hp", anchor: BottomLeft, offset: (40, -40), size: (250, 20), value: "player.health",
            max: 150, fill: "#4CD964", background: "#202020"),
        Bar(id: "vertical", anchor: Right, offset: (-40, 0), size: (20, 200), value: "player.health",
            max: 150, direction: BottomToTop, fill: "#FFFFFF", background: "#000000"),
        Crosshair(id: "crosshair", style: (color: "#00FFFF", thickness: 2, length: 7, gap: 4, dot: true,
                  outline: (thickness: 1, opacity: 1.0))),
    ])
"##;

#[test]
fn opaque_quads_and_crosshair_cover_exactly_their_pixels() {
    let Some(gpu) = gpu() else { return };
    let screen = parse_screen(OPAQUE_SCREEN, "tests/opaque.ron").expect("valid");
    let values = Values::new().with("player.health", 75.0);
    let background = Color::rgb(64, 64, 64);
    for format in [SRGB, UNORM] {
        let mut ui = renderer(&gpu, format);
        for size in [
            ScreenSize::new(640, 360),
            ScreenSize::new(1280, 720),
            ScreenSize::new(1366, 768),
        ] {
            let draw = layout(&screen, size, &values, None);
            let (pixels, stats) = render_list(&gpu, &mut ui, &draw, background).expect("render");
            assert_eq!(stats.quads as usize, draw.quads().count());
            let expected = paint_opaque(&draw, background);
            let mut wrong = Vec::new();
            for y in 0..size.height as i32 {
                for x in 0..size.width as i32 {
                    let want = expected[(y * size.width as i32 + x) as usize];
                    if !close(pixels.rgb(x, y), want, 1) {
                        wrong.push((x, y, pixels.rgb(x, y), want));
                    }
                }
            }
            assert!(
                wrong.is_empty(),
                "{format:?} {size:?}: {} wrong pixels, first {:?}",
                wrong.len(),
                &wrong[..wrong.len().min(5)]
            );
        }
    }
}

#[test]
fn crosshair_fill_is_pixel_exact_at_high_resolution() {
    let Some(gpu) = gpu() else { return };
    let screen = parse_screen(OPAQUE_SCREEN, "tests/opaque.ron").expect("valid");
    let size = ScreenSize::new(2560, 1440);
    let mut ui = renderer(&gpu, SRGB);
    let draw = layout(&screen, size, &NoValues, None);
    let (pixels, _) = render_list(&gpu, &mut ui, &draw, Color::rgb(64, 64, 64)).expect("render");
    let Some(ferro_ui::Node::Crosshair { style, offset, .. }) = screen.node("crosshair") else {
        panic!("crosshair node");
    };
    let frame = ferro_ui::PixelRect::new(0, 0, 2560, 1440);
    let geometry = crosshair_geometry(style, *offset, frame, size.scale());
    // s = 4/3: thickness 3, so the center box is columns and rows 1278..1281 and 718..721.
    assert!(
        geometry
            .fill
            .contains(&ferro_ui::PixelRect::new(1278, 718, 1281, 721))
    );
    for rect in &geometry.fill {
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                assert_eq!(pixels.rgb(x, y), [0, 255, 255], "fill pixel ({x}, {y})");
            }
        }
    }
    for rect in &geometry.outline {
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                assert_eq!(pixels.rgb(x, y), [0, 0, 0], "outline pixel ({x}, {y})");
            }
        }
    }
    // Just outside the outline: background.
    let bounds = geometry
        .outline
        .iter()
        .fold(i32::MAX, |left, rect| left.min(rect.x0));
    assert_eq!(pixels.rgb(bounds - 1, 719), [64, 64, 64]);
}

#[test]
fn translucent_quads_blend_in_linear_light_on_srgb_targets() {
    let Some(gpu) = gpu() else { return };
    let screen: Screen = parse_screen(
        r##"Screen(nodes: [Rect(id: "half", anchor: Center, size: (100, 100), color: "#FFFFFF80")])"##,
        "tests/blend.ron",
    )
    .expect("valid");
    let size = ScreenSize::new(640, 360);
    let draw = layout(&screen, size, &NoValues, None);
    let alpha = 128.0 / 255.0;
    // sRGB target: blended in linear light, then encoded.
    let mut ui = renderer(&gpu, SRGB);
    let (pixels, _) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    let linear = linear_to_srgb(alpha);
    assert!(
        close(pixels.rgb(320, 180), [linear; 3], 1),
        "{:?} vs {linear}",
        pixels.rgb(320, 180)
    );
    // Unorm target holding sRGB values: blended on the encoded values, like the web.
    let mut ui = renderer(&gpu, UNORM);
    let (pixels, _) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    assert!(
        close(pixels.rgb(320, 180), [128; 3], 1),
        "{:?}",
        pixels.rgb(320, 180)
    );
    assert_eq!(pixels.rgb(10, 10), [0, 0, 0]);
}

fn solid_image(color: [u8; 4], size: u32) -> TextureData {
    TextureData {
        width: size,
        height: size,
        layers: 1,
        cube: false,
        format: TextureFormat::Rgba8UnormSrgb,
        mips: vec![color.repeat((size * size) as usize)],
    }
}

#[test]
fn images_are_tinted_and_missing_ones_are_magenta() {
    let Some(gpu) = gpu() else { return };
    let screen = parse_screen(
        r##"Screen(nodes: [
            Image(id: "plain", anchor: TopLeft, offset: (10, 10), size: (64, 64), image: "ui/a.png"),
            Image(id: "tinted", anchor: TopLeft, offset: (100, 10), size: (64, 64), image: "ui/a.png",
                  tint: "#808080"),
            Image(id: "missing", anchor: TopLeft, offset: (200, 10), size: (64, 64), image: "ui/nope.png"),
        ])"##,
        "tests/images.ron",
    )
    .expect("valid");
    let size = ScreenSize::new(1920, 1080);
    let mut ui = renderer(&gpu, SRGB);
    let path = AssetPath::parse("ui/a.png").expect("path");
    ui.set_image(
        &gpu.device,
        &gpu.queue,
        path.clone(),
        &solid_image([200, 100, 50, 255], 4),
    )
    .expect("upload");
    assert!(ui.has_image(&path));
    let draw = layout(&screen, size, &NoValues, None);
    let (pixels, stats) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    assert!(
        close(pixels.rgb(42, 42), [200, 100, 50], 1),
        "{:?}",
        pixels.rgb(42, 42)
    );
    let tint = srgb_to_linear(128);
    let tinted = [200, 100, 50].map(|c| linear_to_srgb(srgb_to_linear(c) * tint));
    assert!(
        close(pixels.rgb(132, 42), tinted, 1),
        "{:?} vs {tinted:?}",
        pixels.rgb(132, 42)
    );
    assert_eq!(pixels.rgb(232, 42), [255, 0, 255]);
    assert_eq!(
        stats.missing_images,
        [AssetPath::parse("ui/nope.png").expect("path")]
    );
    assert_eq!(
        stats.draw_calls, 2,
        "same image merged, missing image drawn untextured"
    );

    let bad = TextureData {
        mips: vec![vec![0; 3]],
        ..solid_image([0; 4], 1)
    };
    assert!(matches!(
        ui.set_image(&gpu.device, &gpu.queue, path.clone(), &bad),
        Err(UiError::InvalidImage { .. })
    ));
    let normal_map = TextureData {
        format: TextureFormat::Bc5RgUnorm,
        mips: vec![vec![0; 16]],
        ..solid_image([0; 4], 4)
    };
    assert!(matches!(
        ui.set_image(&gpu.device, &gpu.queue, path.clone(), &normal_map),
        Err(UiError::UnsupportedImage { .. })
    ));
    assert!(ui.remove_image(&path));
}

#[test]
fn images_wgpu_would_reject_are_errors_not_panics() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    let path = AssetPath::parse("ui/odd.png").expect("path");
    let format = TextureFormat::Bc7RgbaUnormSrgb;
    let odd = TextureData {
        width: 30,
        height: 30,
        layers: 1,
        cube: false,
        format,
        mips: vec![vec![
            0;
            format
                .level_size(30, 30)
                .expect("a 30x30 image fits in usize")
        ]],
    };
    assert_eq!(odd.validate(), Ok(()));
    let err = ui
        .set_image(&gpu.device, &gpu.queue, path.clone(), &odd)
        .expect_err("30 is not a multiple of the BC7 block");
    assert!(
        matches!(&err, UiError::UnsupportedImage { reason, .. } if reason.contains("32x32")),
        "{err}"
    );
    let max = gpu.device.limits().max_texture_dimension_2d;
    let wide = TextureData {
        width: max + 1,
        height: 1,
        format: TextureFormat::Rgba8UnormSrgb,
        mips: vec![vec![0; (max as usize + 1) * 4]],
        ..odd
    };
    let err = ui
        .set_image(&gpu.device, &gpu.queue, path.clone(), &wide)
        .expect_err("wider than the device allows");
    // Devices whose limit is the largest edge TextureData accepts (16384, e.g. desktop GPUs)
    // are refused by TextureData::validate first; smaller limits by the device check.
    assert!(
        matches!(
            err,
            UiError::UnsupportedImage { .. } | UiError::InvalidImage { .. }
        ),
        "{err}"
    );
    assert!(!ui.has_image(&path));
    // A valid image still uploads after the refusals.
    ui.set_image(
        &gpu.device,
        &gpu.queue,
        path.clone(),
        &solid_image([255; 4], 30),
    )
    .expect("RGBA8 has no block constraint");
    assert!(ui.has_image(&path));
}

#[test]
fn two_lists_recorded_before_one_submit_keep_their_own_data() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    let red = parse_screen(
        r##"Screen(nodes: [Rect(anchor: TopLeft, size: (960, 1080), color: "#FF0000")])"##,
        "tests/a.ron",
    )
    .expect("valid");
    let green = parse_screen(
        r##"Screen(nodes: [Rect(anchor: TopRight, size: (960, 1080), color: "#00FF00")])"##,
        "tests/b.ron",
    )
    .expect("valid");
    let a = layout(&red, ScreenSize::new(64, 64), &NoValues, None);
    let b = layout(&green, ScreenSize::new(128, 128), &NoValues, None);
    // Square targets: s = W / 1920, so the rectangles are half as wide and 9/16 as tall.
    let [pixels_a, pixels_b] = render_frame(&gpu, &mut ui, [&a, &b]);
    assert_eq!(pixels_a.rgb(8, 8), [255, 0, 0], "left half of A is red");
    assert_eq!(pixels_a.rgb(48, 8), [0, 0, 0], "right half of A is empty");
    assert_eq!(pixels_b.rgb(8, 8), [0, 0, 0], "left half of B is empty");
    assert_eq!(
        pixels_b.rgb(100, 8),
        [0, 255, 0],
        "right half of B is green"
    );
    // The next frame reuses the buffers of this one, in the same order.
    let [pixels_b, pixels_a] = render_frame(&gpu, &mut ui, [&b, &a]);
    assert_eq!(pixels_a.rgb(8, 8), [255, 0, 0]);
    assert_eq!(pixels_a.rgb(48, 8), [0, 0, 0]);
    assert_eq!(pixels_b.rgb(8, 8), [0, 0, 0]);
    assert_eq!(pixels_b.rgb(100, 8), [0, 255, 0]);
}

/// Records every list of `draws` into one encoder, each on its own target, submits once, ends
/// the frame and reads the targets back.
fn render_frame<const N: usize>(
    gpu: &HeadlessGpu,
    ui: &mut UiRenderer,
    draws: [&DrawList; N],
) -> [Pixels; N] {
    let targets = draws.map(|draw| OffscreenTarget::new(&gpu.device, draw.size, ui.format()));
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    for (target, draw) in targets.iter().zip(draws) {
        ui.render(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            target.view(),
            draw,
            Some(Color::BLACK),
        )
        .expect("render");
    }
    assert_eq!(ui.renders_in_frame(), N);
    gpu.queue.submit([encoder.finish()]);
    ui.end_frame();
    targets.map(|target| read(gpu, &target))
}

/// Pixels brighter than 128 in each quarter of the image: top-left, top-right, bottom-left,
/// bottom-right.
fn bright_quarters(pixels: &Pixels) -> [u32; 4] {
    let (w, h) = (pixels.size.width as i32, pixels.size.height as i32);
    let mut counts = [0; 4];
    for y in 0..h {
        for x in 0..w {
            if pixels.rgb(x, y).iter().any(|&c| c > 128) {
                counts[usize::from(x >= w / 2) + 2 * usize::from(y >= h / 2)] += 1;
            }
        }
    }
    counts
}

#[test]
fn texts_of_two_lists_recorded_before_one_submit_stay_apart() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    if !ui.has_font() {
        eprintln!("skipped: no font available");
        return;
    }
    let text = |anchor: &str, offset: &str, label: &str| {
        parse_screen(
            &format!(
                r##"Screen(nodes: [Text(anchor: {anchor}, offset: {offset}, font_size: 120,
                    bold: true, text: Literal("{label}"), color: "#FFFFFF")])"##
            ),
            "tests/text.ron",
        )
        .expect("valid")
    };
    let left = layout(
        &text("TopLeft", "(40, 40)", "LEFT"),
        ScreenSize::new(640, 360),
        &NoValues,
        None,
    );
    let right = layout(
        &text("BottomRight", "(-40, -40)", "RIGHT"),
        ScreenSize::new(320, 180),
        &NoValues,
        None,
    );
    for _ in 0..2 {
        let [a, b] = render_frame(&gpu, &mut ui, [&left, &right]);
        let [a_top_left, _, _, a_bottom_right] = bright_quarters(&a);
        let [b_top_left, _, _, b_bottom_right] = bright_quarters(&b);
        assert!(
            a_top_left > 50 && a_bottom_right == 0,
            "A: {:?}",
            bright_quarters(&a)
        );
        assert!(
            b_bottom_right > 20 && b_top_left == 0,
            "B: {:?}",
            bright_quarters(&b)
        );
    }
}

#[test]
fn a_missing_end_frame_is_reported() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    let draw = layout(&Screen::default(), ScreenSize::new(8, 8), &NoValues, None);
    let target = OffscreenTarget::new(&gpu.device, draw.size, SRGB);
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let render = |ui: &mut UiRenderer, encoder: &mut wgpu::CommandEncoder| {
        ui.render(&gpu.device, &gpu.queue, encoder, target.view(), &draw, None)
    };
    for _ in 0..MAX_RENDERS_PER_FRAME {
        render(&mut ui, &mut encoder).expect("within one frame");
    }
    let err = render(&mut ui, &mut encoder).expect_err("end_frame is missing");
    assert!(
        matches!(err, UiError::FrameNotEnded { renders } if renders == MAX_RENDERS_PER_FRAME),
        "{err}"
    );
    assert!(err.to_string().contains("UiRenderer::end_frame"), "{err}");
    gpu.queue.submit([encoder.finish()]);
    ui.end_frame();
    assert_eq!(ui.renders_in_frame(), 0);
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    render(&mut ui, &mut encoder).expect("a new frame");
    gpu.queue.submit([encoder.finish()]);
    ui.end_frame();
}

#[test]
fn a_resized_target_is_rejected() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    let draw = layout(
        &Screen::default(),
        ScreenSize::new(640, 360),
        &NoValues,
        None,
    );
    let target = OffscreenTarget::new(&gpu.device, ScreenSize::new(320, 180), SRGB);
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let err = ui
        .render(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            target.view(),
            &draw,
            None,
        )
        .expect_err("size mismatch");
    assert!(
        err.to_string()
            .contains("laid out for 640x360 but the target is 320x180"),
        "{err}"
    );
}

/// Bounding box of the pixels brighter than `threshold` in any channel.
fn bright_bounds(pixels: &Pixels, threshold: u8) -> Option<(i32, i32, i32, i32)> {
    let mut bounds: Option<(i32, i32, i32, i32)> = None;
    for y in 0..pixels.size.height as i32 {
        for x in 0..pixels.size.width as i32 {
            if pixels.rgb(x, y).iter().any(|&c| c > threshold) {
                bounds = Some(match bounds {
                    None => (x, y, x + 1, y + 1),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)),
                });
            }
        }
    }
    bounds
}

fn text_screen(anchor: &str, offset: &str, text: &str) -> Screen {
    parse_screen(
        &format!(
            r##"Screen(nodes: [Text(anchor: {anchor}, offset: {offset}, font_size: 40, bold: true,
                text: Bind(key: "stats.accuracy", format: "{text}"), color: "#FFFFFF")])"##
        ),
        "tests/text.ron",
    )
    .expect("valid")
}

#[test]
fn texts_are_drawn_where_their_anchor_says() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    let Some(family) = ui.font_family().map(str::to_owned) else {
        eprintln!("skipped: no font available");
        return;
    };
    let size = ScreenSize::new(640, 360);
    let values: &dyn ValueSource = &Values::new().with("stats.accuracy", 72.4);

    // TopLeft at (100, 100) reference px = (33.3, 33.3) px at s = 1/3; 40 px font = 13.3 px.
    let draw = layout(
        &text_screen("TopLeft", "(100, 100)", "{:.0}%"),
        size,
        values,
        None,
    );
    assert_eq!(draw.texts().next().map(|t| t.text.as_str()), Some("72%"));
    let (pixels, stats) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    assert_eq!((stats.texts, stats.skipped_texts), (1, 0));
    let (x0, y0, x1, y1) = bright_bounds(&pixels, 128).expect("text pixels");
    assert!(
        (33..=37).contains(&x0) && (33..=38).contains(&y0),
        "{family}: {x0},{y0}"
    );
    assert!(
        x1 - x0 >= 15 && y1 - y0 >= 7 && x1 < 80 && y1 < 51,
        "{family}: {x0},{y0}..{x1},{y1}"
    );

    // BottomRight at (-30, -30) reference px: the text ends 10 px from the right and bottom.
    let draw = layout(
        &text_screen("BottomRight", "(-30, -30)", "{:.0}%"),
        size,
        values,
        None,
    );
    let (pixels, _) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    let (_, _, x1, y1) = bright_bounds(&pixels, 128).expect("text pixels");
    assert!((626..=630).contains(&x1), "{family}: right edge {x1}");
    assert!((340..=350).contains(&y1), "{family}: bottom edge {y1}");

    // Center: the text box is centered on the screen.
    let draw = layout(
        &text_screen("Center", "(0, 0)", "{:.0}%"),
        size,
        values,
        None,
    );
    let (pixels, _) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    let (x0, y0, x1, y1) = bright_bounds(&pixels, 128).expect("text pixels");
    assert!(((x0 + x1) / 2 - 320).abs() <= 2, "{family}: {x0}..{x1}");
    assert!(((y0 + y1) / 2 - 180).abs() <= 3, "{family}: {y0}..{y1}");
}

/// An installed font file whose first face has one of the preferred families, with that family.
fn system_font_file() -> Option<(PathBuf, String)> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    db.faces().find_map(|face| {
        let path = match &face.source {
            fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path.clone(),
            fontdb::Source::Binary(_) => return None,
        };
        let family = &face.families.first()?.0;
        (face.index == 0 && SYSTEM_FAMILIES.contains(&family.as_str()))
            .then(|| (path, family.clone()))
    })
}

#[test]
fn a_font_file_given_by_the_caller_draws_text() {
    let Some(gpu) = gpu() else { return };
    let Some((path, family)) = system_font_file() else {
        eprintln!("skipped: no font file available");
        return;
    };
    let mut ui = UiRenderer::new(&gpu.device, &gpu.queue, SRGB, &FontSource::File(path))
        .expect("renderer with a font file");
    assert_eq!(ui.font_family(), Some(family.as_str()));
    let values = Values::new().with("stats.accuracy", 72.4);
    let draw = layout(
        &text_screen("Center", "(0, 0)", "{:.0}%"),
        ScreenSize::new(640, 360),
        &values,
        None,
    );
    let (pixels, stats) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    assert_eq!((stats.texts, stats.skipped_texts), (1, 0));
    let (x0, y0, x1, y1) = bright_bounds(&pixels, 128).expect("text pixels");
    assert!(
        ((x0 + x1) / 2 - 320).abs() <= 2 && ((y0 + y1) / 2 - 180).abs() <= 3,
        "{family}: {x0},{y0}..{x1},{y1}"
    );
}

/// Leftmost and rightmost bright columns in the rows `y0..y1`.
fn bright_columns(pixels: &Pixels, y0: i32, y1: i32) -> Option<(i32, i32)> {
    let mut columns: Option<(i32, i32)> = None;
    for y in y0..y1 {
        for x in 0..pixels.size.width as i32 {
            if pixels.rgb(x, y).iter().any(|&c| c > 128) {
                columns = Some(columns.map_or((x, x + 1), |(a, b)| (a.min(x), b.max(x + 1))));
            }
        }
    }
    columns
}

#[test]
fn multiline_texts_align_every_line() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    if !ui.has_font() {
        eprintln!("skipped: no font available");
        return;
    }
    let size = ScreenSize::new(1920, 1080);
    // 60 px font, 72 px lines: line 1 covers rows 100..172, line 2 rows 172..244.
    for (anchor, offset) in [("TopRight", "(-100, 100)"), ("Top", "(0, 100)")] {
        let screen = parse_screen(
            &format!(
                r##"Screen(nodes: [Text(anchor: {anchor}, offset: {offset}, font_size: 60,
                    text: Literal("I\nWWWWW"), color: "#FFFFFF")])"##
            ),
            "tests/multiline.ron",
        )
        .expect("valid");
        let draw = layout(&screen, size, &NoValues, None);
        let (pixels, _) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
        let (a0, a1) = bright_columns(&pixels, 100, 172).expect("first line");
        let (b0, b1) = bright_columns(&pixels, 172, 244).expect("second line");
        assert!(
            b1 - b0 > 3 * (a1 - a0),
            "{anchor}: the second line is the wide one"
        );
        if anchor == "TopRight" {
            assert!((a1 - b1).abs() <= 6, "{anchor}: right edges {a1} and {b1}");
            assert!((1808..=1821).contains(&b1), "{anchor}: right edge {b1}");
        } else {
            let (ca, cb) = ((a0 + a1) / 2, (b0 + b1) / 2);
            assert!(
                (ca - cb).abs() <= 4 && (cb - 960).abs() <= 4,
                "{anchor}: centers {ca} {cb}"
            );
        }
    }
}

#[test]
fn texts_and_quads_keep_file_order() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    if !ui.has_font() {
        eprintln!("skipped: no font available");
        return;
    }
    let text = r##"Text(anchor: Center, font_size: 120, bold: true, text: Literal("MM"), color: "#FFFFFF")"##;
    let bar = r##"Rect(anchor: Center, size: (60, 400), color: "#FF0000")"##;
    let size = ScreenSize::new(1920, 1080);
    // White pixels inside the red bar (x 930..990, y 340..740) and in the whole image.
    let white_pixels = |pixels: &Pixels, in_bar: bool| {
        let mut count = 0;
        for y in 0..1080 {
            for x in 0..1920 {
                let inside = (930..990).contains(&x) && (340..740).contains(&y);
                if inside == in_bar && pixels.rgb(x, y).iter().all(|&c| c > 200) {
                    count += 1;
                }
            }
        }
        count
    };
    // Text first: the bar, drawn after, hides the glyphs behind it.
    let screen = parse_screen(
        &format!("Screen(nodes: [{text}, {bar}])"),
        "tests/order.ron",
    )
    .expect("valid");
    let draw = layout(&screen, size, &NoValues, None);
    let (pixels, stats) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    assert_eq!(stats.draw_calls, 2, "one text batch, then one quad batch");
    assert_eq!(white_pixels(&pixels, true), 0);
    assert!(
        white_pixels(&pixels, false) > 100,
        "the rest of the text is visible"
    );
    for y in 340..740 {
        assert_eq!(pixels.rgb(960, y), [255, 0, 0], "y = {y}");
    }
    // Bar first: the text is drawn over it.
    let screen = parse_screen(
        &format!("Screen(nodes: [{bar}, {text}])"),
        "tests/order.ron",
    )
    .expect("valid");
    let draw = layout(&screen, size, &NoValues, None);
    let (pixels, _) = render_list(&gpu, &mut ui, &draw, Color::BLACK).expect("render");
    assert!(
        white_pixels(&pixels, true) > 0,
        "glyph strokes cross the bar"
    );
}

#[test]
fn builtin_screens_render_at_several_resolutions() {
    let Some(gpu) = gpu() else { return };
    let mut ui = renderer(&gpu, SRGB);
    let values = Values::new()
        .with("stats.accuracy", 72.4)
        .with("stats.reaction_ms", 213.0)
        .with("session.time_left", 42.5)
        .with("stats.kills", 17)
        .with("stats.headshot_rate", 41.0)
        .with("player.health", 64)
        .with("weapon.ammo", 25)
        .with("weapon.reserve", 90)
        .with("fx.headshot", true)
        .with("game.title", "ANGLE TRAINER")
        .with("settings.sensitivity", 0.4)
        .with("settings.fov", 103.0)
        .with("settings.volume", 80.0)
        .with("settings.resolution", "2560x1440")
        .with("settings.frame_cap", 240.0);
    for (name, file, text) in ferro_ui::builtin::ALL {
        let screen = parse_screen(text, file).expect("valid builtin");
        for size in [ScreenSize::new(1280, 720), ScreenSize::new(2560, 1080)] {
            let draw = layout(&screen, size, &values, None);
            assert!(
                draw.missing_values.is_empty(),
                "{name}: {:?}",
                draw.missing_values
            );
            let (pixels, stats) =
                render_list(&gpu, &mut ui, &draw, Color::rgb(90, 110, 130)).expect("render");
            assert!(stats.quads > 0 && stats.missing_images.is_empty(), "{name}");
            if name == "hud" {
                // The cyan center dot of the crosshair.
                let t = ((2.0 * size.scale()).round() as i32).max(1);
                let (cx, cy) = ((size.width as i32 - t) / 2, (size.height as i32 - t) / 2);
                assert_eq!(pixels.rgb(cx, cy), [0, 255, 255], "{name} {size:?}");
            }
        }
    }
}
