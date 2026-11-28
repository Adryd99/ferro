//! Contact sheets (design §6, §7): several images in one labeled grid, so the agent sees many
//! cameras, views or asset previews in a single read.
//!
//! Cells are as large as the largest (optionally downscaled) image; each image is centered at
//! the top of its cell with its label centered below, drawn with the built-in [`font`].
//! Transparent images are blended over the background.

pub mod font;

use image::imageops;
use image::{Rgba, RgbaImage};
use thiserror::Error;

/// Largest width or height of a sheet in pixels.
pub const MAX_SIDE: u32 = 16_384;

/// One image of a sheet and its label.
#[derive(Debug, Clone, Copy)]
pub struct SheetCell<'a> {
    /// Text drawn under the image (truncated with `..` if wider than the cell).
    pub label: &'a str,
    /// The image.
    pub image: &'a RgbaImage,
}

impl<'a> SheetCell<'a> {
    /// A cell showing `image` labeled `label`.
    pub fn new(label: &'a str, image: &'a RgbaImage) -> Self {
        Self { label, image }
    }
}

/// Layout and colors of a sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetOptions {
    /// Number of columns; `None` picks the smallest square-ish grid.
    pub columns: Option<u32>,
    /// Images larger than `[width, height]` are downscaled to fit, keeping their aspect ratio.
    pub max_cell: Option<[u32; 2]>,
    /// Space around and between cells, in pixels.
    pub padding: u32,
    /// Size of one font pixel (1 = 5x8 pixel glyphs).
    pub label_scale: u32,
    /// Sheet background.
    pub background: [u8; 4],
    /// Label and title color.
    pub label_color: [u8; 4],
    /// Optional line of text above the grid.
    pub title: Option<String>,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            columns: None,
            max_cell: None,
            padding: 8,
            label_scale: 2,
            background: [24, 24, 24, 255],
            label_color: [235, 235, 235, 255],
            title: None,
        }
    }
}

/// Why a sheet could not be built.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SheetError {
    /// There are no images.
    #[error("a contact sheet needs at least one image")]
    Empty,
    /// The options cannot produce a grid.
    #[error("invalid sheet options: {0}")]
    InvalidOptions(&'static str),
    /// The sheet would exceed [`MAX_SIDE`].
    #[error("contact sheet would be {width}x{height} pixels, more than {MAX_SIDE} per side")]
    TooLarge {
        /// Requested width.
        width: u64,
        /// Requested height.
        height: u64,
    },
}

