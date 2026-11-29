// Mesh passes of the camera (ADR-0024, ADR-0028): one vertex stage and a fragment entry per
// material model and pass. They write linear HDR radiance, or the raw value of a debug view,
// into the multisampled target; the tonemap pass turns it into the output image. Shading:
// ADR-0025, ADR-0029, ADR-0100, ADR-0102, ADR-0103; models and highlight: ADR-0101.
//
// Entry points: `vs_main` with `fs_standard`, `fs_unlit`, `fs_foliage`, `fs_emissive` (opaque
// pass), `fs_transparent` (transparent pass), `fs_overdraw` (overdraw view), `fs_prepass` and
// `fs_prepass_foliage` (depth prepass); `vs_outline` with `fs_outline` (highlight outline).
#include "common.wgsl"
#include "mesh.wgsl"
#include "material.wgsl"
#include "lighting.wgsl"

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world_tangent: vec4<f32>,
    // rgb: highlight color; a: tint amount (0 without highlight).
    @location(4) @interpolate(flat) highlight: vec4<f32>,
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    let model = instance_model(instance);
    let world = model * vec4<f32>(vertex.position, 1.0);
    let tangent = (model * vec4<f32>(vertex.tangent.xyz, 0.0)).xyz;

    var out: VertexOutput;
    out.clip_position = frame.view_proj * world;
    out.world_position = world.xyz;
    out.world_normal = instance_normal_matrix(instance) * vertex.normal;
    out.uv = vertex.uv * material.uv_normal.xy;
    out.world_tangent = vec4<f32>(tangent, vertex.tangent.w * instance.normal_0.w);
    out.highlight = instance.highlight;
    return out;
}

// Material inputs at one fragment, after texturing.
struct Surface {
    // Linear albedo: texture times tint, style saturation applied.
    albedo: vec3<f32>,
    // Albedo alpha times opacity.
    alpha: f32,
    // Unit world-space shading normal (normal map applied).
    normal: vec3<f32>,
    // Unit world-space vertex normal.
    geometric_normal: vec3<f32>,
    occlusion: f32,
    roughness: f32,
    metallic: f32,
    // Linear emitted radiance.
    emissive: vec3<f32>,
}

// World-space shading normal: `n` perturbed by the normal map, if one is bound. Only X and Y of
// the map are used; Z is reconstructed, so BC5 maps work too (ADR-0021).
fn shading_normal(in: VertexOutput, n: vec3<f32>, encoded: vec2<f32>) -> vec3<f32> {
    if material.flags.y == 0u {
        return n;
    }
    let t = normalize(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz));
    let b = cross(n, t) * in.world_tangent.w;
    let xy = encoded * 2.0 - 1.0;
    let z = sqrt(max(1.0 - dot(xy, xy), 0.0));
    let tangent_normal = vec3<f32>(xy * material.uv_normal.z, z);
    return normalize(t * tangent_normal.x + b * tangent_normal.y + n * tangent_normal.z);
}

// The material at a fragment; `front` is false on the back faces of double-sided materials.
// A back face is the other side of a thin sheet: its normals, normal map included, are the
// front ones turned around.
fn sample_surface(in: VertexOutput, front: bool) -> Surface {
    // All samples happen here, in uniform control flow.
    let albedo = textureSample(albedo_texture, material_sampler, in.uv);
    let encoded_normal = textureSample(normal_texture, material_sampler, in.uv).xy;
    let orm = textureSample(orm_texture, material_sampler, in.uv).rgb;

    let vertex_normal = normalize(in.world_normal);
    let side = select(-1.0, 1.0, front);
    var surface: Surface;
    surface.albedo = adjust_saturation(albedo.rgb * material.albedo_tint.rgb, material.style.w);
    surface.alpha = albedo.a * material.albedo_tint.a;
    surface.geometric_normal = vertex_normal * side;
    surface.normal = shading_normal(in, vertex_normal, encoded_normal) * side;
    surface.occlusion = orm.r;
    surface.roughness = clamp(orm.g * material.surface.x, 0.0, 1.0);
    surface.metallic = clamp(orm.b * material.surface.y, 0.0, 1.0);
    surface.emissive = material.emissive.rgb;
    return surface;
}

