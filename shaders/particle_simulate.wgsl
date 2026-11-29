// Particle simulation (ADR-0150, ADR-0151): every frame each live particle is evaluated from
// its birth to its age, without state kept between frames. `cs_simulate` draws its initial
// state from the integer hash, moves it in closed form (or in fixed steps against the frame's
// depth when it collides), samples the curves over its life, lights it and writes its draw
// record; `cs_sort` orders the particles of each `Alpha` emitter far to near in one workgroup.
#include "common.wgsl"
#include "particle_data.wgsl"
#include "shadows.wgsl"
#include "indirect.wgsl"

@group(1) @binding(0) var<storage, read> emitter_params: array<EmitterParams>;
@group(1) @binding(1) var<storage, read> draws: array<EmitterDraw>;
@group(1) @binding(2) var<storage, read> slots: array<ParticleSlot>;
@group(1) @binding(3) var<storage, read_write> particles: array<Particle>;
@group(1) @binding(4) var<storage, read_write> order: array<u32>;
@group(1) @binding(5) var<storage, read> sorted_draws: array<u32>;
// Single-sample depth and world normals of the depth prepass (ADR-0028).
@group(1) @binding(6) var prepass_depth: texture_depth_2d;
@group(1) @binding(7) var prepass_normals: texture_2d<f32>;
@group(1) @binding(8) var<uniform> particle_frame: ParticleFrame;

// Invocations of a simulation workgroup (Rust: `SIMULATE_WORKGROUP`).
const SIMULATE_WORKGROUP: u32 = 64u;
// Invocations of a sort workgroup; each handles SORT_SIZE / SORT_THREADS elements.
const SORT_THREADS: u32 = 256u;
// How far behind the plane of the surface the start of a step may be for the step to hit it,
// in meters: a margin for the precision of the depth, of the normals and of the last bounce.
const COLLISION_THICKNESS: f32 = 0.05;
// Distance a bouncing particle is put in front of the surface.
const COLLISION_OFFSET: f32 = 0.002;

// Position and velocity of a particle in world space.
struct Motion {
    position: vec3<f32>,
    velocity: vec3<f32>,
}

// Where a particle is born and the unit direction it leaves in, in emitter space.
struct Birth {
    position: vec3<f32>,
    direction: vec3<f32>,
}

// An orthonormal basis whose third column is the unit `n` (Duff et al., 2017).
fn basis_around(n: vec3<f32>) -> mat3x3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    let t = vec3<f32>(1.0 + s * n.x * n.x * a, s * b, -s * n.x);
    let bitangent = vec3<f32>(b, s + n.y * n.y * a, -n.y);
    return mat3x3<f32>(t, bitangent, n);
}

// A direction uniform in the cone of cosine `cos_half` around the unit `axis` from two numbers
// in [0, 1) (cos_half = -1: the whole sphere).
fn cone_direction(axis: vec3<f32>, cos_half: f32, u1: f32, u2: f32) -> vec3<f32> {
    let cos_theta = mix(1.0, cos_half, u1);
    let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
    let phi = 2.0 * PI * u2;
    return basis_around(axis) * vec3<f32>(sin_theta * cos(phi), sin_theta * sin(phi), cos_theta);
}

// Birth position and unit direction of particle `index`, in emitter space.
fn spawn_shape(p: EmitterParams, seed: u32, index: u32) -> Birth {
    let u1 = particle_random(seed, index, STREAM_DIRECTION_A);
    let u2 = particle_random(seed, index, STREAM_DIRECTION_B);
    let u3 = particle_random(seed, index, STREAM_POSITION_A);
    let u4 = particle_random(seed, index, STREAM_POSITION_B);
    let u5 = particle_random(seed, index, STREAM_POSITION_C);
    let axis = p.shape_axis.xyz;
    let direction = cone_direction(axis, p.shape_axis.w, u1, u2);
    var position = vec3<f32>(0.0);
    switch p.kinds.x {
        case SHAPE_SPHERE: {
            position = direction * p.shape_size.x * pow(u3, 1.0 / 3.0);
        }
        case SHAPE_CONE: {
            let r = p.shape_size.x * sqrt(u3);
            let angle = 2.0 * PI * u4;
            let disc = basis_around(axis) * vec3<f32>(r * cos(angle), r * sin(angle), 0.0);
            position = disc;
        }
        case SHAPE_BOX: {
            position = (vec3<f32>(u3, u4, u5) * 2.0 - vec3<f32>(1.0)) * p.shape_size.xyz;
        }
        default: {}
    }
    return Birth(position, direction);
}

