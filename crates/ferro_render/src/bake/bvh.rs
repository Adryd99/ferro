//! Bounding volume hierarchy over the bake's triangles (ADR-0190): a binary tree built on one
//! thread with a binned surface area heuristic, every choice tied by the lowest index, so the
//! same triangles always give the same tree; closest-hit and any-hit traversal.

use ferro_core::math::Vec3;

use super::ray::{Ray, TriangleHit, box_entry};

/// Bins per axis of the surface area heuristic.
const BINS: usize = 16;
/// Largest leaf the heuristic may keep when splitting does not pay.
const MAX_LEAF: usize = 8;
/// Deepest node: always a leaf, so the traversal stack of [`STACK`] entries never overflows.
const MAX_DEPTH: u32 = 60;
/// Entries of the traversal stack (one per level at most).
const STACK: usize = 64;
/// Cost of visiting a node relative to testing a triangle.
const TRAVERSAL_COST: f32 = 1.0;

/// A node: its box and either two children or a run of triangles.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// Interior: index of the second child (the first one follows the node). Leaf: first
    /// triangle in leaf order.
    index: u32,
    /// Triangles of a leaf; 0 for an interior node.
    count: u32,
}

/// A hit of the closest-hit query.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BvhHit {
    /// Index of the triangle in the input of [`Bvh::build`].
    pub triangle: u32,
    pub hit: TriangleHit,
}

/// The tree with the triangles in leaf order.
#[derive(Debug, Clone, Default)]
pub(super) struct Bvh {
    nodes: Vec<Node>,
    vertices: Vec<[Vec3; 3]>,
    /// Input index of every triangle, in leaf order.
    ids: Vec<u32>,
}

/// Bounds and centroid of one triangle.
#[derive(Debug, Clone, Copy)]
struct Primitive {
    min: Vec3,
    max: Vec3,
    centroid: Vec3,
}

/// An empty box that grows to contain what is added.
#[derive(Debug, Clone, Copy)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    const EMPTY: Self = Self {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };

    fn grow(&mut self, min: Vec3, max: Vec3) {
        self.min = self.min.min(min);
        self.max = self.max.max(max);
    }

    /// Surface area; 0 for an empty box.
    fn area(&self) -> f32 {
        let size = (self.max - self.min).max(Vec3::ZERO);
        2.0 * (size.x * size.y + size.y * size.z + size.z * size.x)
    }
}

/// A range of primitives (in `order`) waiting to become a node.
struct Task {
    start: usize,
    end: usize,
    depth: u32,
    /// The interior node whose second child this range is.
    parent: Option<usize>,
}

impl Bvh {
    /// Builds the tree over `triangles` (vertex positions; every triangle must have an area).
    pub(super) fn build(triangles: &[[Vec3; 3]]) -> Self {
        let primitives: Vec<Primitive> = triangles
            .iter()
            .map(|[a, b, c]| {
                let (min, max) = (a.min(*b).min(*c), a.max(*b).max(*c));
                Primitive {
                    min,
                    max,
                    centroid: (min + max) * 0.5,
                }
            })
            .collect();
        let mut order: Vec<u32> = (0..triangles.len() as u32).collect();
        let mut nodes: Vec<Node> = Vec::with_capacity(triangles.len() * 2);
        let mut stack = Vec::new();
        if !triangles.is_empty() {
            stack.push(Task {
                start: 0,
                end: triangles.len(),
                depth: 0,
                parent: None,
            });
        }
        let mut scratch = Vec::new();
        while let Some(task) = stack.pop() {
            let index = nodes.len();
            if let Some(parent) = task.parent {
                nodes[parent].index = index as u32;
            }
            let range = &order[task.start..task.end];
            let mut bounds = Bounds::EMPTY;
            for &id in range {
                let primitive = &primitives[id as usize];
                bounds.grow(primitive.min, primitive.max);
            }
            match split(&primitives, &mut order, &task, &bounds, &mut scratch) {
                None => nodes.push(Node {
                    min: bounds.min,
                    max: bounds.max,
                    index: task.start as u32,
                    count: (task.end - task.start) as u32,
                }),
                Some(middle) => {
                    nodes.push(Node {
                        min: bounds.min,
                        max: bounds.max,
                        index: 0,
                        count: 0,
                    });
                    // The second child is built after the whole first subtree, which takes the
                    // indices right after this node.
                    stack.push(Task {
                        start: middle,
                        end: task.end,
                        depth: task.depth + 1,
                        parent: Some(index),
                    });
                    stack.push(Task {
                        start: task.start,
                        end: middle,
                        depth: task.depth + 1,
                        parent: None,
                    });
                }
            }
        }
        Self {
            nodes,
            vertices: order.iter().map(|&id| triangles[id as usize]).collect(),
            ids: order,
        }
    }

