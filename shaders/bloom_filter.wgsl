// The dual filter of the bloom chain (Bjørge 2015, ADR-0104), shared by the bloom pass and the
// tonemap pass that adds its result. No bindings: included with `#include "bloom_filter.wgsl"`.

// Texture coordinates of a fullscreen pass pixel from its normalized device coordinates.
fn ndc_to_uv(ndc: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

// Downsample: the bilinear tap at `uv` weighted 4 and four diagonal taps one source texel
// away, divided by 8.
fn bloom_down(source: texture_2d<f32>, linear: sampler, uv: vec2<f32>) -> vec3<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    var sum = textureSampleLevel(source, linear, uv, 0.0).rgb * 4.0;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(-texel.x, -texel.y), 0.0).rgb;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(texel.x, -texel.y), 0.0).rgb;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(-texel.x, texel.y), 0.0).rgb;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(texel.x, texel.y), 0.0).rgb;
    return sum / 8.0;
}

// Upsample: a tent of four axial taps one source texel away (weight 1) and four diagonal taps
// half a texel away (weight 2), divided by 12.
fn bloom_up(source: texture_2d<f32>, linear: sampler, uv: vec2<f32>) -> vec3<f32> {
    let half_texel = 0.5 / vec2<f32>(textureDimensions(source));
    var sum = textureSampleLevel(source, linear, uv + vec2<f32>(-2.0 * half_texel.x, 0.0), 0.0).rgb;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(2.0 * half_texel.x, 0.0), 0.0).rgb;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(0.0, -2.0 * half_texel.y), 0.0).rgb;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(0.0, 2.0 * half_texel.y), 0.0).rgb;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(-half_texel.x, -half_texel.y), 0.0).rgb * 2.0;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(half_texel.x, -half_texel.y), 0.0).rgb * 2.0;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(-half_texel.x, half_texel.y), 0.0).rgb * 2.0;
    sum += textureSampleLevel(source, linear, uv + vec2<f32>(half_texel.x, half_texel.y), 0.0).rgb * 2.0;
    return sum / 12.0;
}