// The motion terms of linear drag `k` over `t` seconds: (f, h) with v(t) = v0 e^-kt + g f and
// p(t) = p0 + v0 f + g h; Taylor series for small kt (and k = 0).
fn drag_terms(k: f32, t: f32) -> vec2<f32> {
    let kt = k * t;
    if kt < 1e-3 {
        return vec2<f32>(t * (1.0 - 0.5 * kt + kt * kt / 6.0), t * t * (0.5 - kt / 6.0));
    }
    let f = (1.0 - exp(-kt)) / k;
    return vec2<f32>(f, (t - f) / k);
}

// `m` moved `t` seconds under gravity `g` and drag `k`, in closed form.
fn free_motion(m: Motion, g: vec3<f32>, k: f32, t: f32) -> Motion {
    let terms = drag_terms(k, t);
    return Motion(m.position + m.velocity * terms.x + g * terms.y, m.velocity * exp(-k * t) + g * terms.x);
}

// `m` after a step from `start`, bounced off the frame's depth where the step crossed a surface
// (ADR-0150). The surface is the plane of the prepass at the pixel of the step's end: through
// the pixel center's world position, with its normal. The step hits it if the end is behind
// the plane, the start in front of it (within COLLISION_THICKNESS) and the particle moves into
// it. The plane, rather than the depth along the particle's own ray, keeps the test exact on
// flat surfaces whatever the resolution and the angle they are seen at, and lets particles pass
// behind foreground objects. The particle goes back to where its step crossed the plane,
// COLLISION_OFFSET in front, with the velocity into the surface reflected by the restitution and
// the rest slowed by the friction.
fn collide(start: vec3<f32>, m: Motion, restitution: f32, friction: f32) -> Motion {
    let clip = frame.view_proj * vec4<f32>(m.position, 1.0);
    if clip.w <= frame.ssao.z {
        return m;
    }
    let ndc = clip.xy / clip.w;
    if any(abs(ndc) >= vec2<f32>(1.0)) {
        return m;
    }
    let size = vec2<f32>(textureDimensions(prepass_depth));
    let pixel = vec2<i32>(clamp((ndc * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5)) * size, vec2<f32>(0.0), size - 1.0));
    let depth = textureLoad(prepass_depth, pixel, 0);
    if depth <= 0.0 {
        return m;
    }
    let normal = textureLoad(prepass_normals, pixel, 0);
    if normal.w < 0.5 {
        return m;
    }
    let n = normalize(normal.xyz);
    let center = (vec2<f32>(pixel) + vec2<f32>(0.5)) / size;
    let surface_clip = frame.inv_view_proj * vec4<f32>(center.x * 2.0 - 1.0, 1.0 - center.y * 2.0, depth, 1.0);
    let surface = surface_clip.xyz / surface_clip.w;
    let start_height = dot(start - surface, n);
    let end_height = dot(m.position - surface, n);
    let into = dot(m.velocity, n);
    if start_height < -COLLISION_THICKNESS || end_height >= 0.0 || into >= 0.0 {
        return m;
    }
    let crossing = saturate(start_height / max(start_height - end_height, 1e-6));
    let hit = mix(start, m.position, crossing);
    let below = min(dot(hit - surface, n), 0.0);
    let normal_part = n * into;
    let tangent_part = m.velocity - normal_part;
    return Motion(hit + n * (COLLISION_OFFSET - below), tangent_part * (1.0 - friction) - normal_part * restitution);
}

// `m` after `age` seconds in fixed steps of COLLISION_STEP plus a last partial step, each
// followed by the depth collision.
fn colliding_motion(start: Motion, g: vec3<f32>, k: f32, age: f32, restitution: f32, friction: f32) -> Motion {
    var m = start;
    let steps = u32(floor(age / COLLISION_STEP));
    let terms = drag_terms(k, COLLISION_STEP);
    let decay = exp(-k * COLLISION_STEP);
    for (var s = 0u; s < steps; s++) {
        let previous = m.position;
        m = Motion(m.position + m.velocity * terms.x + g * terms.y, m.velocity * decay + g * terms.x);
        m = collide(previous, m, restitution, friction);
    }
    let previous = m.position;
    m = free_motion(m, g, k, age - f32(steps) * COLLISION_STEP);
    return collide(previous, m, restitution, friction);
}