// Shading inputs of a fragment; `screen_ao` says whether the SSAO texture describes this
// surface (opaque passes) or not (transparent surfaces are not in the depth prepass).
fn shading_input(in: VertexOutput, surface: Surface, screen_ao: bool) -> ShadingInput {
    var input: ShadingInput;
    input.albedo = surface.albedo;
    input.normal = surface.normal;
    input.view = normalize(frame.camera_position.xyz - in.world_position);
    input.roughness = surface.roughness;
    input.metallic = surface.metallic;
    input.style = material.style;
    input.position = in.world_position;
    input.geometric_normal = surface.geometric_normal;
    input.pixel = in.clip_position.xy;
    input.view_depth = -(frame.view * vec4<f32>(in.world_position, 1.0)).z;
    input.occlusion = surface.occlusion;
    if screen_ao {
        input.occlusion *= screen_occlusion(input.pixel, input.view_depth);
    }
    return input;
}

// Value of a surface or diagnostic debug view (design §6). The tonemap pass stores albedo as a
// color, exposes and tonemaps the probes view like `lighting`, and stores the others as raw
// values (ADR-0021, ADR-0024).
fn debug_value(view: u32, surface: Surface, input: ShadingInput) -> vec3<f32> {
    switch view {
        case DEBUG_VIEW_ALBEDO: {
            return surface.albedo;
        }
        case DEBUG_VIEW_NORMALS: {
            return surface.normal * 0.5 + vec3<f32>(0.5);
        }
        case DEBUG_VIEW_ROUGHNESS: {
            return vec3<f32>(surface.roughness);
        }
        case DEBUG_VIEW_METALLIC: {
            return vec3<f32>(surface.metallic);
        }
        case DEBUG_VIEW_SHADOW_CASCADES: {
            return cascade_debug(input.position, input.geometric_normal, input.view_depth);
        }
        case DEBUG_VIEW_LIGHT_CLUSTERS: {
            return cluster_debug(input);
        }
        case DEBUG_VIEW_AO: {
            return vec3<f32>(input.occlusion);
        }
        case DEBUG_VIEW_PROBES: {
            return indirect_irradiance(input.position, input.normal);
        }
        default: {
            // Unknown view: magenta, impossible to miss.
            return vec3<f32>(1.0, 0.0, 1.0);
        }
    }
}

// The highlight tint (ADR-0101): the shaded color moves towards the highlight color.
fn highlighted(color: vec3<f32>, highlight: vec4<f32>) -> vec3<f32> {
    return mix(color, highlight.rgb, highlight.a);
}

// Output of a lit surface (StandardPbr, Foliage, Transparent) for the current view.
fn lit_output(in: VertexOutput, sampled: Surface, screen_ao: bool) -> vec3<f32> {
    let view = frame.options.x;
    var surface = sampled;
    // Slot of the projected decals (M8, ADR-0028): they will modify `surface` (albedo, normal,
    // roughness) here, with the decals of the fragment's cluster (`cluster_index` needs only
    // `in.clip_position` and the view depth of `in.world_position`). Everything below reads
    // `surface` after this point: the shading input, the final color and the debug views.
    var input = shading_input(in, surface, screen_ao);
    if view == DEBUG_VIEW_FINAL {
        return highlighted(shade_standard(input) + surface.emissive, in.highlight);
    }
    if view == DEBUG_VIEW_LIGHTING {
        // Light only: the same shading on a white albedo, without emission.
        input.albedo = vec3<f32>(1.0);
        return shade_standard(input);
    }
    return debug_value(view, surface, input);
}

// Output of a surface that receives no light (Unlit, Emissive) whose final color is `color`.
fn unlit_output(in: VertexOutput, surface: Surface, color: vec3<f32>) -> vec3<f32> {
    let view = frame.options.x;
    if view == DEBUG_VIEW_FINAL {
        return highlighted(color, in.highlight);
    }
    if view == DEBUG_VIEW_LIGHTING {
        // Unlit surfaces receive no light: white, like a white albedo shown as is.
        return vec3<f32>(1.0);
    }
    return debug_value(view, surface, shading_input(in, surface, true));
}

