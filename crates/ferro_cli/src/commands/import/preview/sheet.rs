//! The layout of the preview (ADR-0133): sections of labeled cells on a grid of [`COLUMNS`]
//! columns, each section starting on a new row, composed by `ferro_testkit::contact_sheet` and
//! encoded as PNG.

use ferro_testkit::{RgbaImage, SheetCell, SheetOptions, contact_sheet};

/// Columns of the grid: the six views of design §7 fill the first row.
pub const COLUMNS: usize = 6;

/// One labeled image of the sheet.
#[derive(Debug, Clone)]
pub struct Cell {
    /// Text under the image.
    pub label: String,
    /// The image.
    pub image: RgbaImage,
}

impl Cell {
    /// A cell showing `image` labeled `label`.
    pub fn new(label: impl Into<String>, image: RgbaImage) -> Self {
        Self {
            label: label.into(),
            image,
        }
    }
}

/// The sheet of `sections` (empty ones are left out) under `title`, as PNG bytes.
pub fn compose(title: &str, sections: &[Vec<Cell>]) -> Result<Vec<u8>, String> {
    let blank = RgbaImage::new(1, 1);
    let mut cells: Vec<SheetCell<'_>> = Vec::new();
    for section in sections.iter().filter(|section| !section.is_empty()) {
        // A new row for every section: transparent cells fill the row before.
        while !cells.len().is_multiple_of(COLUMNS) {
            cells.push(SheetCell::new("", &blank));
        }
        cells.extend(
            section
                .iter()
                .map(|cell| SheetCell::new(&cell.label, &cell.image)),
        );
    }
    let options = SheetOptions {
        columns: Some(COLUMNS as u32),
        title: Some(title.to_owned()),
        ..SheetOptions::default()
    };
    let sheet = contact_sheet(&cells, &options).map_err(|error| error.to_string())?;
    let (width, height) = sheet.dimensions();
    let image = ferro_render::Image::from_rgba8(width, height, sheet.into_raw())
        .ok_or_else(|| format!("the {width}x{height} sheet has the wrong size"))?;
    image.encode_png().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use ferro_testkit::{Rgba, RgbaImage};

    use super::{COLUMNS, Cell, compose};

    fn decode(png: &[u8]) -> RgbaImage {
        image::load_from_memory(png).expect("a PNG").to_rgba8()
    }

    #[test]
    fn every_section_starts_a_row() {
        let red = RgbaImage::from_pixel(20, 20, Rgba([255, 0, 0, 255]));
        let views: Vec<Cell> = (0..COLUMNS)
            .map(|i| Cell::new(format!("v{i}"), red.clone()))
            .collect();
        let lods = vec![
            Cell::new("lod0", red.clone()),
            Cell::new("lod1", red.clone()),
        ];
        let maps = vec![Cell::new("albedo", red.clone())];
        let png = compose("title", &[views, lods, Vec::new(), maps]).expect("sheet");
        let sheet = decode(&png);
        // Three rows (the empty section is left out) of cells as wide as the widest label,
        // `albedo`: 6 * 12 - 2 = 70 pixels, plus 8 of padding each; rows of 20 pixels of image,
        // 16 + 4 of label and 8 of padding, under a title band of 16 + 8.
        assert_eq!(sheet.width(), 8 + COLUMNS as u32 * (70 + 8));
        let row = 20 + 16 + 4 + 8;
        assert_eq!(sheet.height(), (16 + 8) + 8 + 3 * row);
        let red_at = |column: u32, row_index: u32| {
            let x = 8 + column * (70 + 8) + 70 / 2;
            let y = 24 + 8 + row_index * row + 10;
            *sheet.get_pixel(x, y) == Rgba([255, 0, 0, 255])
        };
        assert!(
            red_at(0, 1) && red_at(1, 1) && !red_at(2, 1),
            "lods on the second row"
        );
        assert!(red_at(0, 2) && !red_at(1, 2), "maps on the third");
    }
}
