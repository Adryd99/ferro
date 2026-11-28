//! Crosshair geometry: pixel-exact, non-overlapping rectangles for lines, dot and outline.
//!
//! With thickness `t`, length `l`, gap `g` and outline `o` already converted to whole pixels
//! (`max(1, round(v·s))`; `l = 0` stays 0; `g = round(gap·s)` may be negative), the center box
//! is the `t×t` square at `floor((W − t)/2)`, `floor((H − t)/2)` (plus the node offset). The
//! right line covers `x0 + t + g .. x0 + t + g + l`, the left one `x0 − g − l .. x0 − g`, and
//! likewise vertically, so the four lines are symmetric around the center box; the dot is the
//! box itself. The outline is the union of all rectangles grown by `o`, minus the fill. Both are
//! computed on a small grid and split into disjoint rectangles, so every pixel is drawn exactly
//! once and alpha stays exact even for translucent colors.

use crate::layout::{PixelRect, snap};
use crate::model::CrosshairStyle;

/// Largest thickness, in reference pixels, that crosshair geometry honors.
pub const MAX_THICKNESS: f32 = 64.0;
/// Largest line length, in reference pixels.
pub const MAX_LENGTH: f32 = 512.0;
/// Largest gap magnitude, in reference pixels.
pub const MAX_GAP: f32 = 512.0;
/// Largest outline thickness, in reference pixels.
pub const MAX_OUTLINE: f32 = 16.0;

/// The rectangles of a crosshair, each pixel covered at most once.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CrosshairGeometry {
    /// Pixels of the lines and dot, drawn with the crosshair color.
    pub fill: Vec<PixelRect>,
    /// Pixels of the outline, drawn black with the outline opacity.
    pub outline: Vec<PixelRect>,
}

impl CrosshairGeometry {
    /// Number of pixels covered by the fill.
    pub fn fill_area(&self) -> i64 {
        area(&self.fill)
    }

    /// Number of pixels covered by the outline.
    pub fn outline_area(&self) -> i64 {
        area(&self.outline)
    }
}

fn area(rects: &[PixelRect]) -> i64 {
    rects
        .iter()
        .map(|r| i64::from(r.width()) * i64::from(r.height()))
        .sum()
}

/// A positive length in reference pixels as whole screen pixels: at least 1, 0 stays 0.
fn length_px(v: f32, scale: f32) -> i32 {
    if v > 0.0 {
        (v * scale).round().max(1.0) as i32
    } else {
        0
    }
}

/// The rectangles of the crosshair described by `style`, centered in `frame` (the screen) and
/// moved by `offset` reference pixels, at UI `scale`. Values beyond the `MAX_*` limits are
/// clamped.
pub fn crosshair_geometry(
    style: &CrosshairStyle,
    offset: [f32; 2],
    frame: PixelRect,
    scale: f32,
) -> CrosshairGeometry {
    let t = length_px(style.thickness.clamp(0.0, MAX_THICKNESS), scale).max(1);
    let len = length_px(style.length.clamp(0.0, MAX_LENGTH), scale);
    let gap = snap(style.gap.clamp(-MAX_GAP, MAX_GAP) * scale);
    let x0 = frame.x0 + (frame.width() - t).div_euclid(2) + snap(offset[0] * scale);
    let y0 = frame.y0 + (frame.height() - t).div_euclid(2) + snap(offset[1] * scale);

    let mut lines = Vec::with_capacity(5);
    if len > 0 {
        let near = t + gap;
        lines.push(PixelRect::new(x0 + near, y0, x0 + near + len, y0 + t));
        lines.push(PixelRect::new(x0 - gap - len, y0, x0 - gap, y0 + t));
        lines.push(PixelRect::new(x0, y0 + near, x0 + t, y0 + near + len));
        lines.push(PixelRect::new(x0, y0 - gap - len, x0 + t, y0 - gap));
    }
    if style.dot {
        lines.push(PixelRect::new(x0, y0, x0 + t, y0 + t));
    }
    lines.retain(|r| !r.is_empty());
    let outline = style.outline.map_or(0, |o| {
        length_px(o.thickness.clamp(0.0, MAX_OUTLINE), scale).max(1)
    });
    split_disjoint(&lines, outline)
}

const EMPTY: u8 = 0;
const OUTLINE: u8 = 1;
const FILL: u8 = 2;

/// Rasterizes `lines` (and their outline, if `outline > 0`) on a grid and splits each class
/// into disjoint rectangles.
fn split_disjoint(lines: &[PixelRect], outline: i32) -> CrosshairGeometry {
    let Some(bounds) = lines.iter().map(|r| r.expand(outline)).reduce(|a, b| {
        PixelRect::new(
            a.x0.min(b.x0),
            a.y0.min(b.y0),
            a.x1.max(b.x1),
            a.y1.max(b.y1),
        )
    }) else {
        return CrosshairGeometry::default();
    };
    let mut grid = Grid::new(bounds);
    if outline > 0 {
        for line in lines {
            grid.mark(line.expand(outline), OUTLINE);
        }
    }
    for line in lines {
        grid.mark(*line, FILL);
    }
    CrosshairGeometry {
        fill: grid.rects_of(FILL),
        outline: grid.rects_of(OUTLINE),
    }
}

