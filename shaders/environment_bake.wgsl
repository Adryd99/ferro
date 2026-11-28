// Environment bake (ADR-0102): compute shaders that turn an equirectangular HDR image or the
// procedural sky into the source cube map with its mips, project its SH L2 irradiance,
// prefilter the GGX reflections and integrate the split-sum BRDF LUT. Each entry point binds
// only the group-0 resources it uses (unique binding numbers across the file).
#include "constants.wgsl"
#include "cubemap.wgsl"
#include "sh.wgsl"
#include "ggx.wgsl"
#include "procedural_sky.wgsl"

// Parameters of one dispatch (Rust: `BakeUniform`).
struct Bake {
    // x: side of the output in texels; y: side of mip 0 of the source cube; z: perceptual
    // roughness of the output (prefilter); w: highest mip of the source cube.
    size: vec4<f32>,
    // x: samples per texel (prefilter, BRDF LUT); y: mip of the source cube at the size of the
    // output; zw: unused.
    sampling: vec4<f32>,
    // Procedural sky radiances (ADR-0024); a: unused.
    zenith: vec4<f32>,
    horizon: vec4<f32>,
    ground: vec4<f32>,
}

@group(0) @binding(0) var<uniform> bake: Bake;
@group(0) @binding(1) var cube_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(2) var equirect: texture_2d<f32>;
@group(0) @binding(3) var cube_in: texture_2d_array<f32>;
@group(0) @binding(4) var source_cube: texture_cube<f32>;
@group(0) @binding(5) var bake_sampler: sampler;
@group(0) @binding(6) var<storage, read_write> sh_out: array<vec4<f32>, 9>;
@group(0) @binding(7) var lut_out: texture_storage_2d<rgba16float, write>;

// Invocations of the single workgroup of the SH projection.
const SH_THREADS: u32 = 64u;
// Clamped-cosine convolution divided by pi, per SH band (A_l / pi): 1, 2/3, 1/4.
const COSINE_LOBE: array<f32, 9> = array<f32, 9>(1.0, 0.6666667, 0.6666667, 0.6666667, 0.25, 0.25, 0.25, 0.25, 0.25);

// 2x2 supersampling offsets within a texel.
const SUBSAMPLES: array<vec2<f32>, 4> = array<vec2<f32>, 4>(
    vec2<f32>(0.25, 0.25),
    vec2<f32>(0.75, 0.25),
    vec2<f32>(0.25, 0.75),
    vec2<f32>(0.75, 0.75),
);

// The equirectangular image along the unit direction `d`, bilinear with `textureLoad` (also
// for `Rgba32Float`, which is not filterable): wraps around in u, clamps at the poles.
fn equirect_bilinear(d: vec3<f32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(equirect));
    let p = equirect_uv(d) * vec2<f32>(size) - vec2<f32>(0.5);
    let base = floor(p);
    let f = p - base;
    let x0 = ((i32(base.x) % size.x) + size.x) % size.x;
    let x1 = (x0 + 1) % size.x;
    let y0 = clamp(i32(base.y), 0, size.y - 1);
    let y1 = clamp(i32(base.y) + 1, 0, size.y - 1);
    let top = mix(textureLoad(equirect, vec2<i32>(x0, y0), 0).rgb, textureLoad(equirect, vec2<i32>(x1, y0), 0).rgb, f.x);
    let bottom = mix(textureLoad(equirect, vec2<i32>(x0, y1), 0).rgb, textureLoad(equirect, vec2<i32>(x1, y1), 0).rgb, f.x);
    return max(mix(top, bottom, f.y), vec3<f32>(0.0));
}

// Largest finite value of the `Rgba16Float` cube maps.
const MAX_HALF: f32 = 65504.0;

// A texel of the source cube from the mean `radiance` of its samples: clamped to the range of
// the half floats, so that a bright but finite input never becomes an infinity in the cube and
// then NaN in the SH and the prefiltered mips (ADR-0102).
fn cube_texel(radiance: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(clamp(radiance, vec3<f32>(0.0), vec3<f32>(MAX_HALF)), 1.0);
}

// Unit direction of texel `id.xy` of face `id.z` of a cube of side `size`, at the offset `sub`
// within the texel (0.5, 0.5 is its center).
fn texel_direction(id: vec3<u32>, size: f32, sub: vec2<f32>) -> vec3<f32> {
    return cube_direction(id.z, (vec2<f32>(id.xy) + sub) / size);
}