    /// Nodes of the tree.
    pub(super) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The closest triangle `ray` hits before `t_max`, ignoring the triangle `skip` (the one the
    /// ray leaves; `u32::MAX` for none).
    pub(super) fn closest(&self, ray: &Ray, t_max: f32, skip: u32) -> Option<BvhHit> {
        let root = self.nodes.first()?;
        box_entry(ray, root.min, root.max, t_max)?;
        let mut best: Option<BvhHit> = None;
        let mut limit = t_max;
        // Pending far children with the distance where the ray enters them.
        let mut stack = [(0u32, 0.0f32); STACK];
        let mut top = 0;
        let mut node = 0usize;
        loop {
            let current = self.nodes[node];
            if current.count > 0 {
                let first = current.index as usize;
                for slot in first..first + current.count as usize {
                    let id = self.ids[slot];
                    if id == skip {
                        continue;
                    }
                    if let Some(hit) = ray.intersect(&self.vertices[slot], limit) {
                        limit = hit.t;
                        best = Some(BvhHit { triangle: id, hit });
                    }
                }
            } else {
                let (left, right) = (node + 1, current.index as usize);
                let enter = |child: usize| {
                    let n = &self.nodes[child];
                    box_entry(ray, n.min, n.max, limit)
                };
                match (enter(left), enter(right)) {
                    (Some(a), Some(b)) => {
                        let (near, far, far_t) = if b < a {
                            (right, left, a)
                        } else {
                            (left, right, b)
                        };
                        stack[top] = (far as u32, far_t);
                        top += 1;
                        node = near;
                        continue;
                    }
                    (Some(_), None) => {
                        node = left;
                        continue;
                    }
                    (None, Some(_)) => {
                        node = right;
                        continue;
                    }
                    (None, None) => {}
                }
            }
            // Next pending node that may still hold a closer hit.
            loop {
                if top == 0 {
                    return best;
                }
                top -= 1;
                let (pending, entry) = stack[top];
                if entry <= limit {
                    node = pending as usize;
                    break;
                }
            }
        }
    }

    /// True if `ray` hits any triangle before `t_max`, ignoring the triangle `skip`.
    pub(super) fn occluded(&self, ray: &Ray, t_max: f32, skip: u32) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        // The root, then for every interior node its second child below its first.
        let mut stack = [0u32; STACK];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let index = stack[top] as usize;
            let current = self.nodes[index];
            if box_entry(ray, current.min, current.max, t_max).is_none() {
                continue;
            }
            if current.count > 0 {
                let first = current.index as usize;
                for slot in first..first + current.count as usize {
                    if self.ids[slot] != skip
                        && ray.intersect(&self.vertices[slot], t_max).is_some()
                    {
                        return true;
                    }
                }
            } else {
                stack[top] = current.index;
                stack[top + 1] = index as u32 + 1;
                top += 2;
            }
        }
        false
    }
}

