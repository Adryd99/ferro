//! The wireframe view without a wireframe pass in the renderer (ADR-0133): the edges of the
//! triangles that face the camera, projected with the camera's matrix and drawn on the CPU over
//! the shaded image, where a depth buffer of the same triangles shows them (hidden lines
//! removed).

use std::collections::BTreeSet;

use ferro_assets::Mesh;
use ferro_core::math::{Mat4, Vec2, Vec3};
use ferro_testkit::{Rgba, RgbaImage};

/// Line color: dark, so edges read on the lit model and on the gray sky.
const COLOR: [u8; 3] = [16, 20, 28];
/// Opacity of a line: dense meshes stay readable.
const OPACITY: f32 = 0.7;
/// How far behind the nearest surface (as a fraction of its distance) an edge still shows: the
/// edges of a surface lie on it, give or take the rasterization.
const DEPTH_TOLERANCE: f32 = 0.01;

/// A vertex on screen: its pixel position and `1 / w`, which is linear in screen space.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    pixel: Vec2,
    inverse_w: f32,
}

/// Draws over `image` the visible edges of `mesh`'s front-facing triangles (counter-clockwise
/// on screen, ADR-0021), seen through `view_projection` (a square image). An edge shared by
/// two such triangles of a primitive is drawn once.
pub fn draw_edges(image: &mut RgbaImage, mesh: &Mesh, view_projection: Mat4) {
    let size = Vec2::new(image.width() as f32, image.height() as f32);
    let projected: Vec<Vec<Option<Point>>> = mesh
        .primitives
        .iter()
        .map(|primitive| {
            primitive
                .data
                .positions
                .iter()
                .map(|&p| to_screen(view_projection, Vec3::from_array(p), size))
                .collect()
        })
        .collect();
    let mut depth = DepthBuffer::new(image.width(), image.height());
    for (primitive, screen) in mesh.primitives.iter().zip(&projected) {
        for triangle in triangles(&primitive.data.indices, screen) {
            depth.fill(triangle);
        }
    }
    for (primitive, screen) in mesh.primitives.iter().zip(&projected) {
        let mut edges = BTreeSet::new();
        for &corners in primitive.data.indices.as_chunks::<3>().0 {
            let [Some(a), Some(b), Some(c)] = corners.map(|i| point(screen, i)) else {
                continue;
            };
            // Screen y grows downwards, so a counter-clockwise triangle has a negative area.
            if (b.pixel - a.pixel).perp_dot(c.pixel - a.pixel) >= 0.0 {
                continue;
            }
            for (from, to) in [(0, 1), (1, 2), (2, 0)] {
                let (i, j) = (corners[from], corners[to]);
                edges.insert((i.min(j), i.max(j)));
            }
        }
        for (i, j) in edges {
            if let (Some(a), Some(b)) = (point(screen, i), point(screen, j)) {
                draw_line(image, &depth, a, b);
            }
        }
    }
}

/// The projected vertex `index`, if it exists and is in front of the camera.
fn point(screen: &[Option<Point>], index: u32) -> Option<Point> {
    screen.get(index as usize).copied().flatten()
}

/// The triangles of `indices` whose three vertices are on screen.
fn triangles<'a>(
    indices: &'a [u32],
    screen: &'a [Option<Point>],
) -> impl Iterator<Item = [Point; 3]> + 'a {
    indices.as_chunks::<3>().0.iter().filter_map(|&corners| {
        let [Some(a), Some(b), Some(c)] = corners.map(|i| point(screen, i)) else {
            return None;
        };
        Some([a, b, c])
    })
}

/// The pixel position and `1 / w` of `point`, or `None` when it is behind the camera or not
/// finite.
fn to_screen(view_projection: Mat4, point: Vec3, size: Vec2) -> Option<Point> {
    let clip = view_projection * point.extend(1.0);
    if clip.w <= 1e-6 || !clip.w.is_finite() {
        return None;
    }
    let ndc = Vec2::new(clip.x, clip.y) / clip.w;
    let pixel = Vec2::new((ndc.x * 0.5 + 0.5) * size.x, (0.5 - ndc.y * 0.5) * size.y);
    pixel.is_finite().then_some(Point {
        pixel,
        inverse_w: 1.0 / clip.w,
    })
}