@compute @workgroup_size(8, 8, 1)
fn cs_equirect_to_cube(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = bake.size.x;
    if f32(id.x) >= size || f32(id.y) >= size {
        return;
    }
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        sum += equirect_bilinear(texel_direction(id, size, SUBSAMPLES[i]));
    }
    textureStore(cube_out, id.xy, id.z, cube_texel(sum * 0.25));
}

@compute @workgroup_size(8, 8, 1)
fn cs_sky_to_cube(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = bake.size.x;
    if f32(id.x) >= size || f32(id.y) >= size {
        return;
    }
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        let d = texel_direction(id, size, SUBSAMPLES[i]);
        sum += procedural_sky(d, bake.zenith.rgb, bake.horizon.rgb, bake.ground.rgb);
    }
    textureStore(cube_out, id.xy, id.z, cube_texel(sum * 0.25));
}

// One mip of the source cube from the one above it: the average of 2x2 texels.
@compute @workgroup_size(8, 8, 1)
fn cs_downsample_cube(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = bake.size.x;
    if f32(id.x) >= size || f32(id.y) >= size {
        return;
    }
    let base = vec2<i32>(id.xy) * 2;
    let face = i32(id.z);
    var sum = textureLoad(cube_in, base, face, 0).rgb;
    sum += textureLoad(cube_in, base + vec2<i32>(1, 0), face, 0).rgb;
    sum += textureLoad(cube_in, base + vec2<i32>(0, 1), face, 0).rgb;
    sum += textureLoad(cube_in, base + vec2<i32>(1, 1), face, 0).rgb;
    textureStore(cube_out, id.xy, id.z, vec4<f32>(sum * 0.25, 1.0));
}

// Per-invocation sums of the SH projection: nine coefficients, then the total weight in x.
var<workgroup> partial_sums: array<array<vec4<f32>, 10>, 64>;

// SH L2 projection of the cube mip bound as `cube_in` (solid-angle weights normalized to
// 4 pi), convolved for diffuse light. One workgroup: every invocation sums a fixed set of
// texels and the sums are reduced in a fixed order, so the result never changes between runs.
@compute @workgroup_size(64, 1, 1)
fn cs_project_sh(@builtin(local_invocation_index) thread: u32) {
    let size = textureDimensions(cube_in).x;
    let per_face = size * size;
    var sums: array<vec4<f32>, 10>;
    for (var i = thread; i < per_face * 6u; i += SH_THREADS) {
        let face = i / per_face;
        let texel = vec2<u32>(i % size, (i % per_face) / size);
        let st = (vec2<f32>(texel) + vec2<f32>(0.5)) / f32(size) * 2.0 - vec2<f32>(1.0);
        let weight = texel_solid_angle(st);
        let d = normalize(cube_direction_st(face, st));
        let radiance = textureLoad(cube_in, vec2<i32>(texel), i32(face), 0).rgb;
        let basis = sh_basis(d);
        for (var k = 0u; k < 9u; k++) {
            sums[k] += vec4<f32>(radiance * (basis[k] * weight), 0.0);
        }
        sums[9].x += weight;
    }
    partial_sums[thread] = sums;
    workgroupBarrier();
    for (var stride = SH_THREADS / 2u; stride > 0u; stride /= 2u) {
        if thread < stride {
            for (var k = 0u; k < 10u; k++) {
                partial_sums[thread][k] += partial_sums[thread + stride][k];
            }
        }
        workgroupBarrier();
    }
    if thread == 0u {
        let normalization = 4.0 * PI / partial_sums[0][9].x;
        for (var k = 0u; k < 9u; k++) {
            sh_out[k] = vec4<f32>(partial_sums[0][k].rgb * (normalization * COSINE_LOBE[k]), 0.0);
        }
    }
}

// One mip of the specular cube: the source radiance around each direction convolved with the
// GGX lobe of the roughness of the mip (normal = view = reflection), with filtered importance
// sampling (Krivanek and Colbert 2008): every sample reads the source mip whose texels cover
// about its share of the lobe.
@compute @workgroup_size(8, 8, 1)
fn cs_prefilter(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = bake.size.x;
    if f32(id.x) >= size || f32(id.y) >= size {
        return;
    }
    let n = texel_direction(id, size, vec2<f32>(0.5));
    let roughness = bake.size.z;
    if roughness <= 0.0 {
        let mirror = textureSampleLevel(source_cube, bake_sampler, n, bake.sampling.y).rgb;
        textureStore(cube_out, id.xy, id.z, vec4<f32>(mirror, 1.0));
        return;
    }
    let alpha = roughness * roughness;
    let samples = u32(bake.sampling.x);
    let source_size = bake.size.y;
    let texel_solid = 4.0 * PI / (6.0 * source_size * source_size);
    var color = vec3<f32>(0.0);
    var total = 0.0;
    for (var i = 0u; i < samples; i++) {
        let h = importance_sample_ggx(hammersley(i, samples), n, alpha);
        let l = 2.0 * dot(n, h) * h - n;
        let n_dot_l = dot(n, l);
        if n_dot_l > 0.0 {
            let pdf = distribution_ggx(saturate(dot(n, h)), alpha) * 0.25;
            let sample_solid = 1.0 / (f32(samples) * pdf + 1e-6);
            let lod = clamp(0.5 * log2(sample_solid / texel_solid) + 1.0, 0.0, bake.size.w);
            color += textureSampleLevel(source_cube, bake_sampler, l, lod).rgb * n_dot_l;
            total += n_dot_l;
        }
    }
    textureStore(cube_out, id.xy, id.z, vec4<f32>(color / max(total, 1e-6), 1.0));
}

