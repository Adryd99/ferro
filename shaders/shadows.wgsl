// Sun shadows (ADR-0029): cascade selection with the normal offset and a 3x3 tent of
// bilinear comparison taps over the cascaded shadow map. Included by lighting.wgsl.
#include "common.wgsl"

// One layer per cascade, reverse-Z depth: larger values are closer to the sun.
@group(2) @binding(0) var shadow_map: texture_depth_2d_array;
// Linear filtering, `GreaterEqual`: 1 where the receiver is at least as close to the sun as
// the occluder stored in the map.
@group(2) @binding(1) var shadow_sampler: sampler_comparison;

// Where a world position falls in a cascade.
struct ShadowLookup {
    // Cascade index, MAX_CASCADES when no cascade holds the position.
    cascade: u32,
    // xy: UV in the cascade's map; z: depth.
    coords: vec3<f32>,
}

// Map UV (y down) and depth of `world` in cascade `c`.
fn cascade_coords(c: u32, world: vec3<f32>) -> vec3<f32> {
    let clip = frame.shadow_view_proj[c] * vec4<f32>(world, 1.0);
    return vec3<f32>(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5, clip.z);
}

// The finest cascade whose map holds `world`, moved along the geometric `normal` by the normal
// bias of that cascade, with room for the PCF kernel.
fn shadow_lookup(world: vec3<f32>, normal: vec3<f32>) -> ShadowLookup {
    var lookup: ShadowLookup;
    lookup.cascade = MAX_CASCADES;
    lookup.coords = vec3<f32>(0.0);
    let count = min(frame.options.z, MAX_CASCADES);
    let margin = (frame.shadow_params.y + 1.5) * frame.shadow_params.z;
    for (var c = 0u; c < count; c++) {
        let offset = normal * (frame.shadow_params.x * frame.shadow_texel[c]);
        let coords = cascade_coords(c, world + offset);
        let inside = all(coords.xy >= vec2<f32>(margin)) && all(coords.xy <= vec2<f32>(1.0 - margin))
            && coords.z >= 0.0 && coords.z <= 1.0;
        if inside {
            lookup.cascade = c;
            lookup.coords = coords;
            break;
        }
    }
    return lookup;
}

// Visibility of the sun at `world` (1 lit, 0 in shadow) seen at view distance `view_depth`:
// 3x3 taps `softness` texels apart with tent weights 1-2-1, each a 2x2 bilinear comparison,
// fading to lit over the last 10% of the shadow distance.
fn sun_visibility(world: vec3<f32>, normal: vec3<f32>, view_depth: f32) -> f32 {
    let lookup = shadow_lookup(world, normal);
    if lookup.cascade >= MAX_CASCADES {
        return 1.0;
    }
    let c = lookup.cascade;
    let reference = lookup.coords.z + frame.shadow_bias[c];
    let step = frame.shadow_params.y * frame.shadow_params.z;
    var sum = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let weight = f32((2 - abs(x)) * (2 - abs(y)));
            let uv = lookup.coords.xy + vec2<f32>(f32(x), f32(y)) * step;
            sum += weight * textureSampleCompareLevel(shadow_map, shadow_sampler, uv, c, reference);
        }
    }
    let distance = frame.shadow_params.w;
    let fade = smoothstep(0.9 * distance, distance, view_depth);
    return mix(sum / 16.0, 1.0, fade);
}

// Shadow cascades debug view (ADR-0029): 0 red, 1 green, 2 blue, 3 yellow, none gray,
// darker where the sun is shadowed.
fn cascade_debug(world: vec3<f32>, normal: vec3<f32>, view_depth: f32) -> vec3<f32> {
    var colors = array<vec3<f32>, 5>(
        vec3<f32>(1.0, 0.2, 0.2),
        vec3<f32>(0.2, 1.0, 0.2),
        vec3<f32>(0.25, 0.4, 1.0),
        vec3<f32>(1.0, 0.9, 0.2),
        vec3<f32>(0.5, 0.5, 0.5),
    );
    let cascade = shadow_lookup(world, normal).cascade;
    let visibility = sun_visibility(world, normal, view_depth);
    return colors[min(cascade, MAX_CASCADES)] * (0.35 + 0.65 * visibility);
}