/// Splits the primitives of `task` (reordering `order` in place, stably) and returns where the
/// second half starts, or `None` to make a leaf.
fn split(
    primitives: &[Primitive],
    order: &mut [u32],
    task: &Task,
    bounds: &Bounds,
    scratch: &mut Vec<u32>,
) -> Option<usize> {
    let count = task.end - task.start;
    if count <= 1 || task.depth >= MAX_DEPTH {
        return None;
    }
    let range = &order[task.start..task.end];
    let mut centroids = Bounds::EMPTY;
    for &id in range {
        let c = primitives[id as usize].centroid;
        centroids.grow(c, c);
    }
    let parent_area = bounds.area();
    // Best (cost, axis, plane); equal costs go to the lowest axis, then the lowest plane.
    let mut best: Option<(f32, usize, usize)> = None;
    for axis in 0..3 {
        let extent = centroids.max[axis] - centroids.min[axis];
        // Finite inputs: no NaN here, only empty extents and flat boxes to skip.
        if extent <= 0.0 || parent_area <= 0.0 {
            continue;
        }
        let scale = BINS as f32 / extent;
        let mut bins = [(0usize, Bounds::EMPTY); BINS];
        for &id in range {
            let primitive = &primitives[id as usize];
            let bin = bin_of(primitive.centroid[axis], centroids.min[axis], scale);
            bins[bin].0 += 1;
            bins[bin].1.grow(primitive.min, primitive.max);
        }
        // Areas and counts of everything left of each plane, then right of it.
        let mut left = [(0usize, 0.0f32); BINS];
        let mut running = (0usize, Bounds::EMPTY);
        for plane in 1..BINS {
            running.0 += bins[plane - 1].0;
            running.1.grow(bins[plane - 1].1.min, bins[plane - 1].1.max);
            left[plane] = (running.0, running.1.area());
        }
        let mut running = (0usize, Bounds::EMPTY);
        for plane in (1..BINS).rev() {
            running.0 += bins[plane].0;
            running.1.grow(bins[plane].1.min, bins[plane].1.max);
            let (left_count, left_area) = left[plane];
            if left_count == 0 || running.0 == 0 {
                continue;
            }
            let cost = TRAVERSAL_COST
                + (left_area * left_count as f32 + running.1.area() * running.0 as f32)
                    / parent_area;
            let better = match best {
                None => true,
                Some((best_cost, best_axis, best_plane)) => {
                    cost < best_cost
                        || (cost == best_cost && (axis, plane) < (best_axis, best_plane))
                }
            };
            if better {
                best = Some((cost, axis, plane));
            }
        }
    }
    let middle = match best {
        Some((cost, axis, plane)) if cost < count as f32 || count > MAX_LEAF => {
            let (min, extent) = (
                centroids.min[axis],
                centroids.max[axis] - centroids.min[axis],
            );
            let scale = BINS as f32 / extent;
            scratch.clear();
            let slice = &mut order[task.start..task.end];
            let left_of =
                |id: u32| bin_of(primitives[id as usize].centroid[axis], min, scale) < plane;
            scratch.extend(slice.iter().copied().filter(|&id| left_of(id)));
            let left_count = scratch.len();
            scratch.extend(slice.iter().copied().filter(|&id| !left_of(id)));
            slice.copy_from_slice(scratch);
            task.start + left_count
        }
        Some(_) => return None,
        // Every centroid in one place: halve the index range of a large leaf.
        None if count > MAX_LEAF => task.start + count / 2,
        None => return None,
    };
    Some(middle)
}

/// The bin of a centroid coordinate `c` on an axis starting at `min` with `scale` bins per
/// meter.
fn bin_of(c: f32, min: f32, scale: f32) -> usize {
    (((c - min) * scale) as usize).min(BINS - 1)
}

#[cfg(test)]
mod tests {
    use ferro_core::Rng;
    use ferro_core::math::Vec3;

    use super::{Bvh, MAX_DEPTH, Node};
    use crate::bake::ray::Ray;

    fn point(rng: &mut Rng, size: f32) -> Vec3 {
        Vec3::new(
            rng.range(-size..size),
            rng.range(-size..size),
            rng.range(-size..size),
        )
    }

    /// Small random triangles scattered in a 10 m box, plus a few large ones.
    fn soup(count: usize, seed: u64) -> Vec<[Vec3; 3]> {
        let mut rng = Rng::from_seed(seed);
        (0..count)
            .map(|i| {
                let center = point(&mut rng, 5.0);
                let size = if i % 50 == 0 { 3.0 } else { 0.4 };
                [
                    center + point(&mut rng, size),
                    center + point(&mut rng, size),
                    center + point(&mut rng, size),
                ]
            })
            .collect()
    }

