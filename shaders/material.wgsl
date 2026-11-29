// The material of a mesh draw, bound at group 1 (ADR-0020, ADR-0101), included with
// `#include "material.wgsl"` by the forward and shadow passes.

// Material models (Rust: `ferro_render::MaterialModel`, same values).
const MATERIAL_MODEL_STANDARD_PBR: u32 = 0u;
const MATERIAL_MODEL_UNLIT: u32 = 1u;
const MATERIAL_MODEL_FOLIAGE: u32 = 2u;
const MATERIAL_MODEL_TRANSPARENT: u32 = 3u;
const MATERIAL_MODEL_EMISSIVE: u32 = 4u;

// Rec. 709 luminance of linear RGB.
const LUMINANCE: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// Per-material data (Rust: `MaterialUniform`).
struct Material {
    // rgb: linear albedo tint; a: opacity (multiplies the albedo alpha).
    albedo_tint: vec4<f32>,
    // rgb: linear emitted radiance (`Emissive`: multiplier of the albedo); a: unused.
    emissive: vec4<f32>,
    // xy: UV scale; z: normal map strength; w: unused.
    uv_normal: vec4<f32>,
    // x: roughness scale; y: metallic scale; z: alpha cutoff (`Foliage`); w: unused.
    surface: vec4<f32>,
    // Style parameters (design §6, ADR-0025): x rim, y wrap, z specular clamp, w saturation.
    style: vec4<f32>,
    // x: material model (MATERIAL_MODEL_*); y: 1 if a normal map is bound; z: 1 if the opaque
    // pass applies decals to it (ADR-0153); w: unused.
    flags: vec4<u32>,
}

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var albedo_texture: texture_2d<f32>;
@group(1) @binding(2) var normal_texture: texture_2d<f32>;
@group(1) @binding(3) var orm_texture: texture_2d<f32>;
@group(1) @binding(4) var material_sampler: sampler;

// Alpha of the material at `uv`: albedo alpha times opacity. Call in uniform control flow.
fn material_alpha(uv: vec2<f32>) -> f32 {
    return textureSample(albedo_texture, material_sampler, uv).a * material.albedo_tint.a;
}

// Whether a fragment of alpha `alpha` survives the alpha test of `Foliage` (ADR-0101).
fn passes_alpha_test(alpha: f32) -> bool {
    return material.flags.x != MATERIAL_MODEL_FOLIAGE || alpha >= material.surface.z;
}

// Style saturation (ADR-0025): 1 keeps the color, 0 gives its luminance; never negative.
fn adjust_saturation(color: vec3<f32>, saturation: f32) -> vec3<f32> {
    let gray = vec3<f32>(dot(color, LUMINANCE));
    return max(mix(gray, color, saturation), vec3<f32>(0.0));
}