/// A grid of cell classes covering `bounds`, one cell per pixel.
struct Grid {
    bounds: PixelRect,
    width: usize,
    cells: Vec<u8>,
}

impl Grid {
    fn new(bounds: PixelRect) -> Self {
        let width = bounds.width() as usize;
        Self {
            bounds,
            width,
            cells: vec![EMPTY; width * bounds.height() as usize],
        }
    }

    /// Raises every cell of `rect` to at least `class`.
    fn mark(&mut self, rect: PixelRect, class: u8) {
        let r = rect.intersect(self.bounds);
        for y in r.y0..r.y1 {
            let row = (y - self.bounds.y0) as usize * self.width;
            for x in r.x0..r.x1 {
                let cell = &mut self.cells[row + (x - self.bounds.x0) as usize];
                *cell = (*cell).max(class);
            }
        }
    }

    /// Maximal horizontal runs of `class`, merged with identical runs of the rows below.
    /// Sorted by top edge, then left edge.
    fn rects_of(&self, class: u8) -> Vec<PixelRect> {
        let mut done = Vec::new();
        let mut open: Vec<PixelRect> = Vec::new();
        for (row_index, row) in self.cells.chunks(self.width.max(1)).enumerate() {
            let y = self.bounds.y0 + row_index as i32;
            let mut next = Vec::new();
            let mut x = 0;
            while x < row.len() {
                if row[x] != class {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < row.len() && row[x] == class {
                    x += 1;
                }
                let (x0, x1) = (self.bounds.x0 + start as i32, self.bounds.x0 + x as i32);
                match open.iter().position(|r| r.x0 == x0 && r.x1 == x1) {
                    Some(i) => {
                        let mut rect = open.swap_remove(i);
                        rect.y1 = y + 1;
                        next.push(rect);
                    }
                    None => next.push(PixelRect::new(x0, y, x1, y + 1)),
                }
            }
            done.append(&mut open);
            open = next;
        }
        done.append(&mut open);
        done.sort_by_key(|r| (r.y0, r.x0, r.y1, r.x1));
        done
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{CrosshairGeometry, crosshair_geometry};
    use crate::color::Color;
    use crate::layout::{PixelRect, ScreenSize};
    use crate::model::{CrosshairOutline, CrosshairStyle};

    fn style(
        thickness: f32,
        length: f32,
        gap: f32,
        dot: bool,
        outline: Option<f32>,
    ) -> CrosshairStyle {
        CrosshairStyle {
            color: Color::rgb(0, 255, 255),
            thickness,
            length,
            gap,
            dot,
            outline: outline.map(|thickness| CrosshairOutline {
                thickness,
                opacity: 0.5,
            }),
        }
    }

    fn at(style: &CrosshairStyle, width: u32, height: u32) -> CrosshairGeometry {
        let size = ScreenSize::new(width, height);
        let screen = PixelRect::new(0, 0, width as i32, height as i32);
        crosshair_geometry(style, [0.0, 0.0], screen, size.scale())
    }

    fn pixels(rects: &[PixelRect]) -> BTreeSet<(i32, i32)> {
        let mut set = BTreeSet::new();
        for r in rects {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    assert!(
                        set.insert((x, y)),
                        "pixel ({x}, {y}) covered twice by {r:?}"
                    );
                }
            }
        }
        set
    }

    #[test]
    fn plus_without_dot_at_1080p_is_exact() {
        let g = at(&style(2.0, 6.0, 3.0, false, None), 1920, 1080);
        assert_eq!(
            g.fill,
            [
                PixelRect::new(959, 530, 961, 536), // top
                PixelRect::new(950, 539, 956, 541), // left
                PixelRect::new(964, 539, 970, 541), // right
                PixelRect::new(959, 544, 961, 550), // bottom
            ]
        );
        assert!(g.outline.is_empty());
        // Symmetric around the screen center (960, 540): 4 px from the center to each line.
        assert_eq!(960 - 956, 964 - 960);
    }

    #[test]
    fn odd_thickness_is_symmetric_around_the_center_pixel() {
        let g = at(&style(1.0, 4.0, 2.0, true, None), 1920, 1080);
        assert_eq!(
            g.fill,
            [
                PixelRect::new(959, 533, 960, 537),
                PixelRect::new(953, 539, 957, 540),
                PixelRect::new(959, 539, 960, 540), // dot
                PixelRect::new(962, 539, 966, 540),
                PixelRect::new(959, 542, 960, 546),
            ]
        );
    }

