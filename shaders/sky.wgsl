// Sky pass: the background behind the geometry (ADR-0024, ADR-0102), an HDR environment map or
// the procedural gradient. The fullscreen triangle lies on the far plane and passes the depth
// test (`Equal` against the cleared 0) only where no geometry was drawn, sample by sample.
#include "common.wgsl"
#include "fullscreen.wgsl"
#include "procedural_sky.wgsl"

// The environment's cube map, with its box-filtered mips (ADR-0102).
@group(1) @binding(0) var environment_cube: texture_cube<f32>;
@group(1) @binding(1) var environment_sampler: sampler;

@fragment
fn fs_sky(in: FullscreenOutput) -> @location(0) vec4<f32> {
    // Debug views have a black background (ADR-0021).
    if frame.options.x != DEBUG_VIEW_FINAL {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    // The point of this pixel on the near plane (reverse-Z depth 1), seen from the camera.
    let near = frame.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let direction = normalize(near.xyz / near.w - frame.camera_position.xyz);
    if frame.features.x == 1u {
        let map = textureSample(environment_cube, environment_sampler, environment_direction(direction));
        return vec4<f32>(map.rgb * frame.environment.x, 1.0);
    }
    let sky = procedural_sky(direction, frame.sky_zenith.rgb, frame.sky_horizon.rgb, frame.sky_ground.rgb);
    return vec4<f32>(sky, 1.0);
}
