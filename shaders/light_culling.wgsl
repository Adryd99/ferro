// Light culling pass (ADR-0100, ADR-0153): one invocation per cluster tests the view-space
// bounding sphere of every visible local light, in index order, against the cluster's box and
// writes the count and the indices into the cluster's record; then the view-space boxes of the
// frame's decals, from the newest, into the cluster's decal record. No atomics: the order of
// the lights and decals in a cluster never changes between runs.
#include "common.wgsl"
#include "clusters.wgsl"

// A decal's box in view space (Rust: `GpuDecalBounds`).
struct DecalBounds {
    // xyz: center; w: 1.
    center: vec4<f32>,
    // xyz: half axes of the box; w: 0.
    half_x: vec4<f32>,
    half_y: vec4<f32>,
    half_z: vec4<f32>,
}

// xyz: center of a light's bounding sphere in view space; w: radius (Rust: `FrameLights`).
@group(1) @binding(0) var<storage, read> light_bounds: array<vec4<f32>>;
@group(1) @binding(1) var<storage, read_write> cluster_lights: array<u32>;
// The decals of the frame in drawing order (Rust: `FrameDecals`) and their cluster records.
@group(1) @binding(2) var<storage, read> decal_bounds: array<DecalBounds>;
@group(1) @binding(3) var<storage, read_write> cluster_decals: array<u32>;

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

// Whether the axis `axis` (any length) separates the cluster box of half size `half` from the
// decal box whose center is `offset` away from the cluster's.
fn separates(axis: vec3<f32>, offset: vec3<f32>, half: vec3<f32>, decal: DecalBounds) -> bool {
    let reach = abs(dot(decal.half_x.xyz, axis)) + abs(dot(decal.half_y.xyz, axis))
        + abs(dot(decal.half_z.xyz, axis)) + dot(half, abs(axis));
    return abs(dot(offset, axis)) > reach;
}

// Whether the decal box may overlap the cluster box `low`..`high`: no face axis of either box
// separates them (the edge axes are skipped, so a few boxes near a corner pass: conservative).
fn decal_overlaps(decal: DecalBounds, low: vec3<f32>, high: vec3<f32>) -> bool {
    let half = (high - low) * 0.5;
    let offset = decal.center.xyz - (low + high) * 0.5;
    return !(separates(vec3<f32>(1.0, 0.0, 0.0), offset, half, decal)
        || separates(vec3<f32>(0.0, 1.0, 0.0), offset, half, decal)
        || separates(vec3<f32>(0.0, 0.0, 1.0), offset, half, decal)
        || separates(decal.half_x.xyz, offset, half, decal)
        || separates(decal.half_y.xyz, offset, half, decal)
        || separates(decal.half_z.xyz, offset, half, decal));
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

    // Decals from the newest: a full cluster keeps the most recent ones (ADR-0153).
    let decal_base = cluster * DECAL_CLUSTER_STRIDE;
    let decals = frame.decals.x;
    var decal_count = 0u;
    for (var k = 0u; k < decals; k++) {
        let i = decals - 1u - k;
        if decal_overlaps(decal_bounds[i], bounds[0], bounds[1]) {
            decal_count += 1u;
            cluster_decals[decal_base + decal_count] = i;
            if decal_count == MAX_DECALS_PER_CLUSTER {
                break;
            }
        }
    }
    cluster_decals[decal_base] = decal_count;
}
