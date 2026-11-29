// Light clusters of the Forward+ shading (ADR-0100): the grid, the GPU light and the cluster
// of a fragment. Shared by the culling compute shader and the forward pass, which also find the
// decals of a cluster with it (ADR-0153).
#include "common.wgsl"

// Grid of 16 x 9 screen tiles and 24 exponential depth slices (Rust: `CLUSTER_*`).
const CLUSTER_X: u32 = 16u;
const CLUSTER_Y: u32 = 9u;
const CLUSTER_Z: u32 = 24u;
// Words of a cluster's record: the number of lights, then up to 127 light indices.
const CLUSTER_STRIDE: u32 = 128u;
const MAX_LIGHTS_PER_CLUSTER: u32 = 127u;
// Words of a cluster's decal record: the number of decals, then up to 63 decal indices from
// the newest (Rust: `DECAL_CLUSTER_STRIDE`).
const DECAL_CLUSTER_STRIDE: u32 = 64u;
const MAX_DECALS_PER_CLUSTER: u32 = 63u;

// A local light (Rust: `GpuLight`). Point lights are spots whose cone covers every direction.
struct Light {
    // xyz: world position; w: range in meters.
    position_range: vec4<f32>,
    // rgb: color times intensity (irradiance at 1 m); w: 1 / (cos inner - cos outer).
    color_scale: vec4<f32>,
    // xyz: unit direction of the cone; w: cosine of the outer angle (-2 for point lights).
    direction_cos: vec4<f32>,
}

// Depth slice of view distance `d` (meters along the view axis).
fn cluster_slice(d: f32) -> u32 {
    let slice = floor(log2(max(d, 1e-6)) * frame.clusters.x + frame.clusters.y);
    return u32(clamp(slice, 0.0, f32(CLUSTER_Z - 1u)));
}

// View distance where slice `k` starts (slice 0 at the near plane, slice 24 at the far one).
fn slice_start(k: u32) -> f32 {
    return exp2((f32(k) - frame.clusters.y) / frame.clusters.x);
}

// Index of the cluster of a fragment at framebuffer position `pixel` (y down) and view
// distance `d`.
fn cluster_index(pixel: vec2<f32>, d: f32) -> u32 {
    let tiles = vec2<f32>(f32(CLUSTER_X), f32(CLUSTER_Y));
    let tile = vec2<u32>(clamp(pixel * frame.viewport.zw * tiles, vec2<f32>(0.0), tiles - 1.0));
    return (cluster_slice(d) * CLUSTER_Y + tile.y) * CLUSTER_X + tile.x;
}
