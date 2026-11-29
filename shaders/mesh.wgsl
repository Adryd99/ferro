// Vertex and instance inputs of the passes that draw meshes (forward, prepass, shadow,
// wireframe), included with `#include "mesh.wgsl"`.

// Interleaved mesh vertex (Rust: `Vertex`, 12 floats).
struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent; w: bitangent sign (bitangent = cross(normal, tangent) * w).
    @location(3) tangent: vec4<f32>,
}

// Floats per vertex in a mesh's vertex buffer (Rust: `VERTEX_FLOATS`).
const VERTEX_FLOATS: u32 = 12u;

// Per-instance data (Rust: `InstanceRaw`).
struct InstanceInput {
    // Columns of the local-to-world matrix.
    @location(4) model_0: vec4<f32>,
    @location(5) model_1: vec4<f32>,
    @location(6) model_2: vec4<f32>,
    @location(7) model_3: vec4<f32>,
    // Columns of the normal matrix (a positive multiple of the inverse transpose of the upper
    // 3x3); normal_0.w is the sign of the model determinant (-1 for mirrored instances).
    @location(8) normal_0: vec4<f32>,
    @location(9) normal_1: vec4<f32>,
    @location(10) normal_2: vec4<f32>,
    // rgb: highlight color; w: tint amount, or the outline width in pixels in outline draws
    // (ADR-0101).
    @location(11) highlight: vec4<f32>,
}

fn instance_model(instance: InstanceInput) -> mat4x4<f32> {
    return mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
}

fn instance_normal_matrix(instance: InstanceInput) -> mat3x3<f32> {
    return mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);
}
