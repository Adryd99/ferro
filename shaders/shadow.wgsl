// Shadow pass (ADR-0029): the casters of one cascade into its layer of the shadow map, depth
// only. `vs_shadow` draws every opaque model; `vs_shadow_foliage` with `fs_shadow_foliage`
// applies the alpha test of `Foliage`.
#include "common.wgsl"
#include "mesh.wgsl"
#include "material.wgsl"

// The cascade a render pass draws (Rust: `ShadowPassUniform`).
struct ShadowPass {
    // x: cascade index; yzw: unused.
    cascade: vec4<u32>,
}

@group(2) @binding(0) var<uniform> shadow_pass: ShadowPass;

fn shadow_position(vertex: VertexInput, instance: InstanceInput) -> vec4<f32> {
    let world = instance_model(instance) * vec4<f32>(vertex.position, 1.0);
    return frame.shadow_view_proj[min(shadow_pass.cascade.x, MAX_CASCADES - 1u)] * world;
}

@vertex
fn vs_shadow(vertex: VertexInput, instance: InstanceInput) -> @builtin(position) vec4<f32> {
    return shadow_position(vertex, instance);
}

struct FoliageShadowOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_shadow_foliage(vertex: VertexInput, instance: InstanceInput) -> FoliageShadowOutput {
    var out: FoliageShadowOutput;
    out.clip_position = shadow_position(vertex, instance);
    out.uv = vertex.uv * material.uv_normal.xy;
    return out;
}

@fragment
fn fs_shadow_foliage(in: FoliageShadowOutput) {
    if material_alpha(in.uv) < material.surface.z {
        discard;
    }
}
