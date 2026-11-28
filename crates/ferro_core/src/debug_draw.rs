//! Debug line segments shared by subsystems that do not know each other (physics produces
//! collider wireframes, the renderer draws them in debug views).

use glam::{Quat, Vec3};

/// A colored line segment in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DebugLine {
    /// Start point in meters.
    pub start: Vec3,
    /// End point in meters.
    pub end: Vec3,
    /// Linear RGBA color.
    pub color: [f32; 4],
}

/// Lines collected for one frame or tick.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugLines {
    lines: Vec<DebugLine>,
}

impl DebugLines {
    /// Adds one segment.
    pub fn line(&mut self, start: Vec3, end: Vec3, color: [f32; 4]) {
        self.lines.push(DebugLine { start, end, color });
    }

    /// Adds the 12 edges of a box with half extents `half`, rotated and centered at `center`.
    pub fn oriented_box(&mut self, center: Vec3, rotation: Quat, half: Vec3, color: [f32; 4]) {
        let corner = |x: f32, y: f32, z: f32| center + rotation * (half * Vec3::new(x, y, z));
        let c = [
            corner(-1.0, -1.0, -1.0),
            corner(1.0, -1.0, -1.0),
            corner(1.0, 1.0, -1.0),
            corner(-1.0, 1.0, -1.0),
            corner(-1.0, -1.0, 1.0),
            corner(1.0, -1.0, 1.0),
            corner(1.0, 1.0, 1.0),
            corner(-1.0, 1.0, 1.0),
        ];
        const EDGES: [(usize, usize); 12] = [
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (4, 5),
            (5, 6),
            (6, 7),
            (7, 4),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];
        for (a, b) in EDGES {
            self.line(c[a], c[b], color);
        }
    }

    /// Adds three axis-aligned circles approximating a sphere (`segments` per circle, min 3).
    pub fn sphere(&mut self, center: Vec3, radius: f32, segments: u32, color: [f32; 4]) {
        let n = segments.max(3);
        let point = |axis: usize, i: u32| {
            let angle = std::f32::consts::TAU * i as f32 / n as f32;
            let (s, c) = angle.sin_cos();
            let local = match axis {
                0 => Vec3::new(0.0, c, s),
                1 => Vec3::new(c, 0.0, s),
                _ => Vec3::new(c, s, 0.0),
            };
            center + local * radius
        };
        for axis in 0..3 {
            for i in 0..n {
                self.line(point(axis, i), point(axis, i + 1), color);
            }
        }
    }

    /// Appends all lines of `other`.
    pub fn extend(&mut self, other: &Self) {
        self.lines.extend_from_slice(&other.lines);
    }

    /// Removes all lines.
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// The collected lines, in insertion order.
    pub fn lines(&self) -> &[DebugLine] {
        &self.lines
    }

    /// Number of lines.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// True if there are no lines.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::DebugLines;

    #[test]
    fn shapes_produce_the_expected_segments() {
        let mut lines = DebugLines::default();
        assert!(lines.is_empty());
        lines.oriented_box(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, [1.0; 4]);
        assert_eq!(lines.len(), 12);
        assert!(
            lines
                .lines()
                .iter()
                .all(|l| (l.start - l.end).length() > 1.9)
        );
        lines.sphere(Vec3::Y, 0.5, 8, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(lines.len(), 12 + 24);
        let mut all = DebugLines::default();
        all.extend(&lines);
        assert_eq!(all, lines);
        all.clear();
        assert!(all.is_empty());
    }
}
