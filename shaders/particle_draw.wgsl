// Particle drawing in the transparent pass (ADR-0151): one instance per live particle of an
// emitter, read from the records of the simulation in the order it chose (`order`). Sprites are
// camera-facing or stretched quads, meshes the emitter's mesh; both blend premultiplied (`Alpha`
// writes (rgb·a, a), `Additive` (rgb·a, 0)) over the multisampled HDR color, depth-tested
// without writes, with the soft fade against the single-sample prepass depth.
//
// Entry points: `vs_sprite` and `vs_particle_mesh` with `fs_particle` (final view) or
// `fs_particle_overdraw` (overdraw view).
#include "common.wgsl"
#include "mesh.wgsl"
#include "particle_data.wgsl"

@group(1) @binding(0) var<storage, read> emitter_params: array<EmitterParams>;
@group(1) @binding(1) var<storage, read> draws: array<EmitterDraw>;
@group(1) @binding(3) var<storage, read> particles: array<Particle>;
@group(1) @binding(4) var<storage, read> order: array<u32>;
@group(1) @binding(6) var prepass_depth: texture_depth_2d;
// The emitter's texture (an atlas of `atlas.x × atlas.y` frames), linear filtering, clamped.
@group(2) @binding(0) var particle_texture: texture_2d<f32>;
@group(2) @binding(1) var particle_sampler: sampler;

struct ParticleOutput {
    @builtin(position) clip_position: vec4<f32>,
    // UV in the atlas.
    @location(0) uv: vec2<f32>,
    // rgb: radiance; a: opacity.
    @location(1) @interpolate(flat) color: vec4<f32>,
    // Distance from the camera along its view axis, in meters.
    @location(2) view_depth: f32,
    // x: soft fade in meters (bit pattern); y: blend mode.
    @location(3) @interpolate(flat) look: vec2<u32>,
}

// UV in the atlas of frame `frame` for the UV `uv` (0..1, v down) of the quad or mesh.
fn atlas_uv(p: EmitterParams, frame_index: u32, uv: vec2<f32>) -> vec2<f32> {
    let grid = vec2<f32>(f32(max(p.atlas.x, 1u)), f32(max(p.atlas.y, 1u)));
    let cell = vec2<f32>(f32(frame_index % max(p.atlas.x, 1u)), f32(frame_index / max(p.atlas.x, 1u)));
    return (cell + uv) / grid;
}

// The output of a particle at world position `world` with quad or mesh UV `uv`.
fn particle_output(particle: Particle, p: EmitterParams, world: vec3<f32>, uv: vec2<f32>) -> ParticleOutput {
    var out: ParticleOutput;
    let clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.clip_position = clip;
    out.uv = atlas_uv(p, particle.info.y, uv);
    out.color = particle.color;
    out.view_depth = clip.w;
    out.look = vec2<u32>(bitcast<u32>(p.spin_soft.z), p.kinds.z);
    return out;
}

// Corner `vertex` (0..5, two triangles) of a unit quad centered on the origin, y up.
fn quad_corner(vertex: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5),
        vec2<f32>(0.5, -0.5),
        vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5),
        vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, 0.5),
    );
    return corners[vertex % 6u];
}

// Billboards face the camera, turned by their angle; streaks run from the head (the particle)
// to the tail along `axis_angle.xyz`, `size` wide.
@vertex
fn vs_sprite(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> ParticleOutput {
    let particle = particles[order[instance]];
    let p = emitter_params[draws[particle.info.x].info.x];
    let corner = quad_corner(vertex);
    let center = particle.position_size.xyz;
    let size = particle.position_size.w;
    // Camera axes in world space: the rows of the view matrix.
    let right = vec3<f32>(frame.view[0].x, frame.view[1].x, frame.view[2].x);
    let up = vec3<f32>(frame.view[0].y, frame.view[1].y, frame.view[2].y);
    let tail = particle.axis_angle.xyz;
    let streak = length(tail);
    var world: vec3<f32>;
    if p.kinds.y == RENDER_STRETCHED && streak > 1e-5 {
        let back = tail / streak;
        let to_camera = frame.camera_position.xyz - center;
        var side = cross(back, to_camera);
        if dot(side, side) < 1e-10 {
            side = right;
        }
        side = normalize(side);
        // From half a size beyond the head to half a size beyond the tail.
        let along = mix(streak + 0.5 * size, -0.5 * size, corner.y + 0.5);
        world = center + back * along + side * (corner.x * size);
    } else {
        let angle = particle.axis_angle.w;
        let c = cos(angle);
        let s = sin(angle);
        let turned = vec2<f32>(corner.x * c - corner.y * s, corner.x * s + corner.y * c) * size;
        world = center + right * turned.x + up * turned.y;
    }
    return particle_output(particle, p, world, vec2<f32>(corner.x + 0.5, 0.5 - corner.y));
}

// Rotation of `angle` radians around the unit `axis` (Rodrigues).
fn axis_angle_matrix(axis: vec3<f32>, angle: f32) -> mat3x3<f32> {
    let c = cos(angle);
    let s = sin(angle);
    let t = 1.0 - c;
    let a = axis;
    return mat3x3<f32>(
        vec3<f32>(t * a.x * a.x + c, t * a.x * a.y + s * a.z, t * a.x * a.z - s * a.y),
        vec3<f32>(t * a.x * a.y - s * a.z, t * a.y * a.y + c, t * a.y * a.z + s * a.x),
        vec3<f32>(t * a.x * a.z + s * a.y, t * a.y * a.z - s * a.x, t * a.z * a.z + c),
    );
}

// Mesh particles: the emitter's mesh scaled by the size and turned around the particle's axis.
@vertex
fn vs_particle_mesh(vertex: VertexInput, @builtin(instance_index) instance: u32) -> ParticleOutput {
    let particle = particles[order[instance]];
    let p = emitter_params[draws[particle.info.x].info.x];
    let rotation = axis_angle_matrix(particle.axis_angle.xyz, particle.axis_angle.w);
    let world = particle.position_size.xyz + rotation * (vertex.position * particle.position_size.w);
    return particle_output(particle, p, world, vertex.uv);
}

// The particle's radiance times the texture, faded by its opacity and, near the scene, by the
// soft fade; premultiplied, with alpha 0 for additive blending.
@fragment
fn fs_particle(in: ParticleOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(particle_texture, particle_sampler, in.uv);
    var alpha = in.color.a * texel.a;
    let soft = bitcast<f32>(in.look.x);
    if soft > 0.0 {
        let depth = textureLoad(prepass_depth, vec2<i32>(in.clip_position.xy), 0);
        let scene = linear_view_depth(depth, frame.ssao.z, frame.ssao.w);
        alpha *= saturate((scene - in.view_depth) / soft);
    }
    let rgb = in.color.rgb * texel.rgb * alpha;
    return vec4<f32>(rgb, select(alpha, 0.0, in.look.y == BLEND_ADDITIVE));
}

// Overdraw view (ADR-0101): every fragment that passes the depth test adds 1 to the red channel.
@fragment
fn fs_particle_overdraw(in: ParticleOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.0, 0.0, 1.0);
}
