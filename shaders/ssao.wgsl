// SSAO pass (ADR-0103): simplified GTAO at half resolution from the depth prepass, then a
// separable bilateral blur. Every target is `Rg16Float`: r occlusion (1 = open), g distance
// from the camera along its view axis (0 where there is no geometry).
#include "common.wgsl"
#include "fullscreen.wgsl"

// The depth prepass at full resolution (ADR-0028): reverse-Z depth and world-space normals.
@group(1) @binding(0) var prepass_depth: texture_depth_2d;
@group(1) @binding(1) var prepass_normals: texture_2d<f32>;
// The occlusion being blurred.
@group(1) @binding(2) var ao_input: texture_2d<f32>;

// Directions around the view vector and steps on each side of a direction.
const SLICES: u32 = 2u;
const STEPS: u32 = 6u;
// Longest search on screen, in full-resolution pixels.
const MAX_RADIUS_PIXELS: f32 = 64.0;
// Fraction of the radius over which a sample's horizon fades to the lowest one (XeGTAO).
const FALLOFF_RANGE: f32 = 0.615;
// Relative difference of view distance at which a blur tap stops counting.
const DEPTH_TOLERANCE: f32 = 0.1;

// Distance from the camera along its view axis of reverse-Z depth `depth`.
fn view_distance(depth: f32) -> f32 {
    let near = frame.ssao.z;
    let far = frame.ssao.w;
    return near * far / (depth * (far - near) + near);
}

// View-space position of the full-resolution texel `texel` (its center).
fn view_position(texel: vec2<i32>) -> vec3<f32> {
    let d = view_distance(textureLoad(prepass_depth, texel, 0));
    let uv = (vec2<f32>(texel) + vec2<f32>(0.5)) * frame.viewport.zw;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    return vec3<f32>(ndc.x * d / frame.clusters.z, ndc.y * d / frame.clusters.w, -d);
}

