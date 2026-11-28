//! Mesh upload: interleaved vertices, generated tangents and GPU buffers (ADR-0021).

use bytemuck::{Pod, Zeroable};
use ferro_assets::{MeshData, MeshError};
use ferro_core::math::{Vec2, Vec3};
use thiserror::Error;
use wgpu::util::DeviceExt;

use crate::culling::Sphere;

/// Floats per interleaved vertex (WGSL `VERTEX_FLOATS`): the wireframe view reads vertex
/// buffers as storage.
pub(crate) const VERTEX_FLOATS: u32 = 12;
const _: () = assert!(size_of::<Vertex>() == VERTEX_FLOATS as usize * 4);

/// Interleaved vertex as stored on the GPU (48 bytes; WGSL `VertexInput`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    tangent: [f32; 4],
}

impl Vertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
    ];

    /// Vertex buffer layout of slot 0.
    pub(crate) fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// Why a [`MeshData`] cannot be uploaded.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum MeshUploadError {
    /// Attribute lengths or indices are inconsistent.
    #[error(transparent)]
    Invalid(#[from] MeshError),
    /// The mesh has no triangles.
    #[error("the mesh has no triangles")]
    Empty,
    /// An attribute holds NaN or infinity.
    #[error("{attribute}[{index}] is not finite")]
    NonFinite {
        /// `positions`, `normals` or `uvs`.
        attribute: &'static str,
        /// Vertex index.
        index: usize,
    },
    /// A normal has zero length, so shading is undefined.
    #[error("normals[{index}] has zero length; expected a unit vector")]
    ZeroNormal {
        /// Vertex index.
        index: usize,
    },
    /// The buffers exceed the device limits.
    #[error("{bytes} bytes of {buffer} data exceed the device limit of {max} bytes")]
    TooLarge {
        /// `vertex` or `index`.
        buffer: &'static str,
        /// Size of the data.
        bytes: u64,
        /// Largest buffer the device accepts.
        max: u64,
    },
}

/// A mesh on the GPU.
#[derive(Debug)]
pub(crate) struct GpuMesh {
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub triangle_count: u32,
    /// Bounding sphere in the mesh's own space (frustum culling, ADR-0101).
    pub bounds: Sphere,
    /// Group 1 of the wireframe view: the vertex and index buffers as storage.
    pub wireframe_group: wgpu::BindGroup,
}

/// Tangents for `mesh`, one per position, in the convention of ADR-0021: `xyz` is the
/// direction of increasing U, orthogonal to the normal, and the bitangent
/// `cross(normal, xyz) * w` points towards decreasing V (up in the image), as in glTF files
/// exported by Blender.
///
/// Tangents are accumulated per triangle (Lengyel's method) and orthogonalized with
/// Gram-Schmidt. A vertex whose triangles all have degenerate UVs gets an arbitrary unit
/// vector perpendicular to its normal and `w = 1`.
pub fn generate_tangents(mesh: &MeshData) -> Vec<[f32; 4]> {
    let count = mesh.positions.len();
    let mut tangents = vec![Vec3::ZERO; count];
    let mut bitangents = vec![Vec3::ZERO; count];
    if mesh.uvs.len() == count {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let corners = triangle.map(|i| i as usize);
            if corners.iter().any(|&i| i >= count) {
                continue;
            }
            let [a, b, c] = corners;
            let p = |i: usize| Vec3::from(mesh.positions[i]);
            let uv = |i: usize| Vec2::from(mesh.uvs[i]);
            let (e1, e2) = (p(b) - p(a), p(c) - p(a));
            let (d1, d2) = (uv(b) - uv(a), uv(c) - uv(a));
            let det = d1.x * d2.y - d2.x * d1.y;
            if det.abs() < 1e-12 {
                continue;
            }
            let along_u = (e1 * d2.y - e2 * d1.y) / det;
            let along_v = (e2 * d1.x - e1 * d2.x) / det;
            if !along_u.is_finite() || !along_v.is_finite() {
                continue;
            }
            for i in corners {
                tangents[i] += along_u;
                bitangents[i] += along_v;
            }
        }
    }
    (0..count)
        .map(|i| {
            let normal = mesh
                .normals
                .get(i)
                .map_or(Vec3::Y, |&n| Vec3::from(n).normalize_or(Vec3::Y));
            orthonormal_tangent(normal, tangents[i], bitangents[i])
        })
        .collect()
}

