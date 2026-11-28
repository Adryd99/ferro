//! Vertex attribute generation on [`MeshData`] (ADR-0030): smooth normals, MikkTSpace tangents
//! and affine transforms. Everything is deterministic and bit-identical across platforms (no
//! platform math library: `acos` comes from `libm`).

use std::collections::BTreeMap;

use bevy_mikktspace::{Geometry, Ops, TangentSpace};
use ferro_core::math::{Mat3, Mat4, Vec3};

use crate::mesh::{MeshData, MeshError};

impl MeshData {
    /// Replaces the normals with smooth ones: the area-weighted normals of the faces around
    /// each vertex, summed over all vertices at the same position (so UV seams stay smooth),
    /// normalized. A vertex without a defined normal gets +Y.
    pub fn generate_smooth_normals(&mut self) -> Result<(), MeshError> {
        self.check_indices()?;
        let mut groups: BTreeMap<[u32; 3], usize> = BTreeMap::new();
        let group_of: Vec<usize> = self
            .positions
            .iter()
            .map(|p| {
                let next = groups.len();
                *groups.entry(position_key(*p)).or_insert(next)
            })
            .collect();
        let mut sums = vec![[0.0f32; 3]; groups.len()];
        for triangle in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|index| index as usize);
            let normal = cross(
                sub(self.positions[b], self.positions[a]),
                sub(self.positions[c], self.positions[a]),
            );
            for vertex in [a, b, c] {
                let sum = &mut sums[group_of[vertex]];
                for axis in 0..3 {
                    sum[axis] += normal[axis];
                }
            }
        }
        self.normals = group_of
            .iter()
            .map(|&group| normalize_or(sums[group], [0.0, 1.0, 0.0]))
            .collect();
        Ok(())
    }

    /// Replaces the tangents with MikkTSpace tangents in the glTF convention: `w = ±1` and
    /// `bitangent = cross(normal, tangent.xyz) * w` points toward decreasing `v` (image up).
    /// A vertex gets split only where MikkTSpace gives the faces around it different tangents.
    /// Corners MikkTSpace leaves undefined (degenerate triangles, degenerate UVs) take the
    /// tangent of their vertex, or an arbitrary tangent perpendicular to the normal.
    pub fn generate_tangents(&mut self) -> Result<(), MeshError> {
        self.tangents.clear();
        self.validate()?;
        // MikkTSpace excludes triangles with coincident positions from the tangent computation
        // and then searches every other triangle for each of their corners (quadratic): they
        // are left out here and inherit their vertex's tangent instead, same result.
        let faces: Vec<usize> = self
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, triangle)| {
                let [a, b, c] = triangle.map(|i| self.positions[i as usize]);
                a != b && b != c && c != a
            })
            .map(|(face, _)| face)
            .collect();
        let mut geometry = MikkGeometry {
            mesh: self,
            faces: &faces,
            corners: vec![None; self.indices.len()],
        };
        if bevy_mikktspace::generate_tangents::<_, LibmOps>(&mut geometry).is_err() {
            geometry.corners.fill(None); // No error exists in bevy_mikktspace 1.0; be safe.
        }
        let corners = geometry.corners;

        let vertex_count = self.positions.len();
        let mut chosen: Vec<Option<[f32; 4]>> = vec![None; vertex_count];
        let mut splits: BTreeMap<usize, Vec<([u32; 4], u32)>> = BTreeMap::new();
        let mut extra: Vec<(usize, [f32; 4])> = Vec::new();
        // Defined corners first, in order; then undefined ones inherit what their vertex got.
        let defined = corners
            .iter()
            .enumerate()
            .filter_map(|(corner, tangent)| tangent.map(|t| (corner, t)));
        for (corner, tangent) in defined {
            let vertex = self.indices[corner] as usize;
            let key = tangent.map(f32::to_bits);
            match chosen[vertex] {
                None => chosen[vertex] = Some(tangent),
                Some(first) if first.map(f32::to_bits) == key => {}
                Some(_) => {
                    let variants = splits.entry(vertex).or_default();
                    let index = match variants.iter().find(|(k, _)| *k == key) {
                        Some(&(_, index)) => index,
                        None => {
                            let index = u32::try_from(vertex_count + extra.len())
                                .map_err(|_| MeshError::IndexCount(self.indices.len()))?;
                            extra.push((vertex, tangent));
                            variants.push((key, index));
                            index
                        }
                    };
                    self.indices[corner] = index;
                }
            }
        }
        for (corner, tangent) in corners.iter().enumerate() {
            let vertex = self.indices[corner] as usize;
            if tangent.is_none() && chosen[vertex].is_none() {
                chosen[vertex] = Some(fallback_tangent(self.normals[vertex]));
            }
        }
        self.tangents = chosen
            .iter()
            .enumerate()
            .map(|(vertex, tangent)| {
                tangent.unwrap_or_else(|| fallback_tangent(self.normals[vertex]))
            })
            .collect();
        for (source, tangent) in extra {
            self.positions.push(self.positions[source]);
            self.normals.push(self.normals[source]);
            self.uvs.push(self.uvs[source]);
            self.tangents.push(tangent);
        }
        Ok(())
    }

    /// Applies an affine transform: positions by `matrix`, normals by its inverse transpose,
    /// tangents by its linear part. A mirroring transform flips the triangle winding and the
    /// tangent sign so front faces and normal maps stay correct.
    pub fn transform(&mut self, matrix: Mat4) {
        let linear = Mat3::from_mat4(matrix);
        let normal_matrix = linear.inverse().transpose();
        let mirrored = linear.determinant() < 0.0;
        for position in &mut self.positions {
            *position = matrix.transform_point3(Vec3::from(*position)).to_array();
        }
        for normal in &mut self.normals {
            let n = (normal_matrix * Vec3::from(*normal)).to_array();
            *normal = normalize_or(n, [0.0, 1.0, 0.0]);
        }
        for tangent in &mut self.tangents {
            let t = (linear * Vec3::new(tangent[0], tangent[1], tangent[2])).to_array();
            let [x, y, z] = normalize_or(t, [1.0, 0.0, 0.0]);
            let w = if mirrored { -tangent[3] } else { tangent[3] };
            *tangent = [x, y, z, w];
        }
        if mirrored {
            for triangle in self.indices.as_chunks_mut::<3>().0 {
                triangle.swap(1, 2);
            }
        }
    }

    /// Index count is a multiple of three and every index names a vertex.
    fn check_indices(&self) -> Result<(), MeshError> {
        if !self.indices.len().is_multiple_of(3) {
            return Err(MeshError::IndexCount(self.indices.len()));
        }
        let vertices = self.positions.len();
        match self
            .indices
            .iter()
            .enumerate()
            .find(|&(_, &i)| i as usize >= vertices)
        {
            Some((at, &index)) => Err(MeshError::IndexOutOfRange {
                index,
                at,
                vertices,
            }),
            None => Ok(()),
        }
    }
}