// Key k (t, value) of a curve stored two keys per vec4.
fn curve_key(keys: array<vec4<f32>, 4>, k: u32) -> vec2<f32> {
    var stored = keys;
    let pair = stored[k / 2u];
    return select(pair.xy, pair.zw, (k & 1u) == 1u);
}

// A piecewise-linear curve of `count` keys at normalized age `t` (Rust: `Curve::sample`).
fn curve_value(keys: array<vec4<f32>, 4>, count: u32, t: f32) -> f32 {
    var previous = curve_key(keys, 0u);
    if t <= previous.x {
        return previous.y;
    }
    for (var k = 1u; k < count; k++) {
        let key = curve_key(keys, k);
        if t <= key.x {
            let span = key.x - previous.x;
            let f = select(1.0, (t - previous.x) / span, span > 0.0);
            return mix(previous.y, key.y, f);
        }
        previous = key;
    }
    return previous.y;
}

// A gradient of `count` keys (t, r, g, b) at normalized age `t` (Rust: `Gradient::sample`).
fn gradient_value(keys: array<vec4<f32>, 8>, count: u32, t: f32) -> vec3<f32> {
    var stored = keys;
    var previous = stored[0];
    if t <= previous.x {
        return previous.yzw;
    }
    for (var k = 1u; k < count; k++) {
        let key = stored[k];
        if t <= key.x {
            let span = key.x - previous.x;
            let f = select(1.0, (t - previous.x) / span, span > 0.0);
            return mix(previous.yzw, key.yzw, f);
        }
        previous = key;
    }
    return previous.yzw;
}

// The light a lit particle at `position` receives (ADR-0151): the indirect irradiance and the
// shadowed sun with full wrap, around a normal facing the camera.
fn particle_light(position: vec3<f32>) -> vec3<f32> {
    let n = normalize(frame.camera_position.xyz - position);
    let ambient = indirect_irradiance(position, n);
    let view_depth = -(frame.view * vec4<f32>(position, 1.0)).z;
    let visibility = sun_visibility(position, n, view_depth);
    let shadow = mix(vec3<f32>(1.0), frame.shadow_style.rgb, frame.shadow_style.a * (1.0 - visibility));
    let wrapped = dot(n, frame.sun_direction.xyz) * 0.5 + 0.5;
    let sun = frame.sun_color.rgb * frame.sun_direction.w * shadow * (wrapped / PI);
    return ambient + sun;
}

// The atlas frame of a particle (Rust: `AtlasAnimation`).
fn atlas_frame(p: EmitterParams, seed: u32, index: u32, age: f32, t: f32) -> u32 {
    let frames = max(p.atlas.x * p.atlas.y, 1u);
    switch p.atlas.z {
        case ATLAS_RANDOM: {
            return min(u32(particle_random(seed, index, STREAM_FRAME) * f32(frames)), frames - 1u);
        }
        case ATLAS_OVER_LIFE: {
            return min(u32(t * f32(frames)), frames - 1u);
        }
        case ATLAS_FPS: {
            return u32(floor(age * p.collision.y)) % frames;
        }
        default: {
            return 0u;
        }
    }
}

