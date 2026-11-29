// Bloom pass (ADR-0104): the dual-filter chain at half resolution. `fs_bloom_prefilter` reads
// the resolved HDR image into mip 0 with the exposure, the soft-knee threshold and Karis'
// average; `fs_bloom_down` fills the smaller mips; `fs_bloom_up` adds every mip to the one
// above it (additive blending), from the smallest up.
#include "common.wgsl"
#include "fullscreen.wgsl"
#include "bloom_filter.wgsl"

// The level read by this draw: the HDR image or another mip of the chain.
@group(1) @binding(0) var bloom_source: texture_2d<f32>;
@group(1) @binding(1) var bloom_sampler: sampler;

// Largest exposed radiance entering the chain: no infinities in `Rgba16Float`.
const MAX_BLOOM_RADIANCE: f32 = 256.0;

// Rec. 709 luminance of linear RGB.
fn bloom_luma(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The exposed, clamped radiance of the HDR image at `uv`.
fn exposed_tap(uv: vec2<f32>) -> vec3<f32> {
    let hdr = textureSampleLevel(bloom_source, bloom_sampler, uv, 0.0).rgb;
    return min(max(hdr, vec3<f32>(0.0)) * frame.post.x, vec3<f32>(MAX_BLOOM_RADIANCE));
}

// The part of `color` above the threshold, with a quadratic knee of half-width
// `frame.bloom.z` around it (soft threshold of Unity's bloom).
fn threshold(color: vec3<f32>) -> vec3<f32> {
    let brightness = max(color.r, max(color.g, color.b));
    let knee = frame.bloom.z;
    var soft = clamp(brightness - frame.bloom.y + knee, 0.0, 2.0 * knee);
    soft = soft * soft / (4.0 * knee + 1e-5);
    let contribution = max(soft, brightness - frame.bloom.y) / max(brightness, 1e-5);
    return color * contribution;
}

@fragment
fn fs_bloom_prefilter(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let uv = ndc_to_uv(in.ndc);
    let texel = 1.0 / vec2<f32>(textureDimensions(bloom_source));
    let offsets = array<vec2<f32>, 5>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(1.0, 1.0),
    );
    // Karis' average: each tap weighted by 1 / (1 + luma), so a single blazing pixel cannot
    // flood its neighborhood (fireflies).
    var sum = vec3<f32>(0.0);
    var total = 0.0;
    for (var i = 0u; i < 5u; i++) {
        let tap = exposed_tap(uv + offsets[i] * texel);
        let weight = select(1.0, 4.0, i == 0u) / (1.0 + bloom_luma(tap));
        sum += tap * weight;
        total += weight;
    }
    return vec4<f32>(threshold(sum / total), 1.0);
}

@fragment
fn fs_bloom_down(in: FullscreenOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(bloom_down(bloom_source, bloom_sampler, ndc_to_uv(in.ndc)), 1.0);
}

@fragment
fn fs_bloom_up(in: FullscreenOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(bloom_up(bloom_source, bloom_sampler, ndc_to_uv(in.ndc)), 1.0);
}
