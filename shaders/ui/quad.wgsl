// ferro_ui quads: instanced rectangles in pixel coordinates, solid or textured (ADR-0080).
//
// Colors arrive sRGB-encoded with straight alpha and are blended in linear light. On a non-sRGB
// target the result is re-encoded here (`encode_srgb`), so the stored values are sRGB either way.

struct Globals {
    // Target size in pixels.
    screen_size: vec2<f32>,
    // 1 when the target format is not sRGB: the shader writes encoded values itself.
    encode_srgb: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct QuadIn {
    @builtin(vertex_index) vertex: u32,
    // x0, y0, x1, y1 in pixels; edges are whole pixels, so coverage is exact.
    @location(0) rect: vec4<f32>,
    // u0, v0, u1, v1.
    @location(1) uv: vec4<f32>,
    // sRGB-encoded RGBA, straight alpha.
    @location(2) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Linear RGB, straight alpha.
    @location(1) color: vec4<f32>,
};

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn linear_to_srgb(l: f32) -> f32 {
    let c = clamp(l, 0.0, 1.0);
    if c <= 0.0031308 {
        return c * 12.92;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

@vertex
fn vs_main(input: QuadIn) -> VsOut {
    // Triangle strip: 0 = top-left, 1 = top-right, 2 = bottom-left, 3 = bottom-right.
    let corner = vec2<f32>(f32(input.vertex & 1u), f32((input.vertex >> 1u) & 1u));
    let pixel = mix(input.rect.xy, input.rect.zw, corner);
    let ndc = vec2<f32>(
        pixel.x / globals.screen_size.x * 2.0 - 1.0,
        1.0 - pixel.y / globals.screen_size.y * 2.0,
    );
    var out: VsOut;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = mix(input.uv.xy, input.uv.zw, corner);
    out.color = vec4<f32>(
        srgb_to_linear(input.color.r),
        srgb_to_linear(input.color.g),
        srgb_to_linear(input.color.b),
        input.color.a,
    );
    return out;
}

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    let color = input.color * textureSample(image, image_sampler, input.uv);
    if globals.encode_srgb != 0u {
        return vec4<f32>(
            linear_to_srgb(color.r),
            linear_to_srgb(color.g),
            linear_to_srgb(color.b),
            color.a,
        );
    }
    return color;
}