// Stylized PBR: the sun with shadows, local lights and indirect light, plus emission.
@fragment
fn fs_standard(in: VertexOutput) -> @location(0) vec4<f32> {
    let surface = sample_surface(in, true);
    return vec4<f32>(lit_output(in, surface, true), 1.0);
}

// Unlit shading: albedo plus emission, no lights.
@fragment
fn fs_unlit(in: VertexOutput) -> @location(0) vec4<f32> {
    let surface = sample_surface(in, true);
    return vec4<f32>(unlit_output(in, surface, surface.albedo + surface.emissive), 1.0);
}

// Foliage: StandardPbr with an alpha test, both faces drawn.
@fragment
fn fs_foliage(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let surface = sample_surface(in, front);
    if surface.alpha < material.surface.z {
        discard;
    }
    return vec4<f32>(lit_output(in, surface, true), 1.0);
}

// Transparent: StandardPbr blended over the scene with premultiplied alpha, without SSAO.
@fragment
fn fs_transparent(in: VertexOutput) -> @location(0) vec4<f32> {
    let surface = sample_surface(in, true);
    return vec4<f32>(lit_output(in, surface, false) * surface.alpha, surface.alpha);
}

// Emissive: the albedo times the emission multiplier (HDR), not lit.
@fragment
fn fs_emissive(in: VertexOutput) -> @location(0) vec4<f32> {
    let surface = sample_surface(in, true);
    return vec4<f32>(unlit_output(in, surface, surface.albedo * surface.emissive), 1.0);
}

// Overdraw view (ADR-0101): every fragment that passes the depth (and alpha) test adds 1 to the
// red channel through additive blending.
@fragment
fn fs_overdraw(in: VertexOutput) -> @location(0) vec4<f32> {
    let alpha = material_alpha(in.uv);
    if !passes_alpha_test(alpha) {
        discard;
    }
    return vec4<f32>(1.0, 0.0, 0.0, 1.0);
}

// Depth prepass (ADR-0028): the unit world-space vertex normal, w = 1 where there is geometry.
@fragment
fn fs_prepass(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(normalize(in.world_normal), 1.0);
}

// Depth prepass of alpha-tested, double-sided materials.
@fragment
fn fs_prepass_foliage(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let alpha = material_alpha(in.uv);
    if alpha < material.surface.z {
        discard;
    }
    let n = normalize(in.world_normal);
    return vec4<f32>(select(-n, n, front), 1.0);
}

struct OutlineOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec3<f32>,
}

// Highlight outline (ADR-0101): the back faces of the mesh pushed outwards along the normal,
// `highlight.w` pixels on screen whatever the distance.
@vertex
fn vs_outline(vertex: VertexInput, instance: InstanceInput) -> OutlineOutput {
    let world = (instance_model(instance) * vec4<f32>(vertex.position, 1.0)).xyz;
    let normal = normalize(instance_normal_matrix(instance) * vertex.normal);
    let clip = frame.view_proj * vec4<f32>(world, 1.0);
    // Screen direction of the normal at this vertex: project a point 1 cm along it.
    let probe = frame.view_proj * vec4<f32>(world + normal * 0.01, 1.0);
    let pixels = (probe.xy / probe.w - clip.xy / clip.w) * frame.viewport.xy;
    var out: OutlineOutput;
    out.clip_position = clip;
    let length2 = dot(pixels, pixels);
    if length2 > 1e-12 && probe.w > 0.0 {
        let direction = pixels * inverseSqrt(length2);
        let offset = direction * instance.highlight.w * 2.0 * frame.viewport.zw;
        out.clip_position = vec4<f32>(clip.xy + offset * clip.w, clip.zw);
    }
    out.color = instance.highlight.rgb;
    return out;
}

@fragment
fn fs_outline(in: OutlineOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
