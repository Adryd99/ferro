// Forward pass for opaque meshes: one vertex stage and one fragment entry per shading path.
// M3 stage 1 has only `fs_unlit`, used by every material model; M4 adds `fs_standard`
// (Cook-Torrance GGX with the style parameters).
#include "common.wgsl"

// Material models (Rust: `ferro_render::MaterialModel`, same values).
const MATERIAL_MODEL_STANDARD_PBR: u32 = 0u;
const MATERIAL_MODEL_UNLIT: u32 = 1u;

// Per-material data, bound at group 1 (Rust: `MaterialUniform`).
struct Material {
    // rgb: linear albedo tint; a: 1.
    albedo_tint: vec4<f32>,
    // rgb: linear emitted radiance; a: unused.
    emissive: vec4<f32>,
    // xy: UV scale; z: normal map strength; w: unused.
    uv_normal: vec4<f32>,
    // x: roughness scale; y: metallic scale; zw: unused.
    surface: vec4<f32>,
    // Style parameters (design §6): x rim, y wrap, z specular clamp, w saturation.
    style: vec4<f32>,
    // x: material model (MATERIAL_MODEL_*); y: 1 if a normal map is bound; zw: unused.
    flags: vec4<u32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var albedo_texture: texture_2d<f32>;
@group(1) @binding(2) var normal_texture: texture_2d<f32>;
@group(1) @binding(3) var orm_texture: texture_2d<f32>;
@group(1) @binding(4) var material_sampler: sampler;

// Interleaved mesh vertex (Rust: `Vertex`).
struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent; w: bitangent sign (bitangent = cross(normal, tangent) * w).
    @location(3) tangent: vec4<f32>,
}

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
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world_tangent: vec4<f32>,
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
    let normal_matrix = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);
    let world = model * vec4<f32>(vertex.position, 1.0);
    let tangent = (model * vec4<f32>(vertex.tangent.xyz, 0.0)).xyz;

    var out: VertexOutput;
    out.clip_position = frame.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = normal_matrix * vertex.normal;
    out.uv = vertex.uv * material.uv_normal.xy;
    out.world_tangent = vec4<f32>(tangent, vertex.tangent.w * instance.normal_0.w);
    return out;
}

// Material inputs at one fragment, after texturing.
struct Surface {
    // Linear albedo (texture times tint).
    albedo: vec3<f32>,
    // Unit world-space shading normal (normal map applied).
    normal: vec3<f32>,
    occlusion: f32,
    roughness: f32,
    metallic: f32,
    // Linear emitted radiance.
    emissive: vec3<f32>,
}

// World-space shading normal: the vertex normal perturbed by the normal map, if one is bound.
// Only X and Y of the map are used; Z is reconstructed, so BC5 maps work too (ADR-0021).
fn shading_normal(in: VertexOutput, encoded: vec2<f32>) -> vec3<f32> {
    let n = normalize(in.world_normal);
    if material.flags.y == 0u {
        return n;
    }
    let t = normalize(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz));
    let b = cross(n, t) * in.world_tangent.w;
    let xy = encoded * 2.0 - 1.0;
    let z = sqrt(max(1.0 - dot(xy, xy), 0.0));
    let tangent_normal = vec3<f32>(xy * material.uv_normal.z, z);
    return normalize(t * tangent_normal.x + b * tangent_normal.y + n * tangent_normal.z);
}

fn sample_surface(in: VertexOutput) -> Surface {
    // All samples happen here, in uniform control flow.
    let albedo = textureSample(albedo_texture, material_sampler, in.uv);
    let encoded_normal = textureSample(normal_texture, material_sampler, in.uv).xy;
    let orm = textureSample(orm_texture, material_sampler, in.uv).rgb;

    var surface: Surface;
    surface.albedo = albedo.rgb * material.albedo_tint.rgb;
    surface.normal = shading_normal(in, encoded_normal);
    surface.occlusion = orm.r;
    surface.roughness = clamp(orm.g * material.surface.x, 0.0, 1.0);
    surface.metallic = clamp(orm.b * material.surface.y, 0.0, 1.0);
    surface.emissive = material.emissive.rgb;
    return surface;
}

// Output of a debug view (design §6). Albedo is a color and goes through the sRGB encoding
// like the final image; normals, roughness and metallic are stored as raw values.
fn debug_view_output(view: u32, surface: Surface) -> vec4<f32> {
    switch view {
        case DEBUG_VIEW_ALBEDO: {
            return vec4<f32>(surface.albedo, 1.0);
        }
        case DEBUG_VIEW_NORMALS: {
            return raw_output(surface.normal * 0.5 + vec3<f32>(0.5));
        }
        case DEBUG_VIEW_ROUGHNESS: {
            return raw_output(vec3<f32>(surface.roughness));
        }
        case DEBUG_VIEW_METALLIC: {
            return raw_output(vec3<f32>(surface.metallic));
        }
        default: {
            // Unknown view: magenta, impossible to miss.
            return vec4<f32>(1.0, 0.0, 1.0, 1.0);
        }
    }
}

// Unlit shading: albedo plus emission, no lights.
@fragment
fn fs_unlit(in: VertexOutput) -> @location(0) vec4<f32> {
    let surface = sample_surface(in);
    if frame.options.x != DEBUG_VIEW_FINAL {
        return debug_view_output(frame.options.x, surface);
    }
    return vec4<f32>(surface.albedo + surface.emissive, 1.0);
}
