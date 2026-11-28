//! Crosshair geometry: pixel-exact, non-overlapping rectangles for lines, dot and outline.
//!
//! With thickness `t`, length `l`, gap `g` and outline `o` already converted to whole pixels
//! (`max(1, round(v·s))`; `l = 0` stays 0; `g = round(gap·s)` may be negative), the center box
//! is the `t×t` square at `floor((W − t)/2)`, `floor((H − t)/2)` (plus the node offset). The
//! right line covers `x0 + t + g .. x0 + t + g + l`, the left one `x0 − g − l .. x0 − g`, and
//! likewise vertically, so the four lines are symmetric around the center box; the dot is the
//! box itself. The outline is the union of all rectangles grown by `o`, minus the fill. Both are
//! split into disjoint rectangles, so every pixel is drawn exactly once and alpha stays exact
//! even for translucent colors.
//!
//! The split works on a grid whose cells lie between the distinct edges of the at most ten
//! rectangles involved (coordinate compression), so its cost does not depend on the size of the
//! crosshair in pixels. Pixel arithmetic saturates: no input makes it overflow.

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
    if v > 0.0 { snap(v * scale).max(1) } else { 0 }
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
    let center = |start: i32, size: i32, shift: f32| {
        start
            .saturating_add(size.saturating_sub(t).div_euclid(2))
            .saturating_add(snap(shift * scale))
    };
    let x0 = center(frame.x0, frame.width(), offset[0]);
    let y0 = center(frame.y0, frame.height(), offset[1]);
    let add = i32::saturating_add;
    // Columns (or rows) `from..to` relative to the box, as thick as the box.
    let horizontal =
        |from: i32, to: i32| PixelRect::new(add(x0, from), y0, add(x0, to), add(y0, t));
    let vertical = |from: i32, to: i32| PixelRect::new(x0, add(y0, from), add(x0, t), add(y0, to));

    let mut lines = Vec::with_capacity(5);
    if len > 0 {
        // Right and bottom lines start `gap` after the box; left and top ones end `gap` before.
        let near = add(t, gap);
        let (far, back) = (add(near, len), add(gap, len));
        lines.push(horizontal(near, far));
        lines.push(horizontal(-back, -gap));
        lines.push(vertical(near, far));
        lines.push(vertical(-back, -gap));
    }
    if style.dot {
        lines.push(horizontal(0, t));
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

/// Marks `lines` (and their outline, if `outline > 0`) on a compressed grid and splits each
/// class into disjoint rectangles.
fn split_disjoint(lines: &[PixelRect], outline: i32) -> CrosshairGeometry {
    if lines.is_empty() {
        return CrosshairGeometry::default();
    }
    let mut marks = Vec::with_capacity(lines.len() * 2);
    if outline > 0 {
        marks.extend(lines.iter().map(|line| (line.expand(outline), OUTLINE)));
    }
    marks.extend(lines.iter().map(|line| (*line, FILL)));
    let mut grid = Grid::new(&marks);
    for (rect, class) in &marks {
        grid.mark(*rect, *class);
    }
    CrosshairGeometry {
        fill: grid.rects_of(FILL),
        outline: grid.rects_of(OUTLINE),
    }
}

/// Cell classes of a grid whose columns and rows lie between the distinct edges of a few
/// rectangles: every cell is uniformly covered or not by each of them.
struct Grid {
    xs: Vec<i32>,
    ys: Vec<i32>,
    cells: Vec<u8>,
}

/// The sorted distinct values.
fn edges(values: impl Iterator<Item = i32>) -> Vec<i32> {
    let mut edges: Vec<i32> = values.collect();
    edges.sort_unstable();
    edges.dedup();
    edges
}

impl Grid {
    fn new(marks: &[(PixelRect, u8)]) -> Self {
        let xs = edges(marks.iter().flat_map(|(r, _)| [r.x0, r.x1]));
        let ys = edges(marks.iter().flat_map(|(r, _)| [r.y0, r.y1]));
        let cells = vec![EMPTY; xs.len().saturating_sub(1) * ys.len().saturating_sub(1)];
        Self { xs, ys, cells }
    }

    fn columns(&self) -> usize {
        self.xs.len().saturating_sub(1)
    }

    /// Raises every cell of `rect` (whose edges are grid edges) to at least `class`.
    fn mark(&mut self, rect: PixelRect, class: u8) {
        let index = |edges: &[i32], v: i32| edges.partition_point(|&e| e < v);
        let (i0, i1) = (index(&self.xs, rect.x0), index(&self.xs, rect.x1));
        let (j0, j1) = (index(&self.ys, rect.y0), index(&self.ys, rect.y1));
        let columns = self.columns();
        for j in j0..j1 {
            for cell in &mut self.cells[j * columns + i0..j * columns + i1] {
                *cell = (*cell).max(class);
            }
        }
    }

    /// Maximal horizontal runs of `class`, merged with identical runs of the band below.
    /// Sorted by top edge, then left edge.
    fn rects_of(&self, class: u8) -> Vec<PixelRect> {
        let mut done = Vec::new();
        let mut open: Vec<PixelRect> = Vec::new();
        let columns = self.columns();
        for (j, band) in self.cells.chunks(columns.max(1)).enumerate() {
            let (y0, y1) = (self.ys[j], self.ys[j + 1]);
            let mut next = Vec::new();
            let mut i = 0;
            while i < band.len() {
                if band[i] != class {
                    i += 1;
                    continue;
                }
                let start = i;
                while i < band.len() && band[i] == class {
                    i += 1;
                }
                let (x0, x1) = (self.xs[start], self.xs[i]);
                match open.iter().position(|r| r.x0 == x0 && r.x1 == x1) {
                    Some(k) => {
                        let mut rect = open.swap_remove(k);
                        rect.y1 = y1;
                        next.push(rect);
                    }
                    None => next.push(PixelRect::new(x0, y0, x1, y1)),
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

    use super::{
        CrosshairGeometry, MAX_GAP, MAX_LENGTH, MAX_OUTLINE, MAX_THICKNESS, crosshair_geometry,
    };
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
        // Symmetric around the screen center (960, 540): as far from it on every side.
        let [top, left, right, bottom] = [g.fill[0], g.fill[1], g.fill[2], g.fill[3]];
        assert_eq!(960 - left.x1, right.x0 - 960);
        assert_eq!(540 - top.y1, bottom.y0 - 540);
        assert_eq!(left.width(), right.width());
        assert_eq!(top.height(), bottom.height());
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

    #[test]
    fn the_largest_style_is_a_few_exact_rectangles() {
        let s = style(MAX_THICKNESS, MAX_LENGTH, MAX_GAP, true, Some(MAX_OUTLINE));
        // 4K, s = 2: t = 128, l = 1024, g = 1024, o = 32; grown lines and dot do not touch.
        let g = at(&s, 3840, 2160);
        assert_eq!(g.fill_area(), 4 * 1024 * 128 + 128 * 128);
        assert_eq!(g.outline_area(), 4 * 1088 * 192 + 192 * 192 - g.fill_area());
        assert!(g.fill.len() + g.outline.len() <= 32, "{g:?}");
        assert!(pixels(&g.fill).is_disjoint(&pixels(&g.outline)));
    }

    #[test]
    fn extreme_inputs_saturate_instead_of_overflowing() {
        let s = style(MAX_THICKNESS, MAX_LENGTH, -MAX_GAP, true, Some(MAX_OUTLINE));
        let everything = PixelRect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        for (offset, scale) in [
            ([1e10, -1e10], 1e9),
            ([f32::INFINITY, f32::NAN], 2.0),
            ([0.0, 0.0], f32::MAX),
        ] {
            let g = crosshair_geometry(&s, offset, everything, scale);
            assert!(!g.fill.is_empty(), "{offset:?} at {scale}");
            for r in g.fill.iter().chain(&g.outline) {
                assert!(r.x0 < r.x1 && r.y0 < r.y1, "{r:?}");
            }
        }
        let corner = PixelRect::new(i32::MAX - 4, i32::MAX - 4, i32::MAX, i32::MAX);
        let g = crosshair_geometry(&s, [1e10, 1e10], corner, 1.0);
        assert!(g.fill.iter().all(|r| r.x0 <= r.x1 && r.y0 <= r.y1));
    }
}
