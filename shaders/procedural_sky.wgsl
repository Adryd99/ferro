// The procedural sky gradient (ADR-0024), shared by the sky pass and its environment bake
// (ADR-0102). No bindings: included with `#include "procedural_sky.wgsl"`.

// Linear radiance seen along the unit `direction`. Above the horizon the color moves from the
// horizon to the zenith, quickly near the horizon like a clear sky; below it, it reaches the
// ground color within about 6 degrees.
fn procedural_sky(direction: vec3<f32>, zenith: vec3<f32>, horizon: vec3<f32>, ground: vec3<f32>) -> vec3<f32> {
    let from_zenith = 1.0 - clamp(direction.y, 0.0, 1.0);
    let height = 1.0 - from_zenith * from_zenith * from_zenith;
    let above = mix(horizon, zenith, height);
    let depth = smoothstep(0.0, 0.1, -direction.y);
    let below = mix(horizon, ground, depth);
    return select(above, below, direction.y < 0.0);
}