@compute @workgroup_size(SIMULATE_WORKGROUP)
fn cs_simulate(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= particle_frame.counts.x {
        return;
    }
    let slot = slots[index];
    let draw = draws[slot.draw];
    let p = emitter_params[draw.info.x];
    let seed = draw.info.y;
    let age = slot.age;
    let t = saturate(age / max(slot.lifetime, 1e-6));
    let rotation = mat3x3<f32>(draw.rotation_0.xyz, draw.rotation_1.xyz, draw.rotation_2.xyz);

    // Birth, in emitter space, then in the world.
    let shape = spawn_shape(p, seed, slot.index);
    let speed = mix(p.motion.x, p.motion.y, particle_random(seed, slot.index, STREAM_SPEED));
    let born = Motion((draw.model * vec4<f32>(shape.position, 1.0)).xyz, rotation * (shape.direction * speed));
    let g = p.gravity.xyz;
    let k = p.motion.z;
    var m: Motion;
    if (p.kinds.w & FLAG_COLLISION) != 0u {
        m = colliding_motion(born, g, k, age, p.spin_soft.w, p.collision.x);
    } else {
        m = free_motion(born, g, k, age);
    }

    // Look over the life.
    let counts = p.atlas.w;
    let size = curve_value(p.size_keys, counts & 0xffu, t)
        * mix(p.size_angle.x, p.size_angle.y, particle_random(seed, slot.index, STREAM_SIZE));
    let opacity = curve_value(p.opacity_keys, (counts >> 8u) & 0xffu, t);
    let color = gradient_value(p.color_keys, (counts >> 16u) & 0xffu, t);
    var radiance = color * p.gravity.w;
    if (p.kinds.w & FLAG_LIT) != 0u {
        radiance += color * particle_light(m.position);
    }
    let angle = mix(p.size_angle.z, p.size_angle.w, particle_random(seed, slot.index, STREAM_ANGLE))
        + mix(p.spin_soft.x, p.spin_soft.y, particle_random(seed, slot.index, STREAM_SPIN)) * age;

    // The axis: the streak behind the head (never past the birth point) or the mesh's spin axis.
    var axis = vec3<f32>(0.0);
    if p.kinds.y == RENDER_STRETCHED {
        let streak = m.velocity * p.motion.w;
        let length_now = length(streak);
        let travelled = distance(m.position, born.position);
        if length_now > 1e-6 {
            axis = -streak * (min(length_now, travelled) / length_now);
        }
    } else if p.kinds.y == RENDER_MESH {
        axis = cone_direction(vec3<f32>(0.0, 0.0, 1.0), -1.0, particle_random(seed, slot.index, STREAM_AXIS_A), particle_random(seed, slot.index, STREAM_AXIS_B));
    }
    let view_depth = -(frame.view * vec4<f32>(m.position, 1.0)).z;
    let frame_index = atlas_frame(p, seed, slot.index, age, t);
    particles[index] = Particle(
        vec4<f32>(m.position, size),
        vec4<f32>(radiance, opacity),
        vec4<f32>(axis, angle),
        vec4<u32>(slot.draw, frame_index, bitcast<u32>(view_depth), 0u),
    );
    order[index] = index;
}

// The sort keys and particle indices of one workgroup.
var<workgroup> sort_keys: array<f32, SORT_SIZE>;
var<workgroup> sort_values: array<u32, SORT_SIZE>;

// Whether element a goes before element b: farther first, then the lower particle index.
fn sorts_before(a: u32, b: u32) -> bool {
    let ka = sort_keys[a];
    let kb = sort_keys[b];
    return ka > kb || (ka == kb && sort_values[a] < sort_values[b]);
}

// One `Alpha` emitter per workgroup: a bitonic sort of the live particles padded to the next
// power of two (at most SORT_SIZE) with sentinels that sort last, deterministic for any input
// (ADR-0151). Every invocation of the group reads the same draw, so the network's size and its
// barriers stay uniform; a pool of 40 smoke puffs sorts 64 elements, not SORT_SIZE.
@compute @workgroup_size(SORT_THREADS)
fn cs_sort(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let draw = draws[sorted_draws[group.x]];
    let first = draw.info.z;
    let count = min(draw.info.w, SORT_SIZE);
    let size = max(2u, 1u << (32u - countLeadingZeros(max(count, 1u) - 1u)));
    for (var e = 0u; e < SORT_SIZE / SORT_THREADS; e++) {
        let i = local + e * SORT_THREADS;
        if i < count {
            sort_keys[i] = bitcast<f32>(particles[first + i].info.z);
            sort_values[i] = first + i;
        } else if i < size {
            sort_keys[i] = -3.0e38;
            sort_values[i] = 0xffffffffu;
        }
    }
    workgroupBarrier();
    for (var k = 2u; k <= size; k = k << 1u) {
        for (var j = k >> 1u; j > 0u; j = j >> 1u) {
            for (var e = 0u; e < SORT_SIZE / SORT_THREADS; e++) {
                let i = local + e * SORT_THREADS;
                let partner = i ^ j;
                if i < size && partner > i {
                    let ascending = (i & k) == 0u;
                    let swap = select(sorts_before(i, partner), sorts_before(partner, i), ascending);
                    if swap {
                        let key = sort_keys[i];
                        sort_keys[i] = sort_keys[partner];
                        sort_keys[partner] = key;
                        let value = sort_values[i];
                        sort_values[i] = sort_values[partner];
                        sort_values[partner] = value;
                    }
                }
            }
            workgroupBarrier();
        }
    }
    for (var e = 0u; e < SORT_SIZE / SORT_THREADS; e++) {
        let i = local + e * SORT_THREADS;
        if i < count {
            order[first + i] = sort_values[i];
        }
    }
}
