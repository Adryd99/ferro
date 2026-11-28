// Cube map and equirectangular directions (ADR-0102), shared by the environment bake and the
// forward passes. No bindings: included with `#include "cubemap.wgsl"`.
#include "constants.wgsl"

// Direction through the point `st` in [-1, 1]² of cube face `face` (0..5: +X, -X, +Y, -Y, +Z,
// -Z; t grows down the face), as WebGPU and Vulkan lay out cube maps. Not normalized.
fn cube_direction_st(face: u32, st: vec2<f32>) -> vec3<f32> {
    let s = st.x;
    let t = st.y;
    switch face {
        case 0u: {
            return vec3<f32>(1.0, -t, -s);
        }
        case 1u: {
            return vec3<f32>(-1.0, -t, s);
        }
        case 2u: {
            return vec3<f32>(s, 1.0, t);
        }
        case 3u: {
            return vec3<f32>(s, -1.0, -t);
        }
        case 4u: {
            return vec3<f32>(s, -t, 1.0);
        }
        default: {
            return vec3<f32>(-s, -t, -1.0);
        }
    }
}

// Unit direction through texture coordinate `uv` in [0, 1]² of cube face `face`.
fn cube_direction(face: u32, uv: vec2<f32>) -> vec3<f32> {
    return normalize(cube_direction_st(face, uv * 2.0 - vec2<f32>(1.0)));
}

// Relative solid angle of the cube texel centered at `st`: 1 / (1 + s² + t²)^(3/2).
fn texel_solid_angle(st: vec2<f32>) -> f32 {
    let r2 = 1.0 + dot(st, st);
    return 1.0 / (r2 * sqrt(r2));
}

// Equirectangular coordinates of the unit direction `d` (ADR-0102): u = 0.5 looks along -Z and
// grows towards +X, v = 0 is the zenith.
fn equirect_uv(d: vec3<f32>) -> vec2<f32> {
    let u = 0.5 + atan2(d.x, -d.z) / (2.0 * PI);
    let v = acos(clamp(d.y, -1.0, 1.0)) / PI;
    return vec2<f32>(fract(u), v);
}