// Interleaved gradient noise (Jimenez 2014): a function of the pixel only, so the result is
// the same every frame.
fn gradient_noise(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_gtao(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let full = vec2<i32>(frame.viewport.xy);
    let center = min(vec2<i32>(in.position.xy) * 2, full - vec2<i32>(1));
    let depth = textureLoad(prepass_depth, center, 0);
    if depth <= 0.0 {
        return vec4<f32>(1.0, 0.0, 0.0, 1.0);
    }
    let p = view_position(center);
    let distance = -p.z;
    let world_normal = textureLoad(prepass_normals, center, 0).xyz;
    let n = normalize((frame.view * vec4<f32>(world_normal, 0.0)).xyz);
    let v = normalize(-p);
    let radius = frame.ssao.x;
    let radius_pixels = min(radius * frame.clusters.w * frame.viewport.y * 0.5 / distance, MAX_RADIUS_PIXELS);
    if radius_pixels < 1.0 {
        return vec4<f32>(1.0, distance, 0.0, 1.0);
    }
    let falloff_mul = -1.0 / (FALLOFF_RANGE * radius);
    let falloff_add = (1.0 - FALLOFF_RANGE) / FALLOFF_RANGE + 1.0;
    let rotation = gradient_noise(in.position.xy);
    let jitter = gradient_noise(in.position.xy + vec2<f32>(37.0, 17.0));
    let origin = vec2<f32>(center) + vec2<f32>(0.5);

    var visibility = 0.0;
    for (var slice = 0u; slice < SLICES; slice++) {
        let phi = (f32(slice) + rotation) * PI / f32(SLICES);
        // On screen (y down) and in view space (y up).
        let omega = vec2<f32>(cos(phi), -sin(phi));
        let direction = vec3<f32>(cos(phi), sin(phi), 0.0);
        let ortho = direction - dot(direction, v) * v;
        let axis = normalize(cross(ortho, v));
        let projected = n - axis * dot(n, axis);
        let projected_length = length(projected);
        let sign_n = select(-1.0, 1.0, dot(ortho, projected) >= 0.0);
        let cos_n = saturate(dot(projected, v) / max(projected_length, 1e-5));
        let angle_n = sign_n * acos(cos_n);
        // Horizon cosines along +omega (side 0) and -omega (side 1), from the lowest ones.
        let low0 = cos(angle_n + 0.5 * PI);
        let low1 = cos(angle_n - 0.5 * PI);
        var horizon0 = low0;
        var horizon1 = low1;
        for (var step = 0u; step < STEPS; step++) {
            let t = (f32(step) + jitter) / f32(STEPS);
            let offset = omega * (t * t * radius_pixels + 1.0);
            let texel0 = clamp(vec2<i32>(origin + offset), vec2<i32>(0), full - vec2<i32>(1));
            let texel1 = clamp(vec2<i32>(origin - offset), vec2<i32>(0), full - vec2<i32>(1));
            let delta0 = view_position(texel0) - p;
            let delta1 = view_position(texel1) - p;
            let length0 = max(length(delta0), 1e-5);
            let length1 = max(length(delta1), 1e-5);
            let weight0 = saturate(length0 * falloff_mul + falloff_add);
            let weight1 = saturate(length1 * falloff_mul + falloff_add);
            horizon0 = max(horizon0, mix(low0, dot(delta0, v) / length0, weight0));
            horizon1 = max(horizon1, mix(low1, dot(delta1, v) / length1, weight1));
        }
        // Horizon angles from the view vector, clamped to the hemisphere of the normal.
        let h0 = angle_n + max(-acos(clamp(horizon1, -1.0, 1.0)) - angle_n, -0.5 * PI);
        let h1 = angle_n + min(acos(clamp(horizon0, -1.0, 1.0)) - angle_n, 0.5 * PI);
        let sin_n = sin(angle_n);
        let arc0 = (cos_n + 2.0 * h0 * sin_n - cos(2.0 * h0 - angle_n)) * 0.25;
        let arc1 = (cos_n + 2.0 * h1 * sin_n - cos(2.0 * h1 - angle_n)) * 0.25;
        visibility += projected_length * (arc0 + arc1);
    }
    let occlusion = pow(saturate(visibility / f32(SLICES)), frame.ssao.y);
    return vec4<f32>(occlusion, distance, 0.0, 1.0);
}

// One pass of the bilateral blur along `direction`: 7 taps with Gaussian weights, each
// counting less the more its view distance differs from the center's.
fn blur(pixel: vec2<i32>, direction: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(ao_input));
    let center = textureLoad(ao_input, pixel, 0).rg;
    if center.g <= 0.0 {
        return vec4<f32>(1.0, 0.0, 0.0, 1.0);
    }
    let gauss = array<f32, 4>(1.0, 0.8825, 0.6065, 0.3247);
    var sum = center.r;
    var total = 1.0;
    for (var i = 1; i <= 3; i++) {
        for (var side = -1; side <= 1; side += 2) {
            let texel = clamp(pixel + direction * (i * side), vec2<i32>(0), size - vec2<i32>(1));
            let tap = textureLoad(ao_input, texel, 0).rg;
            let similarity = saturate(1.0 - abs(tap.g - center.g) / (DEPTH_TOLERANCE * center.g));
            let weight = gauss[i] * similarity * select(0.0, 1.0, tap.g > 0.0);
            sum += tap.r * weight;
            total += weight;
        }
    }
    return vec4<f32>(sum / total, center.g, 0.0, 1.0);
}

@fragment
fn fs_ssao_blur_x(in: FullscreenOutput) -> @location(0) vec4<f32> {
    return blur(vec2<i32>(in.position.xy), vec2<i32>(1, 0));
}

@fragment
fn fs_ssao_blur_y(in: FullscreenOutput) -> @location(0) vec4<f32> {
    return blur(vec2<i32>(in.position.xy), vec2<i32>(0, 1));
}
