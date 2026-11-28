// Stylized Cook-Torrance GGX shading (design §6, ADR-0025): the sun and a uniform ambient
// light, with the per-material style parameters. Included by forward.wgsl.
#include "common.wgsl"

// Lowest perceptual roughness: keeps the GGX lobe finite under the point-like sun.
const MIN_ROUGHNESS: f32 = 0.045;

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

// Linear radiance leaving the surface towards the camera (ADR-0025).
fn shade_standard(s: ShadingInput) -> vec3<f32> {
    let n = s.normal;
    let v = s.view;
    let l = frame.sun_direction.xyz;
    // Sun irradiance on a surface facing it, and the uniform ambient radiance.
    let sun = frame.sun_color.rgb * frame.sun_direction.w;
    let ambient = frame.ambient.rgb;
    let rim = s.style.x;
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

    // Sun: wrapped Lambert diffuse weighted by 1 - F, GGX lobe clamped per channel.
    let fresnel = fresnel_schlick(f0, v_dot_h);
    let wrapped = max((n_dot_l + wrap) / (1.0 + wrap), 0.0);
    let diffuse = (vec3<f32>(1.0) - fresnel) * diffuse_color * (wrapped / PI);
    let lobe = distribution_ggx(n_dot_h, alpha) * visibility_smith_ggx(n_dot_v, lit, alpha) * lit;
    let specular = min(fresnel * lobe, vec3<f32>(specular_clamp));
    var color = (diffuse + specular) * sun;

    // Ambient: the environment BRDF reflects, the rest enters the diffuse layer.
    let environment = environment_brdf(f0, roughness, n_dot_v);
    let ambient_reflectance = (vec3<f32>(1.0) - environment) * diffuse_color + environment;
    color += ambient_reflectance * ambient * s.occlusion;

    // Rim: a light edge on silhouettes, on the lit and on the shadowed side.
    let edge = 1.0 - n_dot_v;
    let edge2 = edge * edge;
    color += rim * edge2 * edge2 * (ambient + sun * (lit / PI));
    return color;
}