    #[test]
    fn outline_surrounds_lines_and_dot_without_overlap() {
        let g = at(&style(2.0, 4.0, 2.0, true, Some(1.0)), 1920, 1080);
        // Union of grown rectangles: a plus of 16×4 and 4×16 = 112 px; fill: 4 + 4×8 = 36 px.
        assert_eq!(g.fill_area(), 36);
        assert_eq!(g.outline_area(), 112 - 36);
        let fill = pixels(&g.fill);
        let outline = pixels(&g.outline);
        assert!(fill.is_disjoint(&outline));
        assert!(outline.contains(&(958, 538)) && outline.contains(&(967, 541)));
        assert!(fill.contains(&(959, 539)) && !outline.contains(&(960, 540)));
    }

    #[test]
    fn scales_with_resolution_and_snaps_to_whole_pixels() {
        let s = style(2.0, 6.0, 3.0, false, Some(1.0));
        let g = at(&s, 3840, 2160);
        // ×2: t = 4, l = 12, g = 6, o = 2; center box at (1918, 1078).
        assert!(
            g.fill.contains(&PixelRect::new(1928, 1078, 1940, 1082)),
            "{:?}",
            g.fill
        );
        assert!(g.fill.contains(&PixelRect::new(1918, 1060, 1922, 1072)));
        assert_eq!(g.fill_area(), 4 * 4 * 12);
        // 720p: s = 2/3 → t = round(1.33) = 1, l = 4, g = 2, o = max(1, round(0.67)) = 1.
        let g = at(&s, 1280, 720);
        assert!(
            g.fill.contains(&PixelRect::new(642, 359, 646, 360)),
            "{:?}",
            g.fill
        );
        assert!(g.fill.contains(&PixelRect::new(633, 359, 637, 360)));
        assert_eq!(g.fill_area(), 4 * 4);
    }

    #[test]
    fn coverage_matches_the_definition_for_many_styles() {
        let sizes = [
            (1920, 1080),
            (2560, 1440),
            (1280, 720),
            (3440, 1440),
            (1366, 768),
        ];
        let styles = [
            style(2.0, 6.0, 3.0, false, Some(1.0)),
            style(1.0, 3.0, 0.0, true, Some(2.0)),
            style(3.0, 8.0, -2.0, false, Some(1.0)),
            style(2.0, 0.0, 0.0, true, Some(1.0)),
            style(4.0, 10.0, -9.0, true, None),
        ];
        for (w, h) in sizes {
            for s in &styles {
                let g = at(s, w, h);
                let fill = pixels(&g.fill);
                let outline = pixels(&g.outline);
                assert!(fill.is_disjoint(&outline), "{s:?} at {w}x{h}");
                // Recompute the definition directly.
                let scale = ScreenSize::new(w, h).scale();
                let t = ((s.thickness * scale).round() as i32).max(1);
                let l = if s.length > 0.0 {
                    ((s.length * scale).round() as i32).max(1)
                } else {
                    0
                };
                let gap = (s.gap * scale).round() as i32;
                let (x0, y0) = ((w as i32 - t).div_euclid(2), (h as i32 - t).div_euclid(2));
                let mut lines = Vec::new();
                if l > 0 {
                    lines.push(PixelRect::new(x0 + t + gap, y0, x0 + t + gap + l, y0 + t));
                    lines.push(PixelRect::new(x0 - gap - l, y0, x0 - gap, y0 + t));
                    lines.push(PixelRect::new(x0, y0 + t + gap, x0 + t, y0 + t + gap + l));
                    lines.push(PixelRect::new(x0, y0 - gap - l, x0 + t, y0 - gap));
                }
                if s.dot {
                    lines.push(PixelRect::new(x0, y0, x0 + t, y0 + t));
                }
                let mut expected_fill = BTreeSet::new();
                let mut expected_all = BTreeSet::new();
                let o = s
                    .outline
                    .map_or(0, |o| ((o.thickness * scale).round() as i32).max(1));
                for r in &lines {
                    for y in r.y0..r.y1 {
                        for x in r.x0..r.x1 {
                            expected_fill.insert((x, y));
                        }
                    }
                    let grown = r.expand(o);
                    for y in grown.y0..grown.y1 {
                        for x in grown.x0..grown.x1 {
                            expected_all.insert((x, y));
                        }
                    }
                }
                assert_eq!(fill, expected_fill, "{s:?} at {w}x{h}");
                let all: BTreeSet<_> = fill.union(&outline).copied().collect();
                assert_eq!(all, expected_all, "{s:?} at {w}x{h}");
            }
        }
    }

    #[test]
    fn offset_and_empty_crosshairs() {
        let s = style(2.0, 6.0, 3.0, true, None);
        let screen = PixelRect::new(0, 0, 1920, 1080);
        let moved = crosshair_geometry(&s, [10.0, -5.0], screen, 1.0);
        let centered = crosshair_geometry(&s, [0.0, 0.0], screen, 1.0);
        let shift = |r: &PixelRect| PixelRect::new(r.x0 + 10, r.y0 - 5, r.x1 + 10, r.y1 - 5);
        assert_eq!(
            moved.fill,
            centered.fill.iter().map(shift).collect::<Vec<_>>()
        );
        let nothing = at(&style(2.0, 0.0, 3.0, false, Some(1.0)), 1920, 1080);
        assert_eq!(nothing, CrosshairGeometry::default());
    }
}