/// `sqrt` from the hardware (exactly rounded everywhere) and `acos` from `libm`.
struct LibmOps;

impl Ops for LibmOps {
    fn sqrt(x: f32) -> f32 {
        x.sqrt()
    }

    fn acos(x: f32) -> f32 {
        libm::acos(f64::from(x)) as f32
    }
}

/// MikkTSpace's view of the selected triangles of a mesh; results are collected per corner
/// of the whole index list.
struct MikkGeometry<'a> {
    mesh: &'a MeshData,
    /// Triangles given to MikkTSpace, as indices of triangles in `mesh.indices`.
    faces: &'a [usize],
    corners: Vec<Option<[f32; 4]>>,
}

impl MikkGeometry<'_> {
    fn corner(&self, face: usize, vert: usize) -> usize {
        self.faces[face] * 3 + vert
    }

    fn vertex(&self, face: usize, vert: usize) -> usize {
        self.mesh.indices[self.corner(face, vert)] as usize
    }
}

impl Geometry<LibmOps> for MikkGeometry<'_> {
    fn num_faces(&self) -> usize {
        self.faces.len()
    }

    fn num_vertices_of_face(&self, _face: usize) -> usize {
        3
    }

    fn position(&self, face: usize, vert: usize) -> [f32; 3] {
        self.mesh.positions[self.vertex(face, vert)]
    }

    fn normal(&self, face: usize, vert: usize) -> [f32; 3] {
        self.mesh.normals[self.vertex(face, vert)]
    }

    fn tex_coord(&self, face: usize, vert: usize) -> [f32; 2] {
        self.mesh.uvs[self.vertex(face, vert)]
    }

    fn set_tangent(&mut self, tangent: Option<TangentSpace>, face: usize, vert: usize) {
        // MikkTSpace's bitangent follows increasing v; glTF's v grows downward while normal
        // maps store +Y as image-up, so the sign flips.
        let corner = self.corner(face, vert);
        self.corners[corner] = tangent.map(|t| {
            let [x, y, z, w] = t.tangent_encoded();
            [x, y, z, -w]
        });
    }
}

/// A unit vector perpendicular to `normal` (Duff et al. 2017), with `w = 1`.
fn fallback_tangent(normal: [f32; 3]) -> [f32; 4] {
    let [x, y, z] = normal;
    let sign = if z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (sign + z);
    let b = x * y * a;
    [1.0 + sign * x * x * a, sign * b, -sign * x, 1.0]
}

