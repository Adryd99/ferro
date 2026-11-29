// Particle effects (ADR-0150, ADR-0151): the GPU records shared by the simulation and the draw
// shaders, their constants and the integer hash of the random numbers. No bindings: included
// with `#include "particle_data.wgsl"`. Every struct has a Rust mirror (`particles::gpu`) and
// every constant a Rust twin; unit tests compare them (ADR-0021).

// Emission shapes (Rust: `Shape`).
const SHAPE_POINT: u32 = 0u;
const SHAPE_SPHERE: u32 = 1u;
const SHAPE_CONE: u32 = 2u;
const SHAPE_BOX: u32 = 3u;
// Render modes (Rust: `RenderMode`).
const RENDER_BILLBOARD: u32 = 0u;
const RENDER_STRETCHED: u32 = 1u;
const RENDER_MESH: u32 = 2u;
// Blend modes (Rust: `Blend`).
const BLEND_ALPHA: u32 = 0u;
const BLEND_ADDITIVE: u32 = 1u;
// Bits of `EmitterParams.kinds.w`.
const FLAG_LIT: u32 = 1u;
const FLAG_COLLISION: u32 = 2u;
// Atlas animations (Rust: `AtlasAnimation`).
const ATLAS_STILL: u32 = 0u;
const ATLAS_RANDOM: u32 = 1u;
const ATLAS_OVER_LIFE: u32 = 2u;
const ATLAS_FPS: u32 = 3u;
// Random streams of the particle attributes (Rust: `Stream`; 0 is the lifetime, drawn on the
// CPU).
const STREAM_SPEED: u32 = 1u;
const STREAM_DIRECTION_A: u32 = 2u;
const STREAM_DIRECTION_B: u32 = 3u;
const STREAM_POSITION_A: u32 = 4u;
const STREAM_POSITION_B: u32 = 5u;
const STREAM_POSITION_C: u32 = 6u;
const STREAM_SIZE: u32 = 7u;
const STREAM_ANGLE: u32 = 8u;
const STREAM_SPIN: u32 = 9u;
const STREAM_FRAME: u32 = 10u;
const STREAM_AXIS_A: u32 = 11u;
const STREAM_AXIS_B: u32 = 12u;
// Most keys of a curve (Rust: `MAX_CURVE_KEYS`).
const MAX_CURVE_KEYS: u32 = 8u;
// Fixed step of colliding particles in seconds, 1/128 (Rust: `COLLISION_STEP`).
const COLLISION_STEP: f32 = 0.0078125;
// Particles sorted by one workgroup, the pool limit of `Alpha` emitters (Rust:
// `MAX_SORTED_PARTICLES`).
const SORT_SIZE: u32 = 1024u;

// The parameters of one emitter of an effect, uploaded once (Rust: `GpuEmitterParams`).
struct EmitterParams {
    // x: shape (SHAPE_*); y: render mode (RENDER_*); z: blend (BLEND_*); w: flags (FLAG_*).
    kinds: vec4<u32>,
    // xyz: unit axis of cones and boxes; w: cosine of their half angle (-1 for points and
    // spheres: every direction).
    shape_axis: vec4<f32>,
    // xyz: half extents of a box; x: radius of a sphere or a cone's disc; w: unused.
    shape_size: vec4<f32>,
    // x, y: speed range in m/s; z: linear drag in 1/s; w: stretch in seconds of motion.
    motion: vec4<f32>,
    // xyz: acceleration in m/s² (world); w: emission multiplier.
    gravity: vec4<f32>,
    // x, y: size multiplier range; z, w: initial angle range in radians.
    size_angle: vec4<f32>,
    // x, y: angular speed range in radians per second; z: soft fade in meters; w: restitution.
    spin_soft: vec4<f32>,
    // x: friction; y: atlas frames per second; zw: unused.
    collision: vec4<f32>,
    // x: atlas columns; y: rows; z: animation (ATLAS_*); w: keys of the size, opacity and color
    // curves, a byte each (size | opacity << 8 | color << 16).
    atlas: vec4<u32>,
    // Keys (t, value) of the size curve, two per vec4.
    size_keys: array<vec4<f32>, 4>,
    // Keys (t, value) of the opacity curve, two per vec4.
    opacity_keys: array<vec4<f32>, 4>,
    // Keys (t, r, g, b) of the color gradient.
    color_keys: array<vec4<f32>, 8>,
}

// One emitter of one instance with live particles this frame (Rust: `GpuEmitterDraw`).
struct EmitterDraw {
    // Emitter to world (positions of the shape).
    model: mat4x4<f32>,
    // Orthonormal rotation of the emitter (directions); w of each column unused.
    rotation_0: vec4<f32>,
    rotation_1: vec4<f32>,
    rotation_2: vec4<f32>,
    // x: index of its `EmitterParams`; y: seed; z: first particle; w: particle count.
    info: vec4<u32>,
}

// A live particle as the CPU lists it (Rust: `GpuParticleSlot`).
struct ParticleSlot {
    // Spawn index (the random numbers' input).
    index: u32,
    // Index of its `EmitterDraw`.
    draw: u32,
    // Seconds since its birth.
    age: f32,
    // Seconds it lives.
    lifetime: f32,
}

// A simulated particle, ready to draw (Rust: `GpuParticle`).
struct Particle {
    // xyz: world position (the head of a streak); w: diameter in meters.
    position_size: vec4<f32>,
    // rgb: linear radiance (light and emission); a: opacity.
    color: vec4<f32>,
    // Stretched: xyz the world vector from the head to the tail. Mesh: xyz the unit rotation
    // axis. w: rotation angle in radians.
    axis_angle: vec4<f32>,
    // x: index of its `EmitterDraw`; y: atlas frame; z: view depth as f32 bits (sort key);
    // w: unused.
    info: vec4<u32>,
}

// Counts of the frame (Rust: `GpuParticleFrame`).
struct ParticleFrame {
    // x: live particles; y: emitter draws; z: sorted draws; w: unused.
    counts: vec4<u32>,
}

// One round of the PCG hash (Jarzynski and Olano, 2020; Rust: `pcg`).
fn pcg(value: u32) -> u32 {
    let state = value * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

// The number of particle `index` of the emitter with `seed` in `stream`, in [0, 1): the 24 high
// bits of the hash times 2^-24 (Rust: `particle_random`).
fn particle_random(seed: u32, index: u32, stream: u32) -> f32 {
    let hash = pcg(pcg(seed ^ pcg(index)) ^ stream);
    return f32(hash >> 8u) * (1.0 / 16777216.0);
}

// The view distance of a reverse-Z depth (ADR-0021): near at depth 1, far at depth 0.
fn linear_view_depth(depth: f32, near: f32, far: f32) -> f32 {
    return near * far / (depth * (far - near) + near);
}
