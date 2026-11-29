// Declarations shared by Ferro's shaders, included with `#include "common.wgsl"` (ADR-0022).
// Every struct here has a Rust mirror; a unit test compares their layouts (ADR-0021).
#include "constants.wgsl"

// Debug views (Rust: `ferro_render::DebugView`, same values).
const DEBUG_VIEW_FINAL: u32 = 0u;
const DEBUG_VIEW_ALBEDO: u32 = 1u;
const DEBUG_VIEW_NORMALS: u32 = 2u;
const DEBUG_VIEW_ROUGHNESS: u32 = 3u;
const DEBUG_VIEW_METALLIC: u32 = 4u;
const DEBUG_VIEW_LIGHTING: u32 = 5u;
const DEBUG_VIEW_SHADOW_CASCADES: u32 = 6u;
const DEBUG_VIEW_LIGHT_CLUSTERS: u32 = 7u;
const DEBUG_VIEW_OVERDRAW: u32 = 8u;
const DEBUG_VIEW_WIREFRAME: u32 = 9u;
const DEBUG_VIEW_AO: u32 = 10u;
const DEBUG_VIEW_PROBES: u32 = 11u;

// Most sun shadow cascades (Rust: `MAX_CASCADES`, ADR-0029).
const MAX_CASCADES: u32 = 4u;

// Per-frame data, bound at group 0 by every pass (Rust: `FrameUniform`).
struct Frame {
    // World to clip space. Reverse-Z: the near plane is at depth 1, the far plane at depth 0.
    view_proj: mat4x4<f32>,
    // Clip to world space.
    inv_view_proj: mat4x4<f32>,
    // World to view space (the camera looks along -Z).
    view: mat4x4<f32>,
    // World to the clip space of each sun shadow cascade: orthographic, reverse-Z (ADR-0029).
    shadow_view_proj: array<mat4x4<f32>, 4>,
    // Camera position in world space; w = 1.
    camera_position: vec4<f32>,
    // xyz: unit vector from the surface towards the sun; w: sun intensity.
    sun_direction: vec4<f32>,
    // rgb: linear sun color (irradiance = rgb * intensity, ADR-0025); a: unused.
    sun_color: vec4<f32>,
    // The environment (ADR-0102): x radiance multiplier (1 for the procedural sky); y, z cosine
    // and sine of its rotation about +Y; w highest mip of the prefiltered specular cube.
    environment: vec4<f32>,
    // x: multiplier of all indirect light (environment and probes); yzw: unused.
    indirect: vec4<f32>,
    // Procedural sky (ADR-0024): linear radiance straight up, at the horizon and below it, each
    // multiplied by the sky intensity; a: unused.
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    sky_ground: vec4<f32>,
    // Width and height of the target in pixels, then their reciprocals.
    viewport: vec4<f32>,
    // x: exposure as a linear multiplier (2^exposure_ev); y: LUT strength; z: vignette;
    // w: sharpening (ADR-0104).
    post: vec4<f32>,
    // Bloom (ADR-0104): x intensity divided by the levels of the chain; y threshold; z width of
    // the soft knee (threshold * knee); w: unused.
    bloom: vec4<f32>,
    // SSAO (ADR-0103): x radius in meters; y exponent; z, w near and far planes of the camera.
    ssao: vec4<f32>,
    // Size of one shadow-map texel in meters, per cascade.
    shadow_texel: vec4<f32>,
    // Receiver depth bias of each cascade, in its depth units.
    shadow_bias: vec4<f32>,
    // x: normal bias in texels; y: PCF radius in texels; z: one texel in UV units; w: shadow
    // distance in meters (shadows fade out over its last 10%).
    shadow_params: vec4<f32>,
    // rgb: color of the sunlight left in full shadow; a: shadow intensity (ADR-0029).
    shadow_style: vec4<f32>,
    // Light clusters (ADR-0100): the slice of view distance d is floor(log2(d) * x + y);
    // z, w: the projection's x and y scales (P[0][0], P[1][1]).
    clusters: vec4<f32>,
    // x: debug view (DEBUG_VIEW_*); y: tonemapper (TONEMAPPER_* in tonemap.wgsl); z: shadow
    // cascades (0 = no shadows); w: local lights sent to the GPU.
    options: vec4<u32>,
    // x: 1 when the background is an HDR environment map; y: 1 with a light probe grid; z: 1
    // when the SSAO texture holds occlusion; w: levels of the bloom chain (0 = no bloom).
    features: vec4<u32>,
    // x: decals of the frame (ADR-0153), in drawing order; yzw: unused.
    decals: vec4<u32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

// sRGB transfer function: encoded value (0..1) to linear.
fn srgb_to_linear(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, encoded <= vec3<f32>(0.04045));
}

// Inverse sRGB transfer function: linear value (0..1) to encoded.
fn linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let c = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(high, low, c <= vec3<f32>(0.0031308));
}

// Color to write into an sRGB output so that the stored 8-bit value equals `raw`: debug views
// put raw values (normals, roughness) into the PNG, not gamma-encoded ones (ADR-0021).
fn raw_output(raw: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(srgb_to_linear(clamp(raw, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}

// The direction of the environment map seen along the world direction `d`: the map is rotated
// about +Y by the environment's angle, counterclockwise seen from above (ADR-0102).
fn environment_direction(d: vec3<f32>) -> vec3<f32> {
    let c = frame.environment.y;
    let s = frame.environment.z;
    return vec3<f32>(c * d.x - s * d.z, d.y, s * d.x + c * d.z);
}

// Ramp of the counting debug views (light clusters, overdraw; ADR-0100, ADR-0101): 0 black,
// 1 blue, 2 green, 3 yellow, 4 orange, 5 and more red, linear in between.
fn count_ramp(count: f32) -> vec3<f32> {
    var colors = array<vec3<f32>, 6>(
        vec3<f32>(0.0, 0.0, 0.0),
        vec3<f32>(0.0, 0.25, 1.0),
        vec3<f32>(0.0, 0.85, 0.2),
        vec3<f32>(1.0, 0.9, 0.0),
        vec3<f32>(1.0, 0.5, 0.0),
        vec3<f32>(1.0, 0.0, 0.0),
    );
    let x = clamp(count, 0.0, 5.0);
    let low = u32(floor(x));
    let high = min(low + 1u, 5u);
    return mix(colors[low], colors[high], x - f32(low));
}