/// The nearest surface under each pixel, as the largest `1 / w` (0: nothing).
struct DepthBuffer {
    width: u32,
    height: u32,
    inverse_w: Vec<f32>,
}

impl DepthBuffer {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            inverse_w: vec![0.0; width as usize * height as usize],
        }
    }

    /// Writes the triangle into the pixels whose centers it covers.
    fn fill(&mut self, [a, b, c]: [Point; 3]) {
        let area = (b.pixel - a.pixel).perp_dot(c.pixel - a.pixel);
        if area.abs() < 1e-9 {
            return;
        }
        let low = a.pixel.min(b.pixel).min(c.pixel).floor().max(Vec2::ZERO);
        let high = a
            .pixel
            .max(b.pixel)
            .max(c.pixel)
            .ceil()
            .min(Vec2::new(self.width as f32, self.height as f32));
        // Inside the image, so the casts are exact.
        for y in low.y as u32..high.y as u32 {
            for x in low.x as u32..high.x as u32 {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let weight_a = (c.pixel - b.pixel).perp_dot(p - b.pixel) / area;
                let weight_b = (a.pixel - c.pixel).perp_dot(p - c.pixel) / area;
                let weight_c = 1.0 - weight_a - weight_b;
                if weight_a < 0.0 || weight_b < 0.0 || weight_c < 0.0 {
                    continue;
                }
                let inverse_w =
                    weight_a * a.inverse_w + weight_b * b.inverse_w + weight_c * c.inverse_w;
                let slot = &mut self.inverse_w[(y * self.width + x) as usize];
                *slot = slot.max(inverse_w);
            }
        }
    }

    /// Whether a point at `inverse_w` over pixel (`x`, `y`) is not hidden by a nearer surface.
    fn shows(&self, x: u32, y: u32, inverse_w: f32) -> bool {
        let nearest = self.inverse_w[(y * self.width + x) as usize];
        inverse_w >= nearest * (1.0 - DEPTH_TOLERANCE)
    }
}

/// Blends a one-pixel line from `a` to `b` into `image` where `depth` shows it, clipped to the
/// image.
fn draw_line(image: &mut RgbaImage, depth: &DepthBuffer, a: Point, b: Point) {
    let size = Vec2::new(image.width() as f32, image.height() as f32);
    let Some((enter, leave)) = clip(a.pixel, b.pixel, size) else {
        return;
    };
    let delta = b.pixel - a.pixel;
    let steps = (delta * (leave - enter))
        .abs()
        .max_element()
        .ceil()
        .max(1.0);
    // Clipped to the image, so at most its diagonal: the cast cannot overflow.
    for step in 0..=steps as u32 {
        let t = enter + (leave - enter) * (step as f32 / steps);
        let pixel = a.pixel + delta * t;
        let (x, y) = (pixel.x.floor(), pixel.y.floor());
        if x < 0.0 || y < 0.0 || x >= size.x || y >= size.y {
            continue;
        }
        let (x, y) = (x as u32, y as u32);
        if depth.shows(x, y, a.inverse_w + (b.inverse_w - a.inverse_w) * t) {
            let blended = blend(*image.get_pixel(x, y));
            image.put_pixel(x, y, blended);
        }
    }
}

/// The pixel with the line color over it.
fn blend(pixel: Rgba<u8>) -> Rgba<u8> {
    let [r, g, b, _] = pixel.0;
    let mix = |under: u8, over: u8| {
        (f32::from(under) * (1.0 - OPACITY) + f32::from(over) * OPACITY).round() as u8
    };
    Rgba([mix(r, COLOR[0]), mix(g, COLOR[1]), mix(b, COLOR[2]), 255])
}