    fn brute_closest(triangles: &[[Vec3; 3]], ray: &Ray, skip: u32) -> Option<(u32, f32)> {
        let mut best: Option<(u32, f32)> = None;
        for (id, triangle) in triangles.iter().enumerate() {
            if id as u32 == skip {
                continue;
            }
            let limit = best.map_or(f32::INFINITY, |(_, t)| t);
            if let Some(hit) = ray.intersect(triangle, limit) {
                best = Some((id as u32, hit.t));
            }
        }
        best
    }

    #[test]
    fn queries_match_a_brute_force_search() {
        let triangles = soup(600, 3);
        let bvh = Bvh::build(&triangles);
        let mut rng = Rng::from_seed(9);
        let mut hits = 0;
        for i in 0..2000 {
            let origin = point(&mut rng, 8.0);
            let direction = point(&mut rng, 1.0).normalize_or(Vec3::X);
            let ray = Ray::new(origin, direction);
            let skip = if i % 3 == 0 {
                (i % 600) as u32
            } else {
                u32::MAX
            };
            let expected = brute_closest(&triangles, &ray, skip);
            let found = bvh.closest(&ray, f32::INFINITY, skip);
            assert_eq!(
                found.map(|h| (h.triangle, h.hit.t)),
                expected,
                "ray {i}: {origin} {direction}"
            );
            for limit in [0.5, 3.0, f32::INFINITY] {
                let blocked = brute_closest(&triangles, &ray, skip).is_some_and(|(_, t)| t < limit);
                assert_eq!(bvh.occluded(&ray, limit, skip), blocked, "ray {i}, {limit}");
            }
            hits += usize::from(expected.is_some());
        }
        assert!(hits > 150, "enough test rays hit something: {hits}");
    }

    fn check_node(bvh: &Bvh, index: usize, depth: u32, seen: &mut [u32]) {
        let node: Node = bvh.nodes[index];
        assert!(depth <= MAX_DEPTH);
        if node.count > 0 {
            for slot in node.index..node.index + node.count {
                let [a, b, c] = bvh.vertices[slot as usize];
                for v in [a, b, c] {
                    assert!(v.cmpge(node.min).all() && v.cmple(node.max).all());
                }
                seen[bvh.ids[slot as usize] as usize] += 1;
            }
        } else {
            for child in [index + 1, node.index as usize] {
                let inner = bvh.nodes[child];
                assert!(inner.min.cmpge(node.min).all() && inner.max.cmple(node.max).all());
                check_node(bvh, child, depth + 1, seen);
            }
        }
    }

    #[test]
    fn every_triangle_sits_in_exactly_one_leaf_inside_its_boxes() {
        let triangles = soup(1000, 5);
        let bvh = Bvh::build(&triangles);
        let mut seen = vec![0; triangles.len()];
        check_node(&bvh, 0, 0, &mut seen);
        assert!(seen.iter().all(|&n| n == 1));
        assert!(bvh.node_count() > 100 && bvh.node_count() < 2 * triangles.len());
    }

    #[test]
    fn builds_are_repeatable_and_handle_degenerate_layouts() {
        let triangles = soup(300, 11);
        let (a, b) = (Bvh::build(&triangles), Bvh::build(&triangles));
        assert_eq!(a.nodes, b.nodes);
        assert_eq!(a.ids, b.ids);
        // Forty copies of one triangle: no centroid split exists, the index range is halved.
        let same = vec![[Vec3::ZERO, Vec3::X, Vec3::Y]; 40];
        let bvh = Bvh::build(&same);
        let mut seen = vec![0; same.len()];
        check_node(&bvh, 0, 0, &mut seen);
        assert!(seen.iter().all(|&n| n == 1));
        let ray = Ray::new(Vec3::new(0.2, 0.2, 1.0), Vec3::NEG_Z);
        assert_eq!(
            bvh.closest(&ray, f32::INFINITY, u32::MAX)
                .map(|h| h.triangle),
            Some(0)
        );
        let empty = Bvh::build(&[]);
        assert!(empty.closest(&ray, f32::INFINITY, u32::MAX).is_none());
        assert!(!empty.occluded(&ray, f32::INFINITY, u32::MAX));
    }
}