/// Unit tangent orthogonal to `normal` with the sign that makes `cross(normal, t) * w` point
/// against `along_v` (the direction of increasing V).
fn orthonormal_tangent(normal: Vec3, along_u: Vec3, along_v: Vec3) -> [f32; 4] {
    let tangent = (along_u - normal * normal.dot(along_u))
        .try_normalize()
        .unwrap_or_else(|| normal.any_orthonormal_vector());
    let w = if normal.cross(tangent).dot(-along_v) < 0.0 {
        -1.0
    } else {
        1.0
    };
    [tangent.x, tangent.y, tangent.z, w]
}

/// A provided tangent made safe to interpolate: unit length (or an arbitrary perpendicular if
/// degenerate) and `w` of exactly ±1.
fn sanitize_tangent(normal: Vec3, tangent: [f32; 4]) -> [f32; 4] {
    let w = if tangent[3] < 0.0 { -1.0 } else { 1.0 };
    let direction = Vec3::new(tangent[0], tangent[1], tangent[2]);
    let direction = direction
        .try_normalize()
        .filter(|t| t.dot(normal).abs() < 0.999)
        .unwrap_or_else(|| normal.any_orthonormal_vector());
    [direction.x, direction.y, direction.z, w]
}

/// Checks `mesh` and builds the interleaved vertex array, generating tangents if missing.
pub(crate) fn interleave(mesh: &MeshData) -> Result<Vec<Vertex>, MeshUploadError> {
    mesh.validate()?;
    if mesh.indices.is_empty() {
        return Err(MeshUploadError::Empty);
    }
    check_finite("positions", mesh.positions.iter().flatten().copied(), 3)?;
    check_finite("normals", mesh.normals.iter().flatten().copied(), 3)?;
    check_finite("uvs", mesh.uvs.iter().flatten().copied(), 2)?;
    let mut normals = Vec::with_capacity(mesh.normals.len());
    for (index, &normal) in mesh.normals.iter().enumerate() {
        let normal = Vec3::from(normal)
            .try_normalize()
            .ok_or(MeshUploadError::ZeroNormal { index })?;
        normals.push(normal);
    }
    let tangents = if mesh.tangents.is_empty() {
        generate_tangents(mesh)
    } else {
        mesh.tangents
            .iter()
            .zip(&normals)
            .map(|(&tangent, &normal)| sanitize_tangent(normal, tangent))
            .collect()
    };
    Ok((0..mesh.positions.len())
        .map(|i| Vertex {
            position: mesh.positions[i],
            normal: normals[i].to_array(),
            uv: mesh.uvs[i],
            tangent: tangents[i],
        })
        .collect())
}

fn check_finite(
    attribute: &'static str,
    values: impl Iterator<Item = f32>,
    components: usize,
) -> Result<(), MeshUploadError> {
    match values.enumerate().find(|(_, value)| !value.is_finite()) {
        Some((flat, _)) => Err(MeshUploadError::NonFinite {
            attribute,
            index: flat / components,
        }),
        None => Ok(()),
    }
}

/// Uploads `mesh` into vertex and index buffers, which the wireframe view also reads as storage
/// through `wireframe_layout` (so neither may exceed the storage binding limit).
pub(crate) fn upload(
    device: &wgpu::Device,
    wireframe_layout: &wgpu::BindGroupLayout,
    label: &str,
    mesh: &MeshData,
) -> Result<GpuMesh, MeshUploadError> {
    let vertices = interleave(mesh)?;
    let limits = device.limits();
    let max = limits
        .max_buffer_size
        .min(u64::from(limits.max_storage_buffer_binding_size));
    let vertex_bytes = bytemuck::cast_slice::<Vertex, u8>(&vertices);
    let index_bytes = bytemuck::cast_slice::<u32, u8>(&mesh.indices);
    for (buffer, bytes) in [("vertex", vertex_bytes.len()), ("index", index_bytes.len())] {
        let bytes = bytes as u64;
        if bytes > max {
            return Err(MeshUploadError::TooLarge { buffer, bytes, max });
        }
    }
    let index_count = u32::try_from(mesh.indices.len()).map_err(|_| MeshUploadError::TooLarge {
        buffer: "index",
        bytes: index_bytes.len() as u64,
        max,
    })?;
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: vertex_bytes,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: index_bytes,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::STORAGE,
    });
    let wireframe_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: wireframe_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: vertex_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: index_buffer.as_entire_binding(),
            },
        ],
    });
    let bounds = Sphere::around(&mesh.positions).ok_or(MeshUploadError::Empty)?;
    Ok(GpuMesh {
        vertex_buffer,
        index_buffer,
        index_count,
        triangle_count: index_count / 3,
        bounds,
        wireframe_group,
    })
}

#[cfg(test)]
mod tests {
    use ferro_assets::{MeshData, MeshError};
    use ferro_core::math::Vec3;

