// Box-projected decals (design §6, ADR-0153): the decals of the frame, their cluster records
// written by the light culling pass and the atlas they sample, bound at group 2 of the forward
// passes after the lights, with the geometry of one decal at a point. Included by forward.wgsl,
// whose `apply_decals` changes the `Surface` of the opaque lit models with them.
#include "common.wgsl"
#include "clusters.wgsl"

// A decal of the frame, in drawing order (Rust: `GpuDecal`).
struct Decal {
    // Rows of the world-to-box matrix. The box is the cube [-0.5, 0.5]^3: its +Y is the side the
    // decal faces, its XZ plane the texture's (u along +X, v along +Z).
    box_x: vec4<f32>,
    box_y: vec4<f32>,
    box_z: vec4<f32>,
    // xy: atlas coordinates of the box's (-X, -Z) corner; zw: size of the rectangle.
    rect: vec4<f32>,
    // rgb: linear tint of the atlas color; a: opacity, faded by age.
    color: vec4<f32>,
    // x: roughness given where the decal covers (< 0 keeps the surface's); y: strength of the
    // atlas normal (0 keeps the surface normal); z, w: cosines of the angles where the angle
    // fade starts and ends.
    params: vec4<f32>,
}

// Decal records of the clusters (`DECAL_CLUSTER_STRIDE` words: the count, then the indices of
// the cluster's decals from the newest), the decals and their atlas.
@group(2) @binding(4) var<storage, read> cluster_decals: array<u32>;
@group(2) @binding(5) var<storage, read> decals: array<Decal>;
@group(2) @binding(6) var decal_atlas_albedo: texture_2d<f32>;
@group(2) @binding(7) var decal_atlas_normal: texture_2d<f32>;
@group(2) @binding(8) var decal_sampler: sampler;

// Position of the world point `p` in the box of `decal`: inside when every component is within
// [-0.5, 0.5].
fn decal_local(decal: Decal, p: vec3<f32>) -> vec3<f32> {
    let h = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(decal.box_x, h), dot(decal.box_y, h), dot(decal.box_z, h));
}

// Atlas coordinates of the box position `local`.
fn decal_uv(decal: Decal, local: vec3<f32>) -> vec2<f32> {
    return decal.rect.xy + (local.xz + vec2<f32>(0.5)) * decal.rect.zw;
}

// Change of the atlas coordinates along the world offset `d`: the texture gradient of a
// screen-space derivative of the position.
fn decal_uv_delta(decal: Decal, d: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(dot(decal.box_x.xyz, d), dot(decal.box_z.xyz, d)) * decal.rect.zw;
}

// Unit normal of the decal's XZ plane in world space: the second row of the inverse, which
// stays perpendicular to that plane under any scale or shear.
fn decal_facing(decal: Decal) -> vec3<f32> {
    return normalize(decal.box_y.xyz);
}

// How much of a decal a surface of unit normal `n` at box height `y` keeps: all up to the start
// angle from the decal's facing, nothing from the end angle, fading over the outer eighth of
// the box depth on each side.
fn decal_fade(decal: Decal, n: vec3<f32>, y: f32) -> f32 {
    let facing = dot(n, decal_facing(decal));
    let angle = saturate((facing - decal.params.w) / max(decal.params.z - decal.params.w, 1e-4));
    let depth = saturate((0.5 - abs(y)) * 8.0);
    return angle * depth;
}

// The atlas normal `encoded` (xy of a tangent-space normal, green up) of `decal` laid on the unit
// shading normal `base` (the material's normal map and the older decals): the tangent is the
// box's +X and the bitangent its -Z (up the texture), both projected on the plane of `base`. The
// decal's relief adds to the surface's like a second normal map, and a flat texel (dirt,
// signage) leaves `base` as it is.
fn decal_shading_normal(decal: Decal, base: vec3<f32>, encoded: vec2<f32>) -> vec3<f32> {
    let along_u = decal.box_x.xyz - base * dot(base, decal.box_x.xyz);
    let along_v = decal.box_z.xyz - base * dot(base, decal.box_z.xyz);
    let t = along_u * inverseSqrt(max(dot(along_u, along_u), 1e-12));
    let b = -along_v * inverseSqrt(max(dot(along_v, along_v), 1e-12));
    let xy = encoded * 2.0 - 1.0;
    let z = sqrt(max(1.0 - dot(xy, xy), 0.0));
    let tangent = vec3<f32>(xy * decal.params.y, z);
    return normalize(t * tangent.x + b * tangent.y + base * tangent.z);
}
