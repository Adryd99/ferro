// Sky pass: a procedural gradient behind the geometry (ADR-0024). The fullscreen triangle lies
// on the far plane and passes the depth test (`Equal` against the cleared 0) only where no
// geometry was drawn, sample by sample.
#include "common.wgsl"
#include "fullscreen.wgsl"

// Linear radiance seen along the unit world-space `direction`. Above the horizon the color
// moves from the horizon to the zenith, quickly near the horizon like a clear sky; below it,
// it reaches the ground color within about 6 degrees.
fn sky_radiance(direction: vec3<f32>) -> vec3<f32> {
    let from_zenith = 1.0 - clamp(direction.y, 0.0, 1.0);
    let height = 1.0 - from_zenith * from_zenith * from_zenith;
    let above = mix(frame.sky_horizon.rgb, frame.sky_zenith.rgb, height);
    let depth = smoothstep(0.0, 0.1, -direction.y);
    let below = mix(frame.sky_horizon.rgb, frame.sky_ground.rgb, depth);
    return select(above, below, direction.y < 0.0);
}

@fragment
fn fs_sky(in: FullscreenOutput) -> @location(0) vec4<f32> {
    // Debug views have a black background (ADR-0021).
    if frame.options.x != DEBUG_VIEW_FINAL {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    // The point of this pixel on the near plane (reverse-Z depth 1), seen from the camera.
    let near = frame.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let direction = normalize(near.xyz / near.w - frame.camera_position.xyz);
    return vec4<f32>(sky_radiance(direction), 1.0);
}