/// The parameters (from 0 at `a` to 1 at `b`) where the segment enters and leaves
/// `[0, size]` (Liang-Barsky), if it crosses it.
fn clip(a: Vec2, b: Vec2, size: Vec2) -> Option<(f32, f32)> {
    let delta = b - a;
    let (mut enter, mut leave) = (0.0_f32, 1.0_f32);
    for (p, q) in [
        (-delta.x, a.x),
        (delta.x, size.x - a.x),
        (-delta.y, a.y),
        (delta.y, size.y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let t = q / p;
        if p < 0.0 {
            enter = enter.max(t);
        } else {
            leave = leave.min(t);
        }
        if enter > leave {
            return None;
        }
    }
    Some((enter, leave))
}

#[cfg(test)]
mod tests {
    use ferro_assets::{Mesh, MeshData, Primitive};
    use ferro_core::math::{Mat4, Vec2};
    use ferro_testkit::{Rgba, RgbaImage};

    use super::{blend, clip, draw_edges};

    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);

    fn mesh(positions: Vec<[f32; 3]>, indices: Vec<u32>) -> Mesh {
        Mesh {
            name: None,
            primitives: vec![Primitive {
                data: MeshData {
                    positions,
                    indices,
                    ..MeshData::default()
                },
                material: None,
            }],
        }
    }

    /// Two triangles in normalized device coordinates (an identity matrix looks along -Z):
    /// one counter-clockwise, facing the camera, one clockwise.
    fn facing_and_not() -> Mesh {
        mesh(
            vec![
                [-0.8, -0.8, 0.0],
                [-0.2, -0.8, 0.0],
                [-0.5, -0.2, 0.0],
                [0.2, 0.2, 0.0],
                [0.5, 0.8, 0.0],
                [0.8, 0.2, 0.0],
            ],
            vec![0, 1, 2, 3, 4, 5],
        )
    }

    fn inked(image: &RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
        (x0..x1)
            .flat_map(|x| (y0..y1).map(move |y| (x, y)))
            .filter(|&(x, y)| *image.get_pixel(x, y) != WHITE)
            .count()
    }

    #[test]
    fn only_triangles_facing_the_camera_are_drawn() {
        let mut image = RgbaImage::from_pixel(100, 100, WHITE);
        draw_edges(&mut image, &facing_and_not(), Mat4::IDENTITY);
        // The counter-clockwise triangle is in the lower left (screen y grows downwards).
        assert!(inked(&image, 0, 50, 50, 100) > 60, "its three edges");
        assert_eq!(
            inked(&image, 50, 0, 100, 50),
            0,
            "the clockwise one is culled"
        );
        // The bottom edge of the drawn triangle is on row 90 (y = -0.8).
        assert_ne!(*image.get_pixel(30, 90), WHITE);
        assert_eq!(*image.get_pixel(30, 80), WHITE, "edges only, not filled");
    }

    #[test]
    fn edges_behind_a_nearer_surface_are_hidden() {
        // A big quad near the camera covers the left half; a triangle farther away crosses
        // behind it. A 90-degree perspective: w is the distance along -Z.
        let projection = Mat4::from_cols_array(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, -1.0, 0.0, 0.0, 0.0, 0.0,
        ]);
        let near = [
            [-2.0, -2.0, -2.0],
            [0.0, -2.0, -2.0],
            [0.0, 2.0, -2.0],
            [-2.0, 2.0, -2.0],
        ];
        let far = [[-3.0, -1.0, -4.0], [3.0, -1.0, -4.0], [0.0, 3.0, -4.0]];
        let mut positions = near.to_vec();
        positions.extend(far);
        let quads = mesh(positions, vec![0, 1, 2, 0, 2, 3, 4, 5, 6]);
        let mut image = RgbaImage::from_pixel(100, 100, WHITE);
        draw_edges(&mut image, &quads, projection);
        // The far triangle's bottom edge (y = -1 at 4 m: row 62) shows on the right of the
        // quad and is hidden behind it on the left.
        assert!(inked(&image, 60, 61, 80, 64) > 10, "visible part");
        assert_eq!(inked(&image, 25, 61, 45, 64), 0, "hidden part");
    }

    #[test]
    fn lines_are_clipped_and_blended() {
        let size = Vec2::new(10.0, 10.0);
        assert_eq!(
            clip(Vec2::new(-5.0, 5.0), Vec2::new(15.0, 5.0), size),
            Some((0.25, 0.75))
        );
        assert_eq!(
            clip(Vec2::new(-5.0, -1.0), Vec2::new(-1.0, -5.0), size),
            None
        );
        let mixed = blend(WHITE);
        assert!(mixed.0[0] < 100 && mixed.0[3] == 255, "{mixed:?}");
        // Points behind the camera are skipped instead of drawn mirrored.
        let mut image = RgbaImage::from_pixel(20, 20, WHITE);
        let behind = Mat4::from_cols_array(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0,
        ]);
        draw_edges(&mut image, &facing_and_not(), behind);
        assert_eq!(inked(&image, 0, 0, 20, 20), 0);
    }
}