/// Composes `cells` into one labeled RGBA8 grid, left to right and top to bottom.
pub fn contact_sheet(
    cells: &[SheetCell<'_>],
    options: &SheetOptions,
) -> Result<RgbaImage, SheetError> {
    if cells.is_empty() {
        return Err(SheetError::Empty);
    }
    if options.columns == Some(0) || options.max_cell.is_some_and(|[w, h]| w == 0 || h == 0) {
        return Err(SheetError::InvalidOptions(
            "columns and max_cell must be at least 1",
        ));
    }
    let count =
        u32::try_from(cells.len()).map_err(|_| SheetError::InvalidOptions("too many cells"))?;
    let columns = options
        .columns
        .unwrap_or_else(|| square_columns(count))
        .min(count);
    let rows = count.div_ceil(columns);
    let thumbs: Vec<RgbaImage> = cells
        .iter()
        .map(|cell| fit(cell.image, options.max_cell))
        .collect();
    let cell_width = thumbs.iter().map(RgbaImage::width).max().unwrap_or(0);
    let cell_height = thumbs.iter().map(RgbaImage::height).max().unwrap_or(0);
    let scale = options.label_scale.max(1);
    let label_band = font::text_height(scale) + options.padding / 2;
    let title_band = if options.title.is_some() {
        font::text_height(scale) + options.padding
    } else {
        0
    };
    let pad = u64::from(options.padding);
    let width = pad + u64::from(columns) * (u64::from(cell_width) + pad);
    let height = u64::from(title_band)
        + pad
        + u64::from(rows) * (u64::from(cell_height) + u64::from(label_band) + pad);
    let too_large = || SheetError::TooLarge { width, height };
    let sheet_width = u32::try_from(width)
        .ok()
        .filter(|w| *w <= MAX_SIDE)
        .ok_or_else(too_large)?;
    let sheet_height = u32::try_from(height)
        .ok()
        .filter(|h| *h <= MAX_SIDE)
        .ok_or_else(too_large)?;

    let mut sheet = RgbaImage::from_pixel(sheet_width, sheet_height, Rgba(options.background));
    let color = Rgba(options.label_color);
    if let Some(title) = &options.title {
        let text = fit_text(
            title,
            sheet_width.saturating_sub(2 * options.padding),
            scale,
        );
        let x = i64::from(options.padding);
        font::draw_text(
            &mut sheet,
            x,
            i64::from(options.padding),
            &text,
            scale,
            color,
        );
    }
    for ((index, cell), thumb) in (0_u32..).zip(cells).zip(&thumbs) {
        let (column, row) = (index % columns, index / columns);
        let left = pad + u64::from(column) * (u64::from(cell_width) + pad);
        let top = u64::from(title_band)
            + pad
            + u64::from(row) * (u64::from(cell_height) + u64::from(label_band) + pad);
        // All offsets are below MAX_SIDE, so they fit in i64.
        let (left, top) = (left as i64, top as i64);
        let image_x = left + i64::from((cell_width - thumb.width()) / 2);
        imageops::overlay(&mut sheet, thumb, image_x, top);
        let label = fit_text(cell.label, cell_width, scale);
        let label_x =
            left + i64::from((cell_width.saturating_sub(font::text_width(&label, scale))) / 2);
        let label_y = top + i64::from(cell_height) + i64::from(options.padding / 2);
        font::draw_text(&mut sheet, label_x, label_y, &label, scale, color);
    }
    Ok(sheet)
}

/// Columns of the smallest grid with at least `count` cells and at most one empty row.
fn square_columns(count: u32) -> u32 {
    let mut columns = 1;
    while columns * columns < count {
        columns += 1;
    }
    columns
}

/// `image` downscaled (box filter) to fit in `max`, or a copy if it already fits.
fn fit(image: &RgbaImage, max: Option<[u32; 2]>) -> RgbaImage {
    let (width, height) = image.dimensions();
    let Some([max_width, max_height]) = max else {
        return image.clone();
    };
    if width <= max_width && height <= max_height {
        return image.clone();
    }
    // Scale factor = min(max_width / width, max_height / height), in integer arithmetic.
    let by_width =
        u64::from(max_width) * u64::from(height) <= u64::from(max_height) * u64::from(width);
    let (new_width, new_height) = if by_width {
        let h = u64::from(height) * u64::from(max_width) / u64::from(width);
        (max_width, u32::try_from(h).unwrap_or(max_height).max(1))
    } else {
        let w = u64::from(width) * u64::from(max_height) / u64::from(height);
        (u32::try_from(w).unwrap_or(max_width).max(1), max_height)
    };
    imageops::thumbnail(image, new_width, new_height)
}

/// `text`, cut and ended with `..` if it is wider than `max_width` pixels.
fn fit_text(text: &str, max_width: u32, scale: u32) -> String {
    if font::text_width(text, scale) <= max_width {
        return text.to_owned();
    }
    let mut kept: Vec<char> = text.chars().collect();
    while !kept.is_empty() {
        kept.pop();
        let candidate: String = kept.iter().chain(['.', '.'].iter()).collect();
        if font::text_width(&candidate, scale) <= max_width {
            return candidate;
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::{
        SheetCell, SheetError, SheetOptions, contact_sheet, fit, fit_text, square_columns,
    };

    fn solid(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(color))
    }

    #[test]
    fn grid_size_follows_cells_padding_and_labels() {
        let red = solid(40, 20, [255, 0, 0, 255]);
        let blue = solid(30, 30, [0, 0, 255, 255]);
        let cells = [
            SheetCell::new("front", &red),
            SheetCell::new("side", &blue),
            SheetCell::new("back", &red),
        ];
        let options = SheetOptions::default();
        let sheet = contact_sheet(&cells, &options).expect("sheet");
        // 2 columns (square grid for 3), cells 40x30, label band 16 + 4.
        assert_eq!(sheet.width(), 8 + 2 * (40 + 8));
        assert_eq!(sheet.height(), 8 + 2 * (30 + 20 + 8));
        // The first image sits at the padding, the second one centered in its cell.
        assert_eq!(*sheet.get_pixel(8, 8), Rgba([255, 0, 0, 255]));
        assert_eq!(*sheet.get_pixel(8 + 48 + 5, 8), Rgba([0, 0, 255, 255]));
        assert_eq!(*sheet.get_pixel(8 + 48 + 4, 8), Rgba(options.background));
        // Labels are drawn below the images.
        let label_rows = 8 + 30 + 4..8 + 30 + 4 + 16;
        let has_label = label_rows
            .into_iter()
            .any(|y| (8..48).any(|x| *sheet.get_pixel(x, y) == Rgba(options.label_color)));
        assert!(has_label);
    }

    #[test]
    fn columns_title_and_downscaling() {
        let wide = solid(400, 200, [0, 255, 0, 255]);
        let cells = [SheetCell::new("a", &wide), SheetCell::new("b", &wide)];
        let options = SheetOptions {
            columns: Some(1),
            max_cell: Some([100, 100]),
            title: Some("range_a @ tick 12".to_owned()),
            ..SheetOptions::default()
        };
        let sheet = contact_sheet(&cells, &options).expect("sheet");
        // One column of 100x50 thumbnails under a title band of 16 + 8.
        assert_eq!(sheet.width(), 8 + 100 + 8);
        assert_eq!(sheet.height(), 24 + 8 + 2 * (50 + 20 + 8));
        assert_eq!(*sheet.get_pixel(8, 24 + 8), Rgba([0, 255, 0, 255]));
    }

    #[test]
    fn transparent_pixels_show_the_background() {
        let clear = solid(4, 4, [255, 255, 255, 0]);
        let options = SheetOptions::default();
        let sheet = contact_sheet(&[SheetCell::new("", &clear)], &options).expect("sheet");
        assert_eq!(*sheet.get_pixel(9, 9), Rgba(options.background));
    }

    #[test]
    fn invalid_requests_are_errors() {
        let image = solid(2, 2, [0; 4]);
        assert_eq!(
            contact_sheet(&[], &SheetOptions::default()),
            Err(SheetError::Empty)
        );
        let zero = SheetOptions {
            columns: Some(0),
            ..SheetOptions::default()
        };
        assert!(matches!(
            contact_sheet(&[SheetCell::new("x", &image)], &zero),
            Err(SheetError::InvalidOptions(_))
        ));
        let dot = solid(1, 1, [0; 4]);
        let wide = SheetOptions {
            padding: 20_000,
            ..SheetOptions::default()
        };
        assert!(matches!(
            contact_sheet(&[SheetCell::new("x", &dot)], &wide),
            Err(SheetError::TooLarge { .. })
        ));
    }

    #[test]
    fn helpers_pick_grids_fit_images_and_cut_labels() {
        assert_eq!(
            [1, 2, 3, 4, 5, 9, 10].map(square_columns),
            [1, 2, 2, 2, 3, 3, 4]
        );
        assert_eq!(
            fit(&solid(50, 10, [0; 4]), Some([20, 20])).dimensions(),
            (20, 4)
        );
        assert_eq!(
            fit(&solid(10, 50, [0; 4]), Some([20, 20])).dimensions(),
            (4, 20)
        );
        assert_eq!(
            fit(&solid(10, 10, [0; 4]), Some([20, 20])).dimensions(),
            (10, 10)
        );
        assert_eq!(fit_text("short", 100, 1), "short");
        // 6 px per character at scale 1: 29 px hold 5 characters.
        assert_eq!(fit_text("wireframe", 29, 1), "wir..");
        assert_eq!(fit_text("abc", 3, 1), "");
    }
}
