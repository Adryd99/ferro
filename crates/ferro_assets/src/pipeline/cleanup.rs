//! The builtin counterpart of `clean.py` (ADR-0032), for tests and machines without Blender:
//! degenerate triangles and small floating pieces removed, then meshoptimizer decimation to
//! the budget. No bake follows; the source's own normal and occlusion maps are reused.

use std::collections::BTreeMap;

use crate::model::{Mesh, Primitive};
use crate::pipeline::lod::{compact, simplify};
use crate::pipeline::texel::triangle_area;

/// What the builtin cleanup did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CleanupStats {
    /// Triangles of the input.
    pub triangles_in: usize,
    /// Connected pieces found (vertices at the same position connect).
    pub islands: usize,
    /// Pieces removed for having too little area.
    pub islands_removed: usize,
    /// Triangles after cleanup, before decimation.
    pub triangles_cleaned: usize,
    /// Triangles of the result.
    pub triangles_out: usize,
}

/// Removes degenerate triangles and pieces with less than `min_island_area` of the total
/// area, then decimates to at most `target` triangles (if given).
pub fn reduce(mesh: &Mesh, min_island_area: f32, target: Option<usize>) -> (Mesh, CleanupStats) {
    let mut stats = CleanupStats {
        triangles_in: mesh.triangle_count(),
        ..CleanupStats::default()
    };
    // Every triangle, as (primitive, corner indices), and a welded id per vertex.
    let mut ids: BTreeMap<[u32; 3], usize> = BTreeMap::new();
    let mut welded: Vec<Vec<usize>> = Vec::new();
    for primitive in &mesh.primitives {
        welded.push(
            primitive
                .data
                .positions
                .iter()
                .map(|p| {
                    let next = ids.len();
                    *ids.entry(p.map(|v| if v == 0.0 { 0 } else { v.to_bits() }))
                        .or_insert(next)
                })
                .collect(),
        );
    }
    let mut parent: Vec<usize> = (0..ids.len()).collect();
    let mut triangles: Vec<(usize, [u32; 3])> = Vec::new();
    for (index, primitive) in mesh.primitives.iter().enumerate() {
        for triangle in primitive.data.indices.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|i| welded[index][i as usize]);
            if a == b || b == c || c == a {
                continue;
            }
            union(&mut parent, a, b);
            union(&mut parent, b, c);
            triangles.push((index, *triangle));
        }
    }
    // Area per island, keyed by the island's root.
    let mut areas: BTreeMap<usize, f64> = BTreeMap::new();
    let mut total = 0.0;
    for &(index, triangle) in &triangles {
        let root = find(&mut parent, welded[index][triangle[0] as usize]);
        let positions = &mesh.primitives[index].data.positions;
        let [a, b, c] = triangle.map(|i| positions[i as usize]);
        let area = triangle_area(a, b, c);
        *areas.entry(root).or_default() += area;
        total += area;
    }
    stats.islands = areas.len();
    let threshold = f64::from(min_island_area) * total;
    let keep = |root: &usize| areas.get(root).is_some_and(|&area| area >= threshold);
    stats.islands_removed = areas.keys().filter(|root| !keep(root)).count();

    let mut kept: Vec<Vec<u32>> = vec![Vec::new(); mesh.primitives.len()];
    for &(index, triangle) in &triangles {
        let root = find(&mut parent, welded[index][triangle[0] as usize]);
        if keep(&root) {
            kept[index].extend(triangle);
        }
    }
    let cleaned = Mesh {
        name: mesh.name.clone(),
        primitives: mesh
            .primitives
            .iter()
            .zip(kept)
            .filter(|(_, indices)| !indices.is_empty())
            .map(|(primitive, indices)| Primitive {
                data: compact(&primitive.data, &indices),
                material: primitive.material,
            })
            .collect(),
    };
    stats.triangles_cleaned = cleaned.triangle_count();
    let reduced = match target {
        Some(target) => simplify(&cleaned, target),
        None => cleaned,
    };
    stats.triangles_out = reduced.triangle_count();
    (reduced, stats)
}

fn find(parent: &mut [usize], mut node: usize) -> usize {
    while parent[node] != node {
        parent[node] = parent[parent[node]];
        node = parent[node];
    }
    node
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(parent, a), find(parent, b));
    if a != b {
        // The smaller root wins, so roots do not depend on the order of unions.
        let (low, high) = if a < b { (a, b) } else { (b, a) };
        parent[high] = low;
    }
}

#[cfg(test)]
mod tests {
    use super::reduce;
    use crate::geometry::tests::sphere;
    use crate::model::{Mesh, Primitive};
    use crate::pipeline::normalize::append;

    #[test]
    fn small_floating_pieces_are_removed_and_the_rest_decimated() {
        let mut data = sphere(16, 24);
        let mut chip = sphere(4, 6);
        for p in &mut chip.positions {
            *p = [p[0] * 0.01 + 3.0, p[1] * 0.01, p[2] * 0.01];
        }
        append(&mut data, &chip);
        // A degenerate triangle on the big sphere.
        data.indices.extend([0, 0, 1]);
        let mesh = Mesh {
            name: None,
            primitives: vec![Primitive {
                data,
                material: Some(0),
            }],
        };
        let (reduced, stats) = reduce(&mesh, 0.001, Some(300));
        assert_eq!(stats.islands, 2);
        assert_eq!(stats.islands_removed, 1);
        assert_eq!(stats.triangles_in, 16 * 24 * 2 + 4 * 6 * 2 + 1);
        assert!(
            stats.triangles_cleaned < 16 * 24 * 2,
            "poles and the chip are gone"
        );
        assert!(
            stats.triangles_out <= 300 && stats.triangles_out > 200,
            "{stats:?}"
        );
        let max_x = reduced.primitives[0]
            .data
            .positions
            .iter()
            .map(|p| p[0])
            .fold(f32::MIN, f32::max);
        assert!(max_x <= 1.0, "the chip at x = 3 was removed");
        assert_eq!(reduce(&mesh, 0.001, Some(300)).0, reduced, "deterministic");
    }
}
