// Light culling pass (ADR-0100): one invocation per cluster tests the view-space bounding
// sphere of every visible local light, in index order, against the cluster's box and writes
// the count and the indices into the cluster's record. No atomics: the order of the lights in
// a cluster never changes between runs.
#include "common.wgsl"
#include "clusters.wgsl"

// xyz: center of a light's bounding sphere in view space; w: radius (Rust: `FrameLights`).
@group(1) @binding(0) var<storage, read> light_bounds: array<vec4<f32>>;
@group(1) @binding(1) var<storage, read_write> cluster_lights: array<u32>;

// View-space box of the cluster at tile (x, y) and slice z: the tile's corner rays, in NDC
// with y up, between the slice's distances (x = ndc.x * d / P[0][0], y = ndc.y * d / P[1][1]).
fn cluster_box_min_max(id: vec3<u32>) -> array<vec3<f32>, 2> {
    let tiles = vec2<f32>(f32(CLUSTER_X), f32(CLUSTER_Y));
    let corner_a = vec2<f32>(f32(id.x) / tiles.x * 2.0 - 1.0, 1.0 - f32(id.y + 1u) / tiles.y * 2.0);
    let corner_b = vec2<f32>(f32(id.x + 1u) / tiles.x * 2.0 - 1.0, 1.0 - f32(id.y) / tiles.y * 2.0);
    let per_meter = vec2<f32>(1.0 / frame.clusters.z, 1.0 / frame.clusters.w);
    let near = slice_start(id.z);
    let far = slice_start(id.z + 1u);
    let a = corner_a * per_meter;
    let b = corner_b * per_meter;
    let low = min(min(a * near, a * far), min(b * near, b * far));
    let high = max(max(a * near, a * far), max(b * near, b * far));
    return array<vec3<f32>, 2>(vec3<f32>(low, -far), vec3<f32>(high, -near));
}

@compute @workgroup_size(16, 9, 1)
fn cull_lights(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= CLUSTER_X || id.y >= CLUSTER_Y || id.z >= CLUSTER_Z {
        return;
    }
    let cluster = (id.z * CLUSTER_Y + id.y) * CLUSTER_X + id.x;
    let bounds = cluster_box_min_max(id);
    let base = cluster * CLUSTER_STRIDE;
    var count = 0u;
    for (var i = 0u; i < frame.options.w; i++) {
        let sphere = light_bounds[i];
        let closest = clamp(sphere.xyz, bounds[0], bounds[1]);
        let delta = closest - sphere.xyz;
        if dot(delta, delta) <= sphere.w * sphere.w {
            cluster_lights[base + 1u + count] = i;
            count += 1u;
            if count == MAX_LIGHTS_PER_CLUSTER {
                break;
            }
        }
    }
    cluster_lights[base] = count;
}
