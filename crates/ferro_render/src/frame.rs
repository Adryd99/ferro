//! The per-frame uniform shared by every pass (group 0, ADR-0021): camera, sun, sky, shadow
//! cascades (ADR-0029), cluster parameters (ADR-0100) and options.

use bytemuck::{Pod, Zeroable};

use crate::cascades::Cascade;
use crate::passes::light_culling::CLUSTER_Z;
use crate::scene::RenderScene;
use crate::settings::{MAX_CASCADES, RenderSettings};

/// GPU mirror of the WGSL `Frame` struct (688 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    view: [[f32; 4]; 4],
    shadow_view_proj: [[[f32; 4]; 4]; 4],
    camera_position: [f32; 4],
    sun_direction: [f32; 4],
    sun_color: [f32; 4],
    ambient: [f32; 4],
    sky_zenith: [f32; 4],
    sky_horizon: [f32; 4],
    sky_ground: [f32; 4],
    viewport: [f32; 4],
    post: [f32; 4],
    shadow_texel: [f32; 4],
    shadow_bias: [f32; 4],
    shadow_params: [f32; 4],
    shadow_style: [f32; 4],
    clusters: [f32; 4],
    options: [u32; 4],
}

/// `rgb` extended with a zero fourth component.
fn rgb0([r, g, b]: [f32; 3]) -> [f32; 4] {
    [r, g, b, 0.0]
}

/// What the frame uniform needs besides the scene and the settings.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameInputs<'a> {
    pub width: u32,
    pub height: u32,
    /// Cascades of the frame (empty without shadows).
    pub cascades: &'a [Cascade],
    /// Local lights sent to the GPU.
    pub light_count: u32,
}

impl FrameUniform {
    /// Uniform data for drawing `scene` into a `width` x `height` target.
    pub(crate) fn new(scene: &RenderScene, settings: &RenderSettings, inputs: FrameInputs) -> Self {
        let (w, h) = (inputs.width as f32, inputs.height as f32);
        let camera = &scene.camera;
        let view = camera.view_matrix();
        let projection = camera.projection_matrix(w / h);
        let view_proj = projection * view;
        let to_sun = scene.sun.to_sun();
        let ambient = scene.ambient.color.map(|c| c * scene.ambient.intensity);
        let [zenith, horizon, ground] = scene.sky.radiances();
        let eye = camera.transform.translation;
        let shadows = &settings.shadows;

        let mut shadow_view_proj = [[[0.0; 4]; 4]; MAX_CASCADES as usize];
        let mut shadow_texel = [0.0; 4];
        let mut shadow_bias = [0.0; 4];
        for (index, cascade) in inputs
            .cascades
            .iter()
            .enumerate()
            .take(MAX_CASCADES as usize)
        {
            shadow_view_proj[index] = cascade.view_proj.to_cols_array_2d();
            shadow_texel[index] = cascade.texel;
            shadow_bias[index] = cascade.depth_bias(shadows.depth_bias);
        }
        let cascade_count = u32::try_from(inputs.cascades.len())
            .unwrap_or(MAX_CASCADES)
            .min(MAX_CASCADES);
        let [sr, sg, sb] = shadows.color;

        // Slice k of the clusters starts at near * (far / near)^(k / 24): the fragment finds it
        // with floor(log2(d) * scale + bias).
        let ratio = (camera.far / camera.near).log2();
        let slices = CLUSTER_Z as f32;
        let slice_scale = slices / ratio;
        let slice_bias = -slices * camera.near.log2() / ratio;

        Self {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            shadow_view_proj,
            camera_position: [eye.x, eye.y, eye.z, 1.0],
            sun_direction: [to_sun.x, to_sun.y, to_sun.z, scene.sun.intensity],
            sun_color: rgb0(scene.sun.color),
            ambient: rgb0(ambient),
            sky_zenith: rgb0(zenith),
            sky_horizon: rgb0(horizon),
            sky_ground: rgb0(ground),
            viewport: [w, h, 1.0 / w, 1.0 / h],
            post: [settings.exposure_scale(), 0.0, 0.0, 0.0],
            shadow_texel,
            shadow_bias,
            shadow_params: [
                shadows.normal_bias,
                shadows.softness,
                1.0 / shadows.resolution as f32,
                shadows.distance.min(camera.far),
            ],
            shadow_style: [sr, sg, sb, shadows.intensity],
            clusters: [
                slice_scale,
                slice_bias,
                projection.x_axis.x,
                projection.y_axis.y,
            ],
            options: [
                settings.debug_view.shader_value(),
                settings.tonemapper.shader_value(),
                cascade_count,
                inputs.light_count,
            ],
        }
    }
}