// Half vector of the GGX lobe of `alpha` for the unit view `v` (in the frame of the normal
// +Z) and the uniform sample `xi`, distributed like the normals visible from `v` (Heitz 2018):
// pdf G1(v) max(v.h, 0) D(h) / v.z. Unlike sampling D alone, no sample is wasted below the
// horizon at grazing angles.
fn sample_visible_ggx(xi: vec2<f32>, v: vec3<f32>, alpha: f32) -> vec3<f32> {
    // The view stretched to the hemisphere configuration (alpha = 1).
    let vh = normalize(vec3<f32>(alpha * v.x, alpha * v.y, v.z));
    let length2 = vh.x * vh.x + vh.y * vh.y;
    let t1 = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(-vh.y, vh.x, 0.0) * inverseSqrt(max(length2, 1e-12)), length2 > 0.0);
    let t2 = cross(vh, t1);
    // A point of the disk the hemisphere projects to, squeezed into its visible part.
    let r = sqrt(xi.x);
    let phi = 2.0 * PI * xi.y;
    let p1 = r * cos(phi);
    let p2 = mix(sqrt(max(1.0 - p1 * p1, 0.0)), r * sin(phi), 0.5 * (1.0 + vh.z));
    let nh = p1 * t1 + p2 * t2 + sqrt(max(1.0 - p1 * p1 - p2 * p2, 0.0)) * vh;
    // Back to the ellipsoid configuration.
    return normalize(vec3<f32>(alpha * nh.x, alpha * nh.y, max(nh.z, 0.0)));
}

// The split-sum DFG term (Karis 2013) at texel centers: texel (i, j) holds n.v = (i + 0.5) /
// size and roughness (j + 0.5) / size, so a lookup samples it at uv = (n.v, roughness). r is
// the scale A and g the bias B of F0, with the visibility of the direct light (ADR-0025).
// Visible-normal sampling: each sample weighs G2(v, l) / G1(v), the Fresnel term split in A
// and B; within 0.01 of the converged integral with 128 samples (the CPU check of the tests).
@compute @workgroup_size(8, 8, 1)
fn cs_brdf_lut(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = bake.size.x;
    if f32(id.x) >= size || f32(id.y) >= size {
        return;
    }
    let n_dot_v = (f32(id.x) + 0.5) / size;
    let roughness = (f32(id.y) + 0.5) / size;
    let alpha = roughness * roughness;
    let a2 = alpha * alpha;
    let v = vec3<f32>(sqrt(1.0 - n_dot_v * n_dot_v), 0.0, n_dot_v);
    let g1_v = 2.0 * n_dot_v / (n_dot_v + sqrt(a2 + (1.0 - a2) * n_dot_v * n_dot_v));
    let samples = u32(bake.sampling.x);
    var a = 0.0;
    var b = 0.0;
    for (var i = 0u; i < samples; i++) {
        // Stratified radius, radical-inverse angle.
        let xi = vec2<f32>((f32(i) + 0.5) / f32(samples), hammersley(i, samples).y);
        let h = sample_visible_ggx(xi, v, alpha);
        let v_dot_h = dot(v, h);
        let l = 2.0 * v_dot_h * h - v;
        let n_dot_l = l.z;
        if n_dot_l > 0.0 {
            let g2 = visibility_smith_ggx(n_dot_v, n_dot_l, alpha) * 4.0 * n_dot_l * n_dot_v;
            let weight = g2 / g1_v;
            let m = 1.0 - saturate(v_dot_h);
            let fc = m * m * m * m * m;
            a += (1.0 - fc) * weight;
            b += fc * weight;
        }
    }
    textureStore(lut_out, id.xy, vec4<f32>(a / f32(samples), b / f32(samples), 0.0, 1.0));
}
