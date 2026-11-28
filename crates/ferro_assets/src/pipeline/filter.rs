//! Image filters shared by delighting and stylization: box blurs with clamp or wrap edges,
//! masked (normalized) blurs, luminance, Oklab and the palette pull. Everything is
//! deterministic: fixed summation order, `libm` for the cube root.

use crate::mesh::MeshData;

/// How a filter reads past the image border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Repeat the border texel (UV atlases of models).
    Clamp,
    /// Wrap around (tileable materials).
    Wrap,
}

/// A single-channel `f32` image, rows top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct Plane {
    /// Width in texels.
    pub width: usize,
    /// Height in texels.
    pub height: usize,
    /// `width * height` values.
    pub values: Vec<f32>,
}

impl Plane {
    /// A plane of `width` × `height` filled with `value`.
    pub fn filled(width: usize, height: usize, value: f32) -> Self {
        Self {
            width,
            height,
            values: vec![value; width * height],
        }
    }

    /// The plane blurred `passes` times with a box of `radius` texels (separable; three passes
    /// approximate a Gaussian).
    pub fn box_blurred(&self, radius: usize, passes: usize, edge: Edge) -> Plane {
        let mut current = self.clone();
        if radius == 0 {
            return current;
        }
        for _ in 0..passes {
            let horizontal = blur_lines(
                &current.values,
                current.width,
                current.height,
                radius,
                edge,
                true,
            );
            current.values = blur_lines(
                &horizontal,
                current.width,
                current.height,
                radius,
                edge,
                false,
            );
        }
        current
    }

    /// Normalized convolution: the blur of `self * mask` divided by the blur of `mask`, so
    /// texels outside the mask do not leak in. Where the blurred mask is zero, `fallback`.
    pub fn masked_blur(
        &self,
        mask: &Plane,
        radius: usize,
        passes: usize,
        edge: Edge,
        fallback: f32,
    ) -> Plane {
        let weighted = Plane {
            values: self
                .values
                .iter()
                .zip(&mask.values)
                .map(|(v, m)| v * m)
                .collect(),
            ..self.clone()
        };
        let numerator = weighted.box_blurred(radius, passes, edge);
        let denominator = mask.box_blurred(radius, passes, edge);
        Plane {
            values: numerator
                .values
                .iter()
                .zip(&denominator.values)
                .map(|(n, d)| if *d > 1e-6 { n / d } else { fallback })
                .collect(),
            ..self.clone()
        }
    }
}

/// One box-blur pass along rows (`horizontal`) or columns, with running sums in `f64`.
fn blur_lines(
    values: &[f32],
    width: usize,
    height: usize,
    radius: usize,
    edge: Edge,
    horizontal: bool,
) -> Vec<f32> {
    let (lines, length) = if horizontal {
        (height, width)
    } else {
        (width, height)
    };
    let at = |line: usize, i: usize| {
        if horizontal {
            line * width + i
        } else {
            i * width + line
        }
    };
    let sample = |line: usize, i: isize| -> f64 {
        let n = length as isize;
        let index = match edge {
            Edge::Clamp => i.clamp(0, n - 1),
            Edge::Wrap => i.rem_euclid(n),
        };
        f64::from(values[at(line, index as usize)])
    };
    let window = (2 * radius + 1) as f64;
    let r = radius as isize;
    let mut out = vec![0.0f32; values.len()];
    for line in 0..lines {
        let mut sum: f64 = (-r..=r).map(|i| sample(line, i)).sum();
        for i in 0..length {
            out[at(line, i)] = (sum / window) as f32;
            let i = i as isize;
            sum += sample(line, i + r + 1) - sample(line, i - r);
        }
    }
    out
}

/// Relative luminance of linear sRGB (Rec. 709 weights).
pub fn luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

/// Linear sRGB to Oklab (Björn Ottosson, 2020).
pub fn to_oklab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|c| c.max(0.0));
    let l = 0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let [l, m, s] = [l, m, s].map(libm::cbrtf);
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Oklab to linear sRGB (not clamped).
pub fn from_oklab(lab: [f32; 3]) -> [f32; 3] {
    let [l, a, b] = lab;
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let [l, m, s] = [l_, m_, s_].map(|v| v * v * v);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

/// Moves `rgb` (linear) the fraction `pull` of the way toward the nearest `palette` color in
/// Oklab; the palette is given in Oklab. An empty palette or zero pull changes nothing.
pub fn pull_toward_palette(rgb: [f32; 3], palette: &[[f32; 3]], pull: f32) -> [f32; 3] {
    if palette.is_empty() || pull <= 0.0 {
        return rgb;
    }
    let lab = to_oklab(rgb);
    let distance = |p: &[f32; 3]| {
        (0..3)
            .map(|i| (p[i] - lab[i]) * (p[i] - lab[i]))
            .sum::<f32>()
    };
    let mut nearest = palette[0];
    let mut best = distance(&nearest);
    for color in &palette[1..] {
        let d = distance(color);
        if d < best {
            best = d;
            nearest = *color;
        }
    }
    let moved = [0, 1, 2].map(|i| lab[i] + (nearest[i] - lab[i]) * pull);
    from_oklab(moved).map(|c| c.clamp(0.0, 1.0))
}

/// Texels of a `size` × `size` map covered by the UV triangles of `data`, grown by `grow`
/// texels: 1.0 inside, 0.0 outside. A texel is inside when its center is.
pub fn uv_coverage(data: &[&MeshData], size: usize, grow: usize) -> Plane {
    let mut mask = Plane::filled(size, size, 0.0);
    let scale = size as f32;
    for mesh in data {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let corners = triangle.map(|i| {
                let uv = mesh.uvs.get(i as usize).copied().unwrap_or_default();
                [uv[0] * scale, uv[1] * scale]
            });
            rasterize(&mut mask, corners);
        }
    }
    if grow > 0 {
        // A texel joins the mask when any texel within `grow` is covered.
        let spread = mask.box_blurred(grow, 1, Edge::Clamp);
        for (value, blurred) in mask.values.iter_mut().zip(&spread.values) {
            if *blurred > 0.0 {
                *value = 1.0;
            }
        }
    }
    mask
}