/// Bit pattern of a position, with -0.0 folded into 0.0.
fn position_key(p: [f32; 3]) -> [u32; 3] {
    p.map(|v| if v == 0.0 { 0 } else { v.to_bits() })
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize_or(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length > 1e-20 && length.is_finite() {
        [v[0] / length, v[1] / length, v[2] / length]
    } else {
        fallback
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use ferro_core::math::{Mat4, Quat, Vec3};

    use super::fallback_tangent;
    use crate::mesh::{MeshData, MeshError};

    /// A unit quad in the XY plane facing +Z, UV origin at the top-left (glTF convention).
    pub(crate) fn quad() -> MeshData {
        MeshData {
            positions: vec![
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
            ],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            tangents: Vec::new(),
            indices: vec![0, 1, 2, 0, 2, 3],
        }
    }

    /// A unit UV sphere with a seam (vertices at u = 0 and u = 1 share their position) and
    /// exact poles. Uses `libm`, so the input is bit-identical on every platform.
    pub(crate) fn sphere(rings: u32, segments: u32) -> MeshData {
        let mut mesh = MeshData::default();
        for ring in 0..=rings {
            let v = ring as f32 / rings as f32;
            let theta = v * std::f32::consts::PI;
            let (sin_t, cos_t) = match ring {
                0 => (0.0, 1.0),
                r if r == rings => (0.0, -1.0),
                _ => (libm::sinf(theta), libm::cosf(theta)),
            };
            let ring_start = mesh.positions.len();
            for segment in 0..=segments {
                let u = segment as f32 / segments as f32;
                let p = if segment == segments {
                    mesh.positions[ring_start]
                } else {
                    let phi = u * std::f32::consts::TAU;
                    [sin_t * libm::cosf(phi), cos_t, -sin_t * libm::sinf(phi)]
                };
                mesh.positions.push(p);
                mesh.normals.push(p);
                mesh.uvs.push([u, v]);
            }
        }
        let stride = segments + 1;
        for ring in 0..rings {
            for segment in 0..segments {
                let a = ring * stride + segment;
                let b = a + stride;
                mesh.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
        mesh
    }

    fn assert_unit(v: [f32; 3]) {
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        assert!((length - 1.0).abs() < 1e-5, "{v:?} has length {length}");
    }

    #[test]
    fn quad_tangent_points_along_u_with_bitangent_up() {
        let mut mesh = quad();
        mesh.generate_tangents().expect("tangents");
        assert_eq!(mesh.vertex_count(), 4, "a flat quad needs no split");
        for tangent in &mesh.tangents {
            assert!(
                (tangent[0] - 1.0).abs() < 1e-6 && tangent[1].abs() < 1e-6,
                "{tangent:?}"
            );
            // bitangent = cross(+Z, +X) * w = +Y * w must point up the image (+Y here).
            assert_eq!(tangent[3], 1.0);
        }
        assert_eq!(mesh.validate(), Ok(()));
    }

    #[test]
    fn mirrored_uvs_flip_the_tangent_sign() {
        let mut mesh = quad();
        for uv in &mut mesh.uvs {
            uv[0] = 1.0 - uv[0];
        }
        mesh.generate_tangents().expect("tangents");
        for tangent in &mesh.tangents {
            assert!(
                (tangent[0] + 1.0).abs() < 1e-6,
                "tangent follows +u, now -X: {tangent:?}"
            );
            assert_eq!(tangent[3], -1.0);
        }
    }

    #[test]
    fn mirrored_halves_split_shared_vertices() {
        // Two quads sharing an edge; the right one has mirrored U: the shared vertices need
        // two tangents, so they are split.
        let mut mesh = MeshData {
            positions: vec![
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [2.0, 0.0, 0.0],
                [2.0, 1.0, 0.0],
            ],
            normals: vec![[0.0, 0.0, 1.0]; 6],
            uvs: vec![
                [0.0, 0.0],
                [0.0, 1.0],
                [1.0, 1.0],
                [1.0, 0.0],
                [0.0, 1.0],
                [0.0, 0.0],
            ],
            tangents: Vec::new(),
            indices: vec![0, 1, 2, 0, 2, 3, 3, 2, 4, 3, 4, 5],
        };
        mesh.generate_tangents().expect("tangents");
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.vertex_count(), 8, "vertices 2 and 3 are split");
        // Corner 6 (vertex 3) is the first to need a second tangent, then corner 7 (vertex 2).
        assert_eq!(mesh.positions[6], mesh.positions[3]);
        assert_eq!(mesh.positions[7], mesh.positions[2]);
        for &index in &mesh.indices[6..] {
            assert_eq!(
                mesh.tangents[index as usize][3], -1.0,
                "right quad is mirrored"
            );
        }
        for &index in &mesh.indices[..6] {
            assert_eq!(mesh.tangents[index as usize][3], 1.0);
        }
    }

    #[test]
    fn degenerate_triangles_inherit_their_vertex_tangent() {
        let mut mesh = quad();
        // Two zero-area triangles reusing the quad's vertices, and one on an unused vertex.
        mesh.positions.push([5.0, 5.0, 0.0]);
        mesh.normals.push([0.0, 1.0, 0.0]);
        mesh.uvs.push([0.0, 0.0]);
        mesh.indices.extend([1, 1, 2, 0, 3, 3, 4, 4, 4]);
        mesh.generate_tangents().expect("tangents");
        assert_eq!(mesh.vertex_count(), 5, "no split for degenerate corners");
        for tangent in &mesh.tangents[..4] {
            assert!(
                (tangent[0] - 1.0).abs() < 1e-6 && tangent[3] == 1.0,
                "{tangent:?}"
            );
        }
        // The isolated vertex gets a tangent perpendicular to its normal (+Y).
        assert_eq!(mesh.tangents[4][1], 0.0);
        assert_eq!(mesh.validate(), Ok(()));
    }

    #[test]
    fn sphere_tangents_are_unit_and_perpendicular() {
        let mut mesh = sphere(8, 12);
        mesh.generate_tangents().expect("tangents");
        assert_eq!(mesh.validate(), Ok(()));
        for (tangent, normal) in mesh.tangents.iter().zip(&mesh.normals) {
            assert_unit([tangent[0], tangent[1], tangent[2]]);
            let dot = tangent[0] * normal[0] + tangent[1] * normal[1] + tangent[2] * normal[2];
            assert!(dot.abs() < 1e-4, "tangent not perpendicular: {dot}");
            assert!(tangent[3] == 1.0 || tangent[3] == -1.0);
        }
        let again = {
            let mut m = sphere(8, 12);
            m.generate_tangents().expect("tangents");
            m
        };
        assert_eq!(again, mesh, "deterministic");
    }

    #[test]
    fn smooth_normals_weld_the_seam_and_point_outward() {
        let mut mesh = sphere(10, 16);
        let expected = mesh.normals.clone();
        mesh.normals.clear();
        mesh.generate_smooth_normals().expect("normals");
        for (normal, exact) in mesh.normals.iter().zip(&expected) {
            assert_unit(*normal);
            let dot: f32 = normal.iter().zip(exact).map(|(a, b)| a * b).sum();
            assert!(dot > 0.98, "{normal:?} vs {exact:?}");
        }
        // Seam vertices (u = 0 and u = 1 at the same position) get the same normal.
        assert_eq!(mesh.normals[17], mesh.normals[17 + 16]);
    }

    #[test]
    fn flat_triangle_normal_follows_the_winding() {
        let mut mesh = quad();
        mesh.normals.clear();
        mesh.generate_smooth_normals().expect("normals");
        assert_eq!(mesh.normals, vec![[0.0, 0.0, 1.0]; 4]);
        mesh.indices = vec![0, 2, 1];
        mesh.generate_smooth_normals().expect("normals");
        assert_eq!(mesh.normals[0], [0.0, 0.0, -1.0]);
        assert_eq!(mesh.normals[3], [0.0, 1.0, 0.0], "unused vertex gets +Y");
        mesh.indices = vec![0, 1, 9];
        assert!(matches!(
            mesh.generate_smooth_normals(),
            Err(MeshError::IndexOutOfRange { index: 9, .. })
        ));
    }

    #[test]
    fn fallback_tangents_are_perpendicular() {
        for normal in [
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [0.0, 1.0, 0.0],
            [0.6, 0.0, 0.8],
        ] {
            let t = fallback_tangent(normal);
            assert_unit([t[0], t[1], t[2]]);
            let dot = t[0] * normal[0] + t[1] * normal[1] + t[2] * normal[2];
            assert!(dot.abs() < 1e-6);
        }
    }

    #[test]
    fn transform_moves_positions_and_keeps_frames_consistent() {
        let mut mesh = quad();
        mesh.generate_tangents().expect("tangents");
        let rotate = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(0.0, 1.0, 0.0),
        );
        let mut moved = mesh.clone();
        moved.transform(rotate);
        assert!(
            (moved.positions[2][2] + 2.0).abs() < 1e-5,
            "{:?}",
            moved.positions[2]
        );
        assert!((moved.normals[0][0] - 1.0).abs() < 1e-5, "+Z rotates to +X");
        assert_eq!(moved.indices, mesh.indices);

        let mut mirrored = mesh.clone();
        mirrored.transform(Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)));
        assert_eq!(mirrored.indices, vec![0, 2, 1, 0, 3, 2], "winding flipped");
        assert_eq!(mirrored.tangents[0], [-1.0, 0.0, 0.0, -1.0]);
        assert_eq!(mirrored.normals[0], [0.0, 0.0, 1.0]);
    }
}
