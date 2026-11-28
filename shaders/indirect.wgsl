// Indirect light of the forward passes (ADR-0102, ADR-0103): the environment's SH irradiance
// and prefiltered reflections with the split-sum BRDF LUT, the light probe grid and the
// screen-space ambient occlusion, all bound at group 3. Included by lighting.wgsl.
#include "common.wgsl"
#include "sh.wgsl"

// SH L2 of the environment, convolved for diffuse light (Rust: `EnvironmentShUniform`):
// evaluated at a normal it gives irradiance / pi, in the environment's own frame.
struct EnvironmentSh {
    coefficients: array<vec4<f32>, 9>,
}

// A light probe grid (Rust: `ProbeGridUniform`).
struct ProbeGridInfo {
    // xyz: position of the first probe; w: 1 when a grid is bound.
    min: vec4<f32>,
    // xyz: position of the last probe; w: distance over which the probes fade out outside.
    max: vec4<f32>,
    // xyz: probes per meter along each axis, 0 on axes with a single probe.
    inv_spacing: vec4<f32>,
    // xyz: probes per axis.
    counts: vec4<u32>,
}

// Half-resolution SSAO: r occlusion, g view distance in meters (0 where there is no geometry).
@group(3) @binding(0) var ao_texture: texture_2d<f32>;
// GGX-prefiltered reflections: mip m holds perceptual roughness m / (mips - 1).
@group(3) @binding(1) var specular_cube: texture_cube<f32>;
// Split-sum DFG: r scale A and g bias B of F0, over (n.v, roughness).
@group(3) @binding(2) var brdf_lut: texture_2d<f32>;
// Linear filtering, clamped.
@group(3) @binding(3) var indirect_sampler: sampler;
@group(3) @binding(4) var<uniform> environment_sh: EnvironmentSh;
@group(3) @binding(5) var<uniform> probe_grid: ProbeGridInfo;
// Nine convolved coefficients per probe, x fastest, then y, then z.
@group(3) @binding(6) var<storage, read> probe_coefficients: array<vec4<f32>>;

// Side of the BRDF LUT (Rust: `BRDF_LUT_SIZE`).
const BRDF_LUT_SIZE: u32 = 64u;

// Diffuse light of the environment at the unit normal `n` (irradiance / pi), scaled by its
// intensity.
fn environment_irradiance(n: vec3<f32>) -> vec3<f32> {
    let value = sh_evaluate(environment_sh.coefficients, environment_direction(n));
    return max(value, vec3<f32>(0.0)) * frame.environment.x;
}

// Prefiltered radiance of the environment reflected along the unit `r` for perceptual
// `roughness`.
fn environment_specular(r: vec3<f32>, roughness: f32) -> vec3<f32> {
    let lod = roughness * frame.environment.w;
    let value = textureSampleLevel(specular_cube, indirect_sampler, environment_direction(r), lod);
    return value.rgb * frame.environment.x;
}

// Scale and bias of F0 in the split-sum approximation, from the LUT (texel centers).
fn environment_dfg(n_dot_v: f32, roughness: f32) -> vec2<f32> {
    let size = f32(BRDF_LUT_SIZE);
    let uv = vec2<f32>(n_dot_v, roughness) * ((size - 1.0) / size) + vec2<f32>(0.5 / size);
    return textureSampleLevel(brdf_lut, indirect_sampler, uv, 0.0).rg;
}

// Diffuse light of the probe grid at `position` for the unit normal `n` (irradiance / pi) in
// rgb, and in a how much it replaces the environment's: 1 inside the grid, fading to 0 within
// the fade distance outside it.
fn probe_irradiance(position: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    if frame.features.y == 0u {
        return vec4<f32>(0.0);
    }
    let counts = vec3<i32>(probe_grid.counts.xyz);
    let bounded = select(vec3<f32>(0.0), vec3<f32>(1.0), counts > vec3<i32>(1));
    let below = probe_grid.min.xyz - position;
    let above = position - probe_grid.max.xyz;
    let outside = max(max(below, above), vec3<f32>(0.0)) * bounded;
    let weight = saturate(1.0 - length(outside) / probe_grid.max.w);
    if weight <= 0.0 {
        return vec4<f32>(0.0);
    }
    let last = vec3<f32>(counts - vec3<i32>(1));
    let local = clamp((position - probe_grid.min.xyz) * probe_grid.inv_spacing.xyz, vec3<f32>(0.0), last);
    let base = min(vec3<i32>(floor(local)), max(counts - vec3<i32>(2), vec3<i32>(0)));
    let f = local - vec3<f32>(base);
    var blended: array<vec4<f32>, 9>;
    for (var corner = 0u; corner < 8u; corner++) {
        let offset = vec3<i32>(i32(corner & 1u), i32((corner >> 1u) & 1u), i32((corner >> 2u) & 1u));
        let cell = min(base + offset, counts - vec3<i32>(1));
        let axis_weights = select(vec3<f32>(1.0) - f, f, offset == vec3<i32>(1));
        let w = axis_weights.x * axis_weights.y * axis_weights.z;
        let probe = u32((cell.z * counts.y + cell.y) * counts.x + cell.x);
        for (var k = 0u; k < 9u; k++) {
            blended[k] += w * probe_coefficients[probe * 9u + k];
        }
    }
    return vec4<f32>(max(sh_evaluate(blended, n), vec3<f32>(0.0)), weight);
}

// Diffuse indirect light at `position` for the unit normal `n` (irradiance / pi): the probes
// where they are, the environment elsewhere, times the indirect intensity.
fn indirect_irradiance(position: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let probes = probe_irradiance(position, n);
    let diffuse = mix(environment_irradiance(n), probes.rgb, probes.a);
    return diffuse * frame.indirect.x;
}

// Screen-space occlusion of a fragment at framebuffer position `pixel` and view distance
// `view_depth` (ADR-0103): the four nearest half-resolution texels, weighted bilinearly and by
// how close their distance is to the fragment's; 1 when none matches.
fn screen_occlusion(pixel: vec2<f32>, view_depth: f32) -> f32 {
    if frame.features.z == 0u {
        return 1.0;
    }
    let size = vec2<i32>(textureDimensions(ao_texture));
    let p = pixel * 0.5 - vec2<f32>(0.5);
    let base = vec2<i32>(floor(p));
    let f = p - floor(p);
    var sum = 0.0;
    var total = 0.0;
    for (var corner = 0u; corner < 4u; corner++) {
        let offset = vec2<i32>(i32(corner & 1u), i32(corner >> 1u));
        let texel = clamp(base + offset, vec2<i32>(0), size - vec2<i32>(1));
        let sample = textureLoad(ao_texture, texel, 0).rg;
        let axis_weights = select(vec2<f32>(1.0) - f, f, offset == vec2<i32>(1));
        let similarity = saturate(1.0 - abs(sample.g - view_depth) / (0.1 * view_depth));
        let w = axis_weights.x * axis_weights.y * similarity;
        sum += w * sample.r;
        total += w;
    }
    if total < 1e-4 {
        return 1.0;
    }
    return sum / total;
}
