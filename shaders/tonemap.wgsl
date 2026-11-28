// Post pass (ADR-0024, ADR-0104): the resolved HDR image into the sRGB output. The final view
// runs the whole chain: exposure, + bloom, tonemapper, sharpening, 3D LUT, vignette. The
// lighting and probes views get exposure and curve only; surface and diagnostic views store
// their values as they are, and the overdraw view maps its count to the count ramp.
#include "common.wgsl"
#include "fullscreen.wgsl"
#include "bloom_filter.wgsl"

// Tonemappers (Rust: `ferro_render::Tonemapper`, same values).
const TONEMAPPER_NONE: u32 = 0u;
const TONEMAPPER_AGX: u32 = 1u;
const TONEMAPPER_ACES_FITTED: u32 = 2u;

// The resolved HDR image, read texel by texel (same size as the output).
@group(1) @binding(0) var hdr_texture: texture_2d<f32>;
// Mip 0 of the bloom chain (half resolution).
@group(1) @binding(1) var bloom_texture: texture_2d<f32>;
@group(1) @binding(2) var post_sampler: sampler;

// A color grading LUT (Rust: `LutUniform`).
struct LutInfo {
    // rgb: input color of the first entry; a: entries per edge.
    domain_min: vec4<f32>,
    // rgb: 1 / (input of the last entry - input of the first); a: unused.
    domain_scale: vec4<f32>,
}

@group(2) @binding(0) var lut_texture: texture_3d<f32>;
@group(2) @binding(1) var lut_sampler: sampler;
@group(2) @binding(2) var<uniform> lut: LutInfo;

// AgX base contrast by Troy Sobotka in the "minimal AgX" form: inset matrix, log2 encoding over
// [-12.47, +4.03] EV, polynomial fit of the sigmoid, outset matrix, then the 2.2 power back to
// linear for the sRGB output. Matrices are listed column by column.
fn agx(color: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    let encoded = clamp(log2(max(inset * color, vec3<f32>(1e-10))), vec3<f32>(min_ev), vec3<f32>(max_ev));
    let x = (encoded - min_ev) / (max_ev - min_ev);
    let x2 = x * x;
    let x4 = x2 * x2;
    let curve = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2
        + 0.1191 * x - 0.00232;
    return pow(max(outset * curve, vec3<f32>(0.0)), vec3<f32>(2.2));
}

