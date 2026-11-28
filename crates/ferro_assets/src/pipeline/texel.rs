//! Texture sizes (ADR-0033): from the texel density target for environment assets, the budget
//! maximum otherwise, never beyond the source texture.

use crate::mesh::MeshData;
use crate::pipeline::config::Budget;

/// Surface area and UV area of some triangles.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SurfaceStats {
    /// Area in square meters.
    pub area: f64,
    /// Area in UV space (1 is the whole texture once).
    pub uv_area: f64,
}

impl SurfaceStats {
    /// The stats of every triangle of `data`.
    pub fn of(data: &MeshData) -> Self {
        let mut stats = Self::default();
        for triangle in data.indices.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|i| i as usize);
            let (Some(pa), Some(pb), Some(pc)) = (
                data.positions.get(a),
                data.positions.get(b),
                data.positions.get(c),
            ) else {
                continue;
            };
            stats.area += triangle_area(*pa, *pb, *pc);
            if let (Some(ta), Some(tb), Some(tc)) =
                (data.uvs.get(a), data.uvs.get(b), data.uvs.get(c))
            {
                let s = [f64::from(tb[0] - ta[0]), f64::from(tb[1] - ta[1])];
                let t = [f64::from(tc[0] - ta[0]), f64::from(tc[1] - ta[1])];
                stats.uv_area += 0.5 * (s[0] * t[1] - s[1] * t[0]).abs();
            }
        }
        stats
    }

    /// Sum of two stats.
    pub fn plus(self, other: Self) -> Self {
        Self {
            area: self.area + other.area,
            uv_area: self.uv_area + other.uv_area,
        }
    }

    /// Texels per meter a square texture of `size` pixels gives these triangles, if they have
    /// both area and UV area.
    pub fn texel_density(self, size: u32) -> Option<f32> {
        (self.area > 0.0 && self.uv_area > 0.0)
            .then(|| (f64::from(size) * (self.uv_area / self.area).sqrt()) as f32)
    }
}

/// Area of a triangle in square meters, computed in `f64`.
pub(crate) fn triangle_area(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f64 {
    let u = sub3(b, a);
    let v = sub3(c, a);
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    0.5 * (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt()
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    [
        f64::from(a[0]) - f64::from(b[0]),
        f64::from(a[1]) - f64::from(b[1]),
        f64::from(a[2]) - f64::from(b[2]),
    ]
}

/// The power of two nearest to `value` on a logarithmic scale (at least 1).
pub fn nearest_power_of_two(value: f64) -> u32 {
    if value.is_nan() || value <= 1.0 {
        return 1;
    }
    let exponent = libm::round(libm::log2(value)).min(31.0);
    1u32 << (exponent as u32)
}

/// The square texture size for a material (ADR-0033): from `density` pixels per meter when the
/// budget asks for it, else the budget maximum; clamped to `[min_size, budget]` (the budget
/// wins if it is the smaller), then never past the power of two nearest to the source
/// texture's longer edge (no upscaling, even below `min_size`).
pub fn texture_size(
    stats: SurfaceStats,
    budget: &Budget,
    density: f32,
    min_size: u32,
    source_edge: Option<u32>,
) -> u32 {
    let max = budget.texture_size;
    let wanted = if budget.texel_density && stats.area > 0.0 && stats.uv_area > 0.0 {
        nearest_power_of_two(f64::from(density) * (stats.area / stats.uv_area).sqrt())
    } else {
        max
    };
    let size = wanted.clamp(min_size.min(max), max);
    match source_edge {
        Some(edge) => size.min(nearest_power_of_two(f64::from(edge))),
        None => size,
    }
}

#[cfg(test)]
mod tests {
    use super::{SurfaceStats, nearest_power_of_two, texture_size};
    use crate::geometry::tests::quad;
    use crate::meta::ImportProfile;
    use crate::pipeline::config::Budget;

    #[test]
    fn stats_measure_world_and_uv_areas() {
        let mut quad = quad();
        let stats = SurfaceStats::of(&quad);
        assert!((stats.area - 1.0).abs() < 1e-9 && (stats.uv_area - 1.0).abs() < 1e-9);
        for position in &mut quad.positions {
            position[0] *= 2.0;
        }
        for uv in &mut quad.uvs {
            uv[1] *= 0.5;
        }
        let stats = SurfaceStats::of(&quad);
        assert!((stats.area - 2.0).abs() < 1e-9 && (stats.uv_area - 0.5).abs() < 1e-9);
        assert_eq!(stats.texel_density(1024), Some(512.0));
        assert_eq!(SurfaceStats::default().texel_density(1024), None);
        assert_eq!(stats.plus(stats).area, 4.0);
    }

    #[test]
    fn powers_of_two_round_in_log_space() {
        assert_eq!(nearest_power_of_two(0.0), 1);
        assert_eq!(nearest_power_of_two(1000.0), 1024);
        assert_eq!(nearest_power_of_two(1448.0), 1024, "just below 2^10.5");
        assert_eq!(nearest_power_of_two(1449.0), 2048);
        assert_eq!(nearest_power_of_two(f64::NAN), 1);
    }

    #[test]
    fn sizes_follow_density_budget_and_source() {
        let prop = Budget::of(ImportProfile::Prop);
        // A 1 m² surface using a quarter of the UV square: 512 * sqrt(4) = 1024 px.
        let quarter = SurfaceStats {
            area: 1.0,
            uv_area: 0.25,
        };
        assert_eq!(texture_size(quarter, &prop, 512.0, 64, None), 1024);
        assert_eq!(texture_size(quarter, &prop, 512.0, 64, Some(300)), 256);
        let huge = SurfaceStats {
            area: 100.0,
            uv_area: 0.5,
        };
        assert_eq!(
            texture_size(huge, &prop, 512.0, 64, None),
            1024,
            "budget max"
        );
        let tiny = SurfaceStats {
            area: 0.0001,
            uv_area: 1.0,
        };
        assert_eq!(texture_size(tiny, &prop, 512.0, 64, None), 64, "minimum");
        let weapon = Budget::of(ImportProfile::HeroWeapon);
        assert_eq!(texture_size(tiny, &weapon, 512.0, 64, None), 2048);
        assert_eq!(texture_size(tiny, &weapon, 512.0, 64, Some(1024)), 1024);
        assert_eq!(
            texture_size(tiny, &prop, 512.0, 64, Some(16)),
            16,
            "never upscaled"
        );
        assert_eq!(
            texture_size(SurfaceStats::default(), &prop, 512.0, 64, None),
            1024,
            "no UVs: the maximum"
        );
        let small = Budget {
            texture_size: 32,
            ..Budget::of(ImportProfile::Prop)
        };
        assert_eq!(
            texture_size(tiny, &small, 512.0, 64, None),
            32,
            "the budget wins over the minimum"
        );
    }
}