#[cfg(test)]
impl FrameUniform {
    /// Every field with its byte offset, in declaration order: the layout test compares them
    /// with the members of the WGSL `Frame` struct (ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("view_proj", offset_of!(Self, view_proj)),
            ("inv_view_proj", offset_of!(Self, inv_view_proj)),
            ("view", offset_of!(Self, view)),
            ("shadow_view_proj", offset_of!(Self, shadow_view_proj)),
            ("camera_position", offset_of!(Self, camera_position)),
            ("sun_direction", offset_of!(Self, sun_direction)),
            ("sun_color", offset_of!(Self, sun_color)),
            ("ambient", offset_of!(Self, ambient)),
            ("sky_zenith", offset_of!(Self, sky_zenith)),
            ("sky_horizon", offset_of!(Self, sky_horizon)),
            ("sky_ground", offset_of!(Self, sky_ground)),
            ("viewport", offset_of!(Self, viewport)),
            ("post", offset_of!(Self, post)),
            ("shadow_texel", offset_of!(Self, shadow_texel)),
            ("shadow_bias", offset_of!(Self, shadow_bias)),
            ("shadow_params", offset_of!(Self, shadow_params)),
            ("shadow_style", offset_of!(Self, shadow_style)),
            ("clusters", offset_of!(Self, clusters)),
            ("options", offset_of!(Self, options)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Vec3};

    use super::{FrameInputs, FrameUniform};
    use crate::cascades;
    use crate::passes::light_culling::CLUSTER_Z;
    use crate::scene::RenderScene;
    use crate::settings::{DebugView, RenderSettings, ShadowSettings, Tonemapper};

    fn inputs(width: u32, height: u32) -> FrameInputs<'static> {
        FrameInputs {
            width,
            height,
            cascades: &[],
            light_count: 0,
        }
    }

    #[test]
    fn frame_uniform_is_688_bytes() {
        assert_eq!(size_of::<FrameUniform>(), 688);
    }

    #[test]
    fn frame_uniform_carries_camera_lights_sky_and_options() {
        let mut scene = RenderScene::default();
        scene.sky.intensity = 2.0;
        let settings = RenderSettings {
            tonemapper: Tonemapper::AcesFitted,
            exposure_ev: -1.0,
            ..RenderSettings::with_view(DebugView::Normals)
        };
        let uniform = FrameUniform::new(&scene, &settings, inputs(320, 180));
        assert_eq!(uniform.viewport, [320.0, 180.0, 1.0 / 320.0, 1.0 / 180.0]);
        assert_eq!(uniform.options, [2, 2, 0, 0]);
        assert_eq!(uniform.post[0], 0.5);
        let [r, g, b] = scene.sky.zenith.map(|c| c * 2.0);
        assert_eq!(uniform.sky_zenith, [r, g, b, 0.0]);
        assert_eq!(uniform.sky_ground[..3], scene.sky.ground.map(|c| c * 2.0));
        let to_sun = Vec3::from_slice(&uniform.sun_direction[..3]);
        assert!((to_sun.length() - 1.0).abs() < 1e-5 && to_sun.y > 0.0);
        assert_eq!(uniform.sun_direction[3], scene.sun.intensity);
        let product = Mat4::from_cols_array_2d(&uniform.view_proj)
            * Mat4::from_cols_array_2d(&uniform.inv_view_proj);
        assert!(product.abs_diff_eq(Mat4::IDENTITY, 1e-4));
        assert_eq!(
            Mat4::from_cols_array_2d(&uniform.view),
            scene.camera.view_matrix()
        );
    }

    #[test]
    fn cluster_slices_span_near_to_far_exponentially() {
        let scene = RenderScene::default();
        let uniform = FrameUniform::new(&scene, &RenderSettings::default(), inputs(16, 9));
        let [scale, bias, ..] = uniform.clusters;
        let slice = |d: f32| d.log2() * scale + bias;
        let camera = scene.camera;
        assert!(slice(camera.near).abs() < 1e-3, "near starts slice 0");
        assert!((slice(camera.far) - CLUSTER_Z as f32).abs() < 1e-3);
        // Equal ratios of distance give equal numbers of slices.
        let step = slice(2.0) - slice(1.0);
        assert!((slice(8.0) - slice(4.0) - step).abs() < 1e-3);
        let projection = camera.projection_matrix(16.0 / 9.0);
        assert_eq!(uniform.clusters[2], projection.x_axis.x);
        assert_eq!(uniform.clusters[3], projection.y_axis.y);
    }

    #[test]
    fn shadow_fields_follow_the_cascades_and_the_style() {
        let scene = RenderScene::default();
        let settings = RenderSettings {
            shadows: ShadowSettings {
                cascades: 3,
                color: [0.1, 0.2, 0.3],
                intensity: 0.75,
                ..ShadowSettings::default()
            },
            ..RenderSettings::default()
        };
        let cascades = cascades::build(
            &scene.camera,
            2.0,
            scene.sun.direction,
            &settings.shadows,
            &[],
        );
        let uniform = FrameUniform::new(
            &scene,
            &settings,
            FrameInputs {
                width: 200,
                height: 100,
                cascades: &cascades,
                light_count: 7,
            },
        );
        assert_eq!(uniform.options[2..], [3, 7]);
        assert_eq!(uniform.shadow_style, [0.1, 0.2, 0.3, 0.75]);
        assert_eq!(
            uniform.shadow_texel[..3],
            cascades.iter().map(|c| c.texel).collect::<Vec<_>>()[..]
        );
        assert_eq!(uniform.shadow_texel[3], 0.0, "unused cascade");
        assert_eq!(uniform.shadow_params[2], 1.0 / 2048.0);
        assert_eq!(
            Mat4::from_cols_array_2d(&uniform.shadow_view_proj[1]),
            cascades[1].view_proj
        );
    }
}