// ACES fitted by Stephen Hill (BakingLab, MIT license): sRGB to AP1 with the RRT saturation, a
// rational fit of RRT and ODT, back to sRGB. The original matrices are listed row by row, so
// `vector * matrix` applies them.
fn aces_fitted(color: vec3<f32>) -> vec3<f32> {
    let to_aces = mat3x3<f32>(
        vec3<f32>(0.59719, 0.35458, 0.04823),
        vec3<f32>(0.07600, 0.90834, 0.01566),
        vec3<f32>(0.02840, 0.13383, 0.83777),
    );
    let from_aces = mat3x3<f32>(
        vec3<f32>(1.60475, -0.53108, -0.07367),
        vec3<f32>(-0.10208, 1.10813, -0.00605),
        vec3<f32>(-0.00327, -0.07276, 1.07602),
    );
    let v = color * to_aces;
    let a = v * (v + 0.0245786) - 0.000090537;
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    return clamp((a / b) * from_aces, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Display-referred linear color of the exposed HDR `color`.
fn tonemap(color: vec3<f32>, tonemapper: u32) -> vec3<f32> {
    switch tonemapper {
        case TONEMAPPER_AGX: {
            return agx(color);
        }
        case TONEMAPPER_ACES_FITTED: {
            return aces_fitted(color);
        }
        case TONEMAPPER_NONE, default: {
            return clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
        }
    }
}

// Exposed HDR radiance of the texel at `pixel`, clamped to the image.
fn exposed(pixel: vec2<i32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(hdr_texture));
    let texel = clamp(pixel, vec2<i32>(0), size - vec2<i32>(1));
    return max(textureLoad(hdr_texture, texel, 0).rgb, vec3<f32>(0.0)) * frame.post.x;
}

// The bloom light at `uv` (the chain's last upsample), times its intensity per level.
fn bloom_light(uv: vec2<f32>) -> vec3<f32> {
    if frame.features.w == 0u {
        return vec3<f32>(0.0);
    }
    return bloom_up(bloom_texture, post_sampler, uv) * frame.bloom.x;
}

// Contrast-adaptive sharpening (AMD FidelityFX CAS, simplified; ADR-0104) of the tonemapped
// `center` from its four neighbors, tonemapped with the center's bloom.
fn sharpen(pixel: vec2<i32>, center: vec3<f32>, bloom: vec3<f32>) -> vec3<f32> {
    let tonemapper = frame.options.y;
    let up = tonemap(exposed(pixel + vec2<i32>(0, -1)) + bloom, tonemapper);
    let down = tonemap(exposed(pixel + vec2<i32>(0, 1)) + bloom, tonemapper);
    let left = tonemap(exposed(pixel + vec2<i32>(-1, 0)) + bloom, tonemapper);
    let right = tonemap(exposed(pixel + vec2<i32>(1, 0)) + bloom, tonemapper);
    let low = min(center, min(min(up, down), min(left, right)));
    let high = max(center, max(max(up, down), max(left, right)));
    let amplitude = sqrt(saturate(min(low, vec3<f32>(1.0) - high) / max(high, vec3<f32>(1e-5))));
    let weight = amplitude * (-1.0 / mix(8.0, 5.0, frame.post.w));
    let sharpened = (center + (up + down + left + right) * weight) / (vec3<f32>(1.0) + 4.0 * weight);
    return saturate(sharpened);
}

// The LUT applied to the display color `color` (ADR-0104): on sRGB-encoded values, like the
// `.cube` files of grading tools, mixed with the original by the LUT strength.
fn grade(color: vec3<f32>) -> vec3<f32> {
    let strength = frame.post.y;
    if strength <= 0.0 {
        return color;
    }
    let encoded = linear_to_srgb(color);
    let size = lut.domain_min.a;
    let input = saturate((encoded - lut.domain_min.rgb) * lut.domain_scale.rgb);
    let uvw = input * ((size - 1.0) / size) + vec3<f32>(0.5 / size);
    let graded = textureSampleLevel(lut_texture, lut_sampler, uvw, 0.0).rgb;
    return srgb_to_linear(saturate(mix(encoded, graded, strength)));
}

// Darkening of the corners (ADR-0104): none in the central quarter of the half-diagonal, up to
// `frame.post.z` in the corners.
fn vignette(color: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let aspect = frame.viewport.x * frame.viewport.w;
    let offset = (uv - vec2<f32>(0.5)) * vec2<f32>(aspect, 1.0);
    let r = length(offset) / length(vec2<f32>(aspect, 1.0) * 0.5);
    return color * (1.0 - frame.post.z * smoothstep(0.25, 1.0, r));
}

@fragment
fn fs_tonemap(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let uv = in.position.xy * frame.viewport.zw;
    switch frame.options.x {
        case DEBUG_VIEW_FINAL: {
            let bloom = bloom_light(uv);
            var color = tonemap(exposed(pixel) + bloom, frame.options.y);
            if frame.post.w > 0.0 {
                color = sharpen(pixel, color, bloom);
            }
            color = grade(color);
            return vec4<f32>(vignette(color, uv), 1.0);
        }
        case DEBUG_VIEW_LIGHTING, DEBUG_VIEW_PROBES: {
            return vec4<f32>(tonemap(exposed(pixel), frame.options.y), 1.0);
        }
        case DEBUG_VIEW_ALBEDO: {
            // A color: stored sRGB-encoded like the final image.
            let hdr = textureLoad(hdr_texture, pixel, 0).rgb;
            return vec4<f32>(clamp(hdr, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
        }
        case DEBUG_VIEW_OVERDRAW: {
            // The red channel counts the fragments of the pixel (ADR-0101).
            return raw_output(count_ramp(textureLoad(hdr_texture, pixel, 0).r));
        }
        default: {
            return raw_output(textureLoad(hdr_texture, pixel, 0).rgb);
        }
    }
}
