// Fullscreen triangle of the passes that shade every pixel (sky, tonemap), included with
// `#include "fullscreen.wgsl"` (ADR-0024).

struct FullscreenOutput {
    // Invariant: the sky pass compares this depth with `Equal` against the cleared buffer.
    @builtin(position) @invariant position: vec4<f32>,
    // Normalized device coordinates of the pixel: x to the right, y up.
    @location(0) ndc: vec2<f32>,
}

// Vertices 0, 1 and 2 form one triangle covering the whole viewport, at depth 0: the far plane
// of reverse-Z, so the sky pass can test against the cleared depth buffer.
@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    let ndc = corner * 2.0 - vec2<f32>(1.0);
    var out: FullscreenOutput;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.ndc = ndc;
    return out;
}
