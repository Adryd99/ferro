// Stylized Cook-Torrance GGX shading (design §6, ADR-0025): the sun with its cascaded shadows
// and their style (ADR-0029), the clustered local lights (ADR-0100) and a uniform ambient
// light, with the per-material style parameters. Included by forward.wgsl.
#include "common.wgsl"
#include "clusters.wgsl"
#include "shadows.wgsl"

// Local lights in the view frustum and the cluster records written by the culling pass.
@group(2) @binding(2) var<storage, read> lights: array<Light>;
@group(2) @binding(3) var<storage, read> cluster_lights: array<u32>;

// Lowest perceptual roughness: keeps the GGX lobe finite under the point-like sun.
const MIN_ROUGHNESS: f32 = 0.045;
// Closest distance of the inverse-square falloff (Rust: `MIN_DISTANCE`).
const MIN_LIGHT_DISTANCE: f32 = 0.01;

// Inputs of the shading model at one fragment.
struct ShadingInput {
    // Linear albedo, style saturation already applied.
    albedo: vec3<f32>,
    // Unit world-space shading normal.
    normal: vec3<f32>,
    // Unit vector from the surface towards the camera.
    view: vec3<f32>,
    // Ambient occlusion (1 = none).
    occlusion: f32,
    // Perceptual roughness, 0..1.
    roughness: f32,
    // Metalness, 0..1.
    metallic: f32,
    // x: rim, y: wrap, z: specular clamp (ADR-0025); w: unused here.
    style: vec4<f32>,
    // World position of the fragment.
    position: vec3<f32>,
    // Unit geometric normal (vertex normal, facing the viewer's side): the shadow normal offset.
    geometric_normal: vec3<f32>,
    // Framebuffer position of the fragment (pixels, y down).
    pixel: vec2<f32>,
    // Distance from the camera along its view axis, in meters.
    view_depth: f32,
}

// GGX (Trowbridge-Reitz) normal distribution for alpha = roughness^2.
fn distribution_ggx(n_dot_h: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

// Height-correlated Smith visibility, V = G / (4 n.l n.v).
fn visibility_smith_ggx(n_dot_v: f32, n_dot_l: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let ggx_v = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2);
    let ggx_l = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2);
    return 0.5 / max(ggx_v + ggx_l, 1e-7);
}

// Schlick's approximation of the Fresnel reflectance.
fn fresnel_schlick(f0: vec3<f32>, cos_theta: f32) -> vec3<f32> {
    let m = 1.0 - cos_theta;
    let m2 = m * m;
    return f0 + (vec3<f32>(1.0) - f0) * (m2 * m2 * m);
}

// Reflectance of the specular lobe under uniform lighting, F0 * A + B, with Karis' analytic fit
// of the split-sum DFG term ("Physically Based Shading on Mobile", 2014).
fn environment_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + vec3<f32>(ab.y);
}

// Radiance reflected towards the camera from one light of irradiance `irradiance` arriving
// from the unit direction `l` (ADR-0025): wrapped Lambert diffuse weighted by 1 - F and the GGX
// lobe clamped per channel to `specular_clamp` times the irradiance.
fn direct_light(s: ShadingInput, l: vec3<f32>, irradiance: vec3<f32>) -> vec3<f32> {
    let n = s.normal;
    let v = s.view;
    let wrap = s.style.y;
    let specular_clamp = s.style.z;
    let roughness = clamp(s.roughness, MIN_ROUGHNESS, 1.0);
    let alpha = roughness * roughness;
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_l = dot(n, l);
    let lit = max(n_dot_l, 0.0);
    let half_sum = l + v;
    let h = half_sum * inverseSqrt(max(dot(half_sum, half_sum), 1e-12));
    let n_dot_h = max(dot(n, h), 0.0);
    let v_dot_h = max(dot(v, h), 0.0);

    let f0 = mix(vec3<f32>(0.04), s.albedo, s.metallic);
    let diffuse_color = s.albedo * (1.0 - s.metallic);
    let fresnel = fresnel_schlick(f0, v_dot_h);
    let wrapped = max((n_dot_l + wrap) / (1.0 + wrap), 0.0);
    let diffuse = (vec3<f32>(1.0) - fresnel) * diffuse_color * (wrapped / PI);
    let lobe = distribution_ggx(n_dot_h, alpha) * visibility_smith_ggx(n_dot_v, lit, alpha) * lit;
    let specular = min(fresnel * lobe, vec3<f32>(specular_clamp));
    return (diffuse + specular) * irradiance;
}

