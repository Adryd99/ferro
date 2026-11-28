// Post pass: exposure and tonemapping of the resolved HDR image into the sRGB output
// (ADR-0024). Surface and diagnostic debug views skip the curve and store their values as they
// are; the overdraw view maps its count to the count ramp.
#include "common.wgsl"
#include "fullscreen.wgsl"

// Tonemappers (Rust: `ferro_render::Tonemapper`, same values).
const TONEMAPPER_NONE: u32 = 0u;
const TONEMAPPER_AGX: u32 = 1u;
const TONEMAPPER_ACES_FITTED: u32 = 2u;

// The resolved HDR image, read texel by texel (same size as the output).
@group(1) @binding(0) var hdr_texture: texture_2d<f32>;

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

@fragment
fn fs_tonemap(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let hdr = textureLoad(hdr_texture, vec2<i32>(in.position.xy), 0).rgb;
    switch frame.options.x {
        case DEBUG_VIEW_FINAL, DEBUG_VIEW_LIGHTING: {
            let exposed = max(hdr, vec3<f32>(0.0)) * frame.post.x;
            return vec4<f32>(tonemap(exposed, frame.options.y), 1.0);
        }
        case DEBUG_VIEW_ALBEDO: {
            // A color: stored sRGB-encoded like the final image.
            return vec4<f32>(clamp(hdr, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
        }
        case DEBUG_VIEW_OVERDRAW: {
            // The red channel counts the fragments of the pixel (ADR-0101).
            return raw_output(count_ramp(hdr.r));
        }
        default: {
            return raw_output(hdr);
        }
    }
}