/// Marks the texels whose centers lie in the triangle (texel coordinates, any winding); UVs
/// outside `[0, 1]` wrap around.
fn rasterize(mask: &mut Plane, corners: [[f32; 2]; 3]) {
    let [a, b, c] = corners;
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let min_x = a[0].min(b[0]).min(c[0]).floor() as i64;
    let max_x = a[0].max(b[0]).max(c[0]).ceil() as i64;
    let min_y = a[1].min(b[1]).min(c[1]).floor() as i64;
    let max_y = a[1].max(b[1]).max(c[1]).ceil() as i64;
    let (width, height) = (mask.width as i64, mask.height as i64);
    if max_x - min_x > 4 * width || max_y - min_y > 4 * height {
        return; // Degenerate or wildly tiled UVs: not worth covering texel by texel.
    }
    let edge = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
        (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])
    };
    for y in min_y..max_y {
        for x in min_x..max_x {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = edge(b, c, px, py);
            let w1 = edge(c, a, px, py);
            let w2 = edge(a, b, px, py);
            let inside = if area > 0.0 {
                w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0
            } else {
                w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0
            };
            if inside {
                let tx = x.rem_euclid(width) as usize;
                let ty = y.rem_euclid(height) as usize;
                mask.values[ty * mask.width + tx] = 1.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Edge, Plane, from_oklab, luminance, pull_toward_palette, to_oklab, uv_coverage};
    use crate::geometry::tests::quad;

    #[test]
    fn box_blur_keeps_flat_images_and_spreads_spikes() {
        let flat = Plane::filled(7, 5, 0.25);
        assert_eq!(flat.box_blurred(2, 3, Edge::Clamp), flat);
        let mut spike = Plane::filled(9, 1, 0.0);
        spike.values[4] = 9.0;
        let blurred = spike.box_blurred(1, 1, Edge::Clamp);
        assert_eq!(&blurred.values[3..6], &[3.0, 3.0, 3.0]);
        assert_eq!(blurred.values[2], 0.0);
        let total: f32 = blurred.values.iter().sum();
        assert!((total - 9.0).abs() < 1e-6, "the sum is kept: {total}");
    }

    #[test]
    fn wrap_reads_the_other_side() {
        let mut edge = Plane::filled(8, 1, 0.0);
        edge.values[0] = 3.0;
        let wrapped = edge.box_blurred(1, 1, Edge::Wrap);
        assert_eq!(wrapped.values[7], 1.0, "wraps to the last texel");
        let clamped = edge.box_blurred(1, 1, Edge::Clamp);
        assert_eq!(clamped.values[7], 0.0);
        assert_eq!(clamped.values[0], 2.0, "the border texel counts twice");
    }

    #[test]
    fn masked_blur_ignores_texels_outside_the_mask() {
        let values = Plane {
            width: 4,
            height: 1,
            values: vec![1.0, 1.0, 100.0, 100.0],
        };
        let mask = Plane {
            width: 4,
            height: 1,
            values: vec![1.0, 1.0, 0.0, 0.0],
        };
        let blurred = values.masked_blur(&mask, 1, 1, Edge::Clamp, -1.0);
        assert_eq!(&blurred.values[..2], &[1.0, 1.0]);
        assert_eq!(blurred.values[3], -1.0, "nothing covered nearby");
    }

    #[test]
    fn oklab_round_trips_and_palette_pull_moves_toward_the_nearest() {
        for rgb in [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.2, 0.5, 0.9],
            [0.8, 0.1, 0.05],
        ] {
            let back = from_oklab(to_oklab(rgb));
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 1e-4, "{rgb:?} -> {back:?}");
            }
        }
        assert!((to_oklab([1.0, 1.0, 1.0])[0] - 1.0).abs() < 1e-4);
        let palette = [to_oklab([1.0, 0.0, 0.0]), to_oklab([0.0, 0.0, 1.0])];
        let reddish = pull_toward_palette([0.6, 0.2, 0.2], &palette, 1.0);
        assert!(
            (reddish[0] - 1.0).abs() < 1e-3 && reddish[2] < 1e-3,
            "{reddish:?}"
        );
        let halfway = pull_toward_palette([0.6, 0.2, 0.2], &palette, 0.5);
        assert!(halfway[0] > 0.6 && halfway[1] < 0.2, "{halfway:?}");
        assert_eq!(pull_toward_palette([0.3; 3], &[], 1.0), [0.3; 3]);
        assert!((luminance([1.0, 1.0, 1.0]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn coverage_rasterizes_uv_triangles() {
        let mut half = quad();
        half.indices.truncate(3); // One triangle: the lower-left half of the UV square.
        let mask = uv_coverage(&[&half], 8, 0);
        let covered: f32 = mask.values.iter().sum();
        assert!(
            (24.0..=40.0).contains(&covered),
            "about half of 64: {covered}"
        );
        assert_eq!(mask.values[7 * 8], 1.0, "bottom-left texel (u 0, v 1)");
        assert_eq!(mask.values[7], 0.0, "top-right texel");
        let full = uv_coverage(&[&quad()], 8, 0);
        assert!(full.values.iter().all(|&v| v == 1.0));
        let grown = uv_coverage(&[&half], 8, 1);
        let more: f32 = grown.values.iter().sum();
        assert!(more > covered);
    }
}