// Multiplier of the sunlight at the fragment: mix(1, shadow color, intensity * (1 - v)) for
// the PCF visibility v (ADR-0029). Across the wrap band around the terminator (n.l from -wrap
// to +wrap) the shadow fades out: the map cannot tell the surface's own shadow there from a
// cast one, and the wrap falloff already darkens it.
fn sun_shadow(s: ShadingInput) -> vec3<f32> {
    let wrap = s.style.y;
    let n_dot_l = dot(s.normal, frame.sun_direction.xyz);
    let band = saturate((n_dot_l + wrap) / max(2.0 * wrap, 1e-4));
    let visibility = mix(1.0, sun_visibility(s.position, s.geometric_normal, s.view_depth), band);
    return mix(vec3<f32>(1.0), frame.shadow_style.rgb, frame.shadow_style.a * (1.0 - visibility));
}

// The local lights of the fragment's cluster (ADR-0100): inverse-square falloff with Karis'
// window, ending at the range, and the cone factor of spots; the CPU reference is
// `Light::irradiance_at`.
fn local_lights(s: ShadingInput) -> vec3<f32> {
    let base = cluster_index(s.pixel, s.view_depth) * CLUSTER_STRIDE;
    let count = min(cluster_lights[base], MAX_LIGHTS_PER_CLUSTER);
    var color = vec3<f32>(0.0);
    for (var i = 0u; i < count; i++) {
        let light = lights[cluster_lights[base + 1u + i]];
        let to_light = light.position_range.xyz - s.position;
        let distance = max(length(to_light), MIN_LIGHT_DISTANCE);
        let l = to_light / distance;
        let ratio = distance / light.position_range.w;
        let ratio2 = ratio * ratio;
        let window = saturate(1.0 - ratio2 * ratio2);
        let cone = saturate((dot(-l, light.direction_cos.xyz) - light.direction_cos.w) * light.color_scale.w);
        let attenuation = window * window * cone * cone / (distance * distance);
        color += direct_light(s, l, light.color_scale.rgb * attenuation);
    }
    return color;
}

// Light clusters debug view (ADR-0100): the lights of the fragment's cluster on the count
// ramp, white when the cluster is full.
fn cluster_debug(s: ShadingInput) -> vec3<f32> {
    let count = cluster_lights[cluster_index(s.pixel, s.view_depth) * CLUSTER_STRIDE];
    if count >= MAX_LIGHTS_PER_CLUSTER {
        return vec3<f32>(1.0);
    }
    return count_ramp(f32(count));
}

// Linear radiance leaving the surface towards the camera (ADR-0025): the shadowed sun, the
// local lights, the ambient light and the rim.
fn shade_standard(s: ShadingInput) -> vec3<f32> {
    let sun = frame.sun_color.rgb * frame.sun_direction.w * sun_shadow(s);
    var color = direct_light(s, frame.sun_direction.xyz, sun);
    color += local_lights(s);

    // Ambient: the environment BRDF reflects, the rest enters the diffuse layer.
    let ambient = frame.ambient.rgb;
    let roughness = clamp(s.roughness, MIN_ROUGHNESS, 1.0);
    let n_dot_v = max(dot(s.normal, s.view), 1e-4);
    let f0 = mix(vec3<f32>(0.04), s.albedo, s.metallic);
    let diffuse_color = s.albedo * (1.0 - s.metallic);
    let environment = environment_brdf(f0, roughness, n_dot_v);
    let ambient_reflectance = (vec3<f32>(1.0) - environment) * diffuse_color + environment;
    color += ambient_reflectance * ambient * s.occlusion;

    // Rim: a light edge on silhouettes, on the lit and on the shadowed side.
    let lit = max(dot(s.normal, frame.sun_direction.xyz), 0.0);
    let edge = 1.0 - n_dot_v;
    let edge2 = edge * edge;
    color += s.style.x * edge2 * edge2 * (ambient + sun * (lit / PI));
    return color;
}
