// Forward pass for opaque meshes: one vertex stage and one fragment entry per material model.
// It writes linear HDR radiance, or the raw value of a debug view, into the multisampled
// target; the tonemap pass turns it into the output image (ADR-0024). Shading: ADR-0025.
#include "common.wgsl"
#include "lighting.wgsl"

// Material models (Rust: `ferro_render::MaterialModel`, same values).
const MATERIAL_MODEL_STANDARD_PBR: u32 = 0u;
const MATERIAL_MODEL_UNLIT: u32 = 1u;

// Rec. 709 luminance of linear RGB.
const LUMINANCE: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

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
    // Style parameters (design §6, ADR-0025): x rim, y wrap, z specular clamp, w saturation.
    style: vec4<f32>,
    // x: material model (MATERIAL_MODEL_*); y: 1 if a normal map is bound; zw: unused.
    flags: vec4<u32>,
}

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
    // Linear albedo: texture times tint, style saturation applied.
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

// Style saturation (ADR-0025): 1 keeps the color, 0 gives its luminance; never negative.
fn adjust_saturation(color: vec3<f32>, saturation: f32) -> vec3<f32> {
    let gray = vec3<f32>(dot(color, LUMINANCE));
    return max(mix(gray, color, saturation), vec3<f32>(0.0));
}

fn sample_surface(in: VertexOutput) -> Surface {
    // All samples happen here, in uniform control flow.
    let albedo = textureSample(albedo_texture, material_sampler, in.uv);
    let encoded_normal = textureSample(normal_texture, material_sampler, in.uv).xy;
    let orm = textureSample(orm_texture, material_sampler, in.uv).rgb;

    var surface: Surface;
    surface.albedo = adjust_saturation(albedo.rgb * material.albedo_tint.rgb, material.style.w);
    surface.normal = shading_normal(in, encoded_normal);
    surface.occlusion = orm.r;
    surface.roughness = clamp(orm.g * material.surface.x, 0.0, 1.0);
    surface.metallic = clamp(orm.b * material.surface.y, 0.0, 1.0);
    surface.emissive = material.emissive.rgb;
    return surface;
}

// Value of a surface debug view (design §6). The tonemap pass stores albedo as a color and
// normals, roughness and metallic as raw values (ADR-0021, ADR-0024).
fn debug_value(view: u32, surface: Surface) -> vec3<f32> {
    switch view {
        case DEBUG_VIEW_ALBEDO: {
            return surface.albedo;
        }
        case DEBUG_VIEW_NORMALS: {
            return surface.normal * 0.5 + vec3<f32>(0.5);
        }
        case DEBUG_VIEW_ROUGHNESS: {
            return vec3<f32>(surface.roughness);
        }
        case DEBUG_VIEW_METALLIC: {
            return vec3<f32>(surface.metallic);
        }
        default: {
            // Unknown view: magenta, impossible to miss.
            return vec3<f32>(1.0, 0.0, 1.0);
        }
    }
}

// Stylized PBR: the sun and the ambient light, plus emission.
@fragment
fn fs_standard(in: VertexOutput) -> @location(0) vec4<f32> {
    let surface = sample_surface(in);
    let view = frame.options.x;
    var input: ShadingInput;
    input.albedo = surface.albedo;
    input.normal = surface.normal;
    input.view = normalize(frame.camera_position.xyz - in.world_position);
    input.occlusion = surface.occlusion;
    input.roughness = surface.roughness;
    input.metallic = surface.metallic;
    input.style = material.style;
    if view == DEBUG_VIEW_FINAL {
        return vec4<f32>(shade_standard(input) + surface.emissive, 1.0);
    }
    if view == DEBUG_VIEW_LIGHTING {
        // Light only: the same shading on a white albedo, without emission.
        input.albedo = vec3<f32>(1.0);
        return vec4<f32>(shade_standard(input), 1.0);
    }
    return vec4<f32>(debug_value(view, surface), 1.0);
}

// Unlit shading: albedo plus emission, no lights.
@fragment
fn fs_unlit(in: VertexOutput) -> @location(0) vec4<f32> {
    let surface = sample_surface(in);
    let view = frame.options.x;
    if view == DEBUG_VIEW_FINAL {
        return vec4<f32>(surface.albedo + surface.emissive, 1.0);
    }
    if view == DEBUG_VIEW_LIGHTING {
        // Unlit surfaces receive no light: white, like a white albedo shown as is.
        return vec4<f32>(1.0, 1.0, 1.0, 1.0);
    }
    return vec4<f32>(debug_value(view, surface), 1.0);
}
