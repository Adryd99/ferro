// Declarations shared by Ferro's shaders, included with `#include "common.wgsl"` (ADR-0022).
// Every struct here has a Rust mirror; a unit test compares their sizes (ADR-0021).

const PI: f32 = 3.14159265358979;

// Debug views (Rust: `ferro_render::DebugView`, same values).
const DEBUG_VIEW_FINAL: u32 = 0u;
const DEBUG_VIEW_ALBEDO: u32 = 1u;
const DEBUG_VIEW_NORMALS: u32 = 2u;
const DEBUG_VIEW_ROUGHNESS: u32 = 3u;
const DEBUG_VIEW_METALLIC: u32 = 4u;
const DEBUG_VIEW_LIGHTING: u32 = 5u;

// Per-frame data, bound at group 0 by every pass (Rust: `FrameUniform`).
struct Frame {
    // World to clip space. Reverse-Z: the near plane is at depth 1, the far plane at depth 0.
    view_proj: mat4x4<f32>,
    // Clip to world space.
    inv_view_proj: mat4x4<f32>,
    // Camera position in world space; w = 1.
    camera_position: vec4<f32>,
    // xyz: unit vector from the surface towards the sun; w: sun intensity.
    sun_direction: vec4<f32>,
    // rgb: linear sun color (irradiance = rgb * intensity, ADR-0025); a: unused.
    sun_color: vec4<f32>,
    // rgb: uniform ambient radiance (linear color times intensity); a: unused.
    ambient: vec4<f32>,
    // Procedural sky (ADR-0024): linear radiance straight up, at the horizon and below it, each
    // multiplied by the sky intensity; a: unused.
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    sky_ground: vec4<f32>,
    // Width and height of the target in pixels, then their reciprocals.
    viewport: vec4<f32>,
    // x: exposure as a linear multiplier (2^exposure_ev); yzw: reserved.
    post: vec4<f32>,
    // x: debug view (DEBUG_VIEW_*); y: tonemapper (TONEMAPPER_* in tonemap.wgsl); zw: reserved.
    options: vec4<u32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

// sRGB transfer function: encoded value (0..1) to linear.
fn srgb_to_linear(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, encoded <= vec3<f32>(0.04045));
}

// Color to write into an sRGB output so that the stored 8-bit value equals `raw`: debug views
// put raw values (normals, roughness) into the PNG, not gamma-encoded ones (ADR-0021).
fn raw_output(raw: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(srgb_to_linear(clamp(raw, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
