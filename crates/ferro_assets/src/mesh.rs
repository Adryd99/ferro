//! CPU-side triangle meshes in engine conventions.

use thiserror::Error;

/// Indexed triangle mesh in engine conventions: meters, +Y up, right-handed coordinates,
/// counter-clockwise front faces, UV origin at the top-left corner (as in glTF).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshData {
    /// Vertex positions in meters.
    pub positions: Vec<[f32; 3]>,
    /// Unit vertex normals, one per position.
    pub normals: Vec<[f32; 3]>,
    /// First texture-coordinate set, one per position.
    pub uvs: Vec<[f32; 2]>,
    /// Tangents (xyz) with bitangent sign in w, one per position; empty if not computed.
    pub tangents: Vec<[f32; 4]>,
    /// Triangle list: three indices per triangle into the vertex arrays.
    pub indices: Vec<u32>,
}

/// A [`MeshData`] that breaks its invariants.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MeshError {
    /// A per-vertex array does not have one entry per position.
    #[error("attribute `{attribute}` has {found} entries, expected {expected} (one per position)")]
    AttributeLength {
        /// Name of the attribute (`normals`, `uvs`, `tangents`).
        attribute: &'static str,
        /// Number of positions.
        expected: usize,
        /// Number of entries found.
        found: usize,
    },
    /// The index count is not a multiple of three.
    #[error("index count {0} is not a multiple of 3 (triangle list expected)")]
    IndexCount(usize),
    /// An index points past the last vertex.
    #[error("index {index} at position {at} is out of range ({vertices} vertices)")]
    IndexOutOfRange {
        /// Offending index value.
        index: u32,
        /// Position of the index in `indices`.
        at: usize,
        /// Number of vertices.
        vertices: usize,
    },
}

impl MeshData {
    /// Number of vertices.
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Checks attribute lengths and index ranges.
    pub fn validate(&self) -> Result<(), MeshError> {
        let expected = self.positions.len();
        let attributes = [
            ("normals", self.normals.len(), false),
            ("uvs", self.uvs.len(), false),
            ("tangents", self.tangents.len(), true),
        ];
        for (attribute, found, optional) in attributes {
            if found != expected && !(optional && found == 0) {
                return Err(MeshError::AttributeLength {
                    attribute,
                    expected,
                    found,
                });
            }
        }
        if !self.indices.len().is_multiple_of(3) {
            return Err(MeshError::IndexCount(self.indices.len()));
        }
        if let Some((at, &index)) = self
            .indices
            .iter()
            .enumerate()
            .find(|&(_, &i)| i as usize >= expected)
        {
            return Err(MeshError::IndexOutOfRange {
                index,
                at,
                vertices: expected,
            });
        }
        Ok(())
    }

    /// Axis-aligned bounds `(min, max)` of the positions, or `None` for an empty mesh.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let first = *self.positions.first()?;
        Some(
            self.positions
                .iter()
                .fold((first, first), |(mut lo, mut hi), p| {
                    for axis in 0..3 {
                        lo[axis] = lo[axis].min(p[axis]);
                        hi[axis] = hi[axis].max(p[axis]);
                    }
                    (lo, hi)
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{MeshData, MeshError};

    fn triangle() -> MeshData {
        MeshData {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, -1.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            tangents: Vec::new(),
            indices: vec![0, 1, 2],
        }
    }

    #[test]
    fn valid_triangle_passes_and_reports_counts_and_bounds() {
        let mesh = triangle();
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.vertex_count(), 3);
        assert_eq!(mesh.triangle_count(), 1);
        assert_eq!(mesh.bounds(), Some(([0.0, 0.0, -1.0], [1.0, 2.0, 0.0])));
        assert_eq!(MeshData::default().bounds(), None);
    }

    #[test]
    fn invalid_meshes_are_rejected_with_the_reason() {
        let mut mesh = triangle();
        mesh.uvs.pop();
        assert_eq!(
            mesh.validate(),
            Err(MeshError::AttributeLength {
                attribute: "uvs",
                expected: 3,
                found: 2
            })
        );

        let mut mesh = triangle();
        mesh.tangents = vec![[1.0, 0.0, 0.0, 1.0]];
        assert!(matches!(
            mesh.validate(),
            Err(MeshError::AttributeLength {
                attribute: "tangents",
                ..
            })
        ));

        let mut mesh = triangle();
        mesh.indices.push(0);
        assert_eq!(mesh.validate(), Err(MeshError::IndexCount(4)));

        let mut mesh = triangle();
        mesh.indices[2] = 7;
        assert_eq!(
            mesh.validate(),
            Err(MeshError::IndexOutOfRange {
                index: 7,
                at: 2,
                vertices: 3
            })
        );
    }
}
