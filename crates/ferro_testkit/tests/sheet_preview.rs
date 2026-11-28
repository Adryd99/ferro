//! Visual check of the contact sheet and of the bitmap font: writes
//! `<target>/testkit-preview/contact_sheet.png` to be opened and looked at.
//!
//! Run with `cargo test -p ferro_testkit --test sheet_preview -- --ignored`.

use ferro_testkit::golden::target_dir;
use ferro_testkit::image_io::save_png;
use ferro_testkit::sheet::font;
use ferro_testkit::{Rgba, RgbaImage, SheetCell, SheetOptions, contact_sheet};

/// Every printable ASCII character, `per_line` per line, at `scale`.
fn font_chart(per_line: usize, scale: u32) -> RgbaImage {
    let lines: Vec<String> = (0x20_u8..0x7f)
        .map(char::from)
        .collect::<Vec<_>>()
        .chunks(per_line)
        .map(|chunk| chunk.iter().collect())
        .collect();
    let line_height = font::text_height(scale) + 4 * scale;
    let width = font::text_width(&lines[0], scale) + 8 * scale;
    let height = 4 * scale + line_height * u32::try_from(lines.len()).expect("few lines");
    let mut image = RgbaImage::from_pixel(width, height, Rgba([40, 40, 48, 255]));
    let margin = i64::from(4 * scale);
    for (row, line) in (0_i64..).zip(&lines) {
        let y = margin + row * i64::from(line_height);
        font::draw_text(
            &mut image,
            margin,
            y,
            line,
            scale,
            Rgba([255, 255, 255, 255]),
        );
    }
    image
}

fn gradient(width: u32, height: u32, tint: [u8; 3]) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        let t = (x + y) as f32 / (width + height) as f32;
        let channel = |c: u8| (f32::from(c) * t) as u8;
        Rgba([channel(tint[0]), channel(tint[1]), channel(tint[2]), 255])
    })
}

/// A small "scene": sky gradient, floor and a box.
fn scene(box_x: u32) -> RgbaImage {
    RgbaImage::from_fn(480, 270, |x, y| {
        if (box_x..box_x + 60).contains(&x) && (120..200).contains(&y) {
            Rgba([200, 60, 50, 255])
        } else if y > 180 {
            Rgba([90, 90, 80, 255])
        } else {
            let t = y as f32 / 180.0;
            Rgba([(120.0 + 80.0 * t) as u8, (170.0 + 50.0 * t) as u8, 230, 255])
        }
    })
}

#[test]
#[ignore = "writes a preview image to look at; run with --ignored"]
fn preview_golden_diff() {
    use ferro_testkit::compare::{ImageTolerance, compare_images};

    let expected = scene(200);
    let mut actual = scene(206);
    // A barely visible change (within the tolerance) on the floor.
    for x in 20..120 {
        actual.put_pixel(x, 240, Rgba([91, 90, 80, 255]));
    }
    let cmp = compare_images(&expected, &actual, &ImageTolerance::default()).expect("same size");
    let cells = [
        SheetCell::new("expected", &expected),
        SheetCell::new("actual", &actual),
        SheetCell::new("diff", &cmp.diff),
    ];
    let options = SheetOptions {
        columns: Some(3),
        title: Some("style_reference/main@12".to_owned()),
        ..SheetOptions::default()
    };
    let sheet = contact_sheet(&cells, &options).expect("sheet");
    let path = target_dir()
        .join("testkit-preview")
        .join("golden_compare.png");
    save_png(&path, &sheet).expect("write preview");
    println!("{}\n{:?}", path.display(), cmp.result);
}

#[test]
#[ignore = "writes a preview image to look at; run with --ignored"]
fn preview_contact_sheet_and_font() {
    let front = gradient(320, 180, [255, 120, 40]);
    let side = gradient(320, 180, [40, 200, 255]);
    let tall = gradient(120, 200, [120, 255, 120]);
    let chart = font_chart(32, 2);
    let cells = [
        SheetCell::new("front", &front),
        SheetCell::new("side (3/4) @ tick 12", &side),
        SheetCell::new("albedo_wireframe_with_a_long_label", &tall),
        SheetCell::new("font: !\"#$%&'()*+,-./0-9:;<=>?@A-Z[\\]^_`a-z{|}~", &chart),
    ];
    let options = SheetOptions {
        title: Some("range_a / bot_1: Health.current == 0 (gjpqy)".to_owned()),
        max_cell: Some([400, 240]),
        ..SheetOptions::default()
    };
    let sheet = contact_sheet(&cells, &options).expect("sheet");
    let path = target_dir()
        .join("testkit-preview")
        .join("contact_sheet.png");
    save_png(&path, &sheet).expect("write preview");
    let chart_path = target_dir().join("testkit-preview").join("font_chart.png");
    save_png(&chart_path, &font_chart(16, 6)).expect("write chart");
    println!("{}\n{}", path.display(), chart_path.display());
}