    use super::{
        MeshUploadError, VERTEX_FLOATS, Vertex, generate_tangents, interleave, sanitize_tangent,
    };

    fn quad(uvs: Vec<[f32; 2]>) -> MeshData {
        // Square in the XY plane facing +Z: top-left, bottom-left, bottom-right, top-right.
        MeshData {
            positions: vec![
                [-1.0, 1.0, 0.0],
                [-1.0, -1.0, 0.0],
                [1.0, -1.0, 0.0],
                [1.0, 1.0, 0.0],
            ],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs,
            tangents: Vec::new(),
            indices: vec![0, 1, 2, 0, 2, 3],
        }
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn vertex_is_48_bytes() {
        assert_eq!(size_of::<Vertex>(), 48);
        assert_eq!(Vertex::layout().array_stride, 48);
        assert_eq!(size_of::<Vertex>(), VERTEX_FLOATS as usize * 4);
    }

    #[test]
    fn tangents_follow_u_and_bitangents_point_up_in_the_image() {
        // glTF UVs: V grows downwards, so the top edge has v = 0.
        let mesh = quad(vec![[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]);
        for tangent in generate_tangents(&mesh) {
            assert!(close(tangent, [1.0, 0.0, 0.0, 1.0]), "{tangent:?}");
            let bitangent = Vec3::Z.cross(Vec3::X) * tangent[3];
            assert!(bitangent.abs_diff_eq(Vec3::Y, 1e-6), "bitangent is +Y (up)");
        }
    }

    #[test]
    fn mirrored_uvs_flip_the_sign() {
        // U grows to the left: the tangent points to -X and the mapping is mirrored.
        let mesh = quad(vec![[1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]);
        for tangent in generate_tangents(&mesh) {
            assert!(close(tangent, [-1.0, 0.0, 0.0, -1.0]), "{tangent:?}");
        }
    }

    #[test]
    fn degenerate_uvs_fall_back_to_a_perpendicular() {
        let mesh = quad(vec![[0.5, 0.5]; 4]);
        for tangent in generate_tangents(&mesh) {
            let t = Vec3::new(tangent[0], tangent[1], tangent[2]);
            assert!((t.length() - 1.0).abs() < 1e-5);
            assert!(t.dot(Vec3::Z).abs() < 1e-5, "perpendicular to the normal");
            assert_eq!(tangent[3], 1.0);
        }
    }

    #[test]
    fn provided_tangents_are_sanitized() {
        let n = Vec3::Z;
        assert_eq!(
            sanitize_tangent(n, [2.0, 0.0, 0.0, -0.5]),
            [1.0, 0.0, 0.0, -1.0]
        );
        let fixed = sanitize_tangent(n, [0.0, 0.0, 0.0, 1.0]);
        assert!(Vec3::new(fixed[0], fixed[1], fixed[2]).dot(n).abs() < 1e-5);
        let parallel = sanitize_tangent(n, [0.0, 0.0, 3.0, 1.0]);
        assert!(
            Vec3::new(parallel[0], parallel[1], parallel[2])
                .dot(n)
                .abs()
                < 1e-5
        );
    }

    #[test]
    fn interleave_generates_missing_tangents_and_normalizes_normals() {
        let mut mesh = quad(vec![[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]);
        mesh.normals[0] = [0.0, 0.0, 2.0];
        let vertices = interleave(&mesh).expect("valid");
        assert_eq!(vertices.len(), 4);
        assert_eq!(vertices[0].normal, [0.0, 0.0, 1.0]);
        assert_eq!(vertices[0].tangent, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(vertices[2].uv, [1.0, 1.0]);
    }

    #[test]
    fn interleave_rejects_bad_meshes() {
        let good = quad(vec![[0.0, 0.0]; 4]);

        let mut mesh = good.clone();
        mesh.indices.clear();
        assert_eq!(interleave(&mesh), Err(MeshUploadError::Empty));

        let mut mesh = good.clone();
        mesh.positions[2][1] = f32::NAN;
        assert_eq!(
            interleave(&mesh),
            Err(MeshUploadError::NonFinite {
                attribute: "positions",
                index: 2
            })
        );

        let mut mesh = good.clone();
        mesh.normals[3] = [0.0; 3];
        assert_eq!(
            interleave(&mesh),
            Err(MeshUploadError::ZeroNormal { index: 3 })
        );

        let mut mesh = good;
        mesh.indices.push(9);
        assert_eq!(
            interleave(&mesh),
            Err(MeshUploadError::Invalid(MeshError::IndexCount(7)))
        );
    }
}
