// Wireframe debug view (ADR-0101): triangle edges from barycentric coordinates, on every
// adapter. The vertex stage reads the mesh from storage buffers (non-indexed draw of the index
// count), so each corner of a triangle knows which one it is.
#include "common.wgsl"
#include "mesh.wgsl"

// The mesh being drawn: VERTEX_FLOATS floats per vertex (position, normal, uv, tangent) and
// the triangle list's indices.
@group(1) @binding(0) var<storage, read> vertices: array<f32>;
@group(1) @binding(1) var<storage, read> indices: array<u32>;

struct WireframeOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) barycentric: vec3<f32>,
    @location(1) normal: vec3<f32>,
}

@vertex
fn vs_wireframe(@builtin(vertex_index) corner_index: u32, instance: InstanceInput) -> WireframeOutput {
    let base = indices[corner_index] * VERTEX_FLOATS;
    let position = vec3<f32>(vertices[base], vertices[base + 1u], vertices[base + 2u]);
    let normal = vec3<f32>(vertices[base + 3u], vertices[base + 4u], vertices[base + 5u]);
    let corner = corner_index % 3u;
    var out: WireframeOutput;
    out.clip_position = frame.view_proj * instance_model(instance) * vec4<f32>(position, 1.0);
    out.barycentric = vec3<f32>(f32(corner == 0u), f32(corner == 1u), f32(corner == 2u));
    out.normal = instance_normal_matrix(instance) * normal;
    return out;
}

// White edges about 1.5 pixels wide, antialiased, over a gray fill lightly shaded by the
// normal; written as raw values.
@fragment
fn fs_wireframe(in: WireframeOutput) -> @location(0) vec4<f32> {
    let width = fwidth(in.barycentric);
    let edge = smoothstep(vec3<f32>(0.0), width * 1.5, in.barycentric);
    let line = 1.0 - min(min(edge.x, edge.y), edge.z);
    let n = normalize(in.normal);
    let fill = 0.18 + 0.12 * (n.y * 0.5 + 0.5);
    return vec4<f32>(mix(vec3<f32>(fill), vec3<f32>(1.0), line), 1.0);
}
