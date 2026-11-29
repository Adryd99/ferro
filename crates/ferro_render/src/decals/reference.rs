//! A CPU reference of the decal culling (tests): the cluster boxes of ADR-0100 and the face-axis
//! test of `shaders/light_culling.wgsl`, written again from their definitions, to check the
//! cluster records the GPU writes.

use ferro_core::math::Vec3;

use super::gpu::{GpuDecalBounds, MAX_DECALS_PER_CLUSTER};
use crate::passes::light_culling::{CLUSTER_X, CLUSTER_Y, CLUSTER_Z};
use crate::scene::Camera;

/// The view-space box `(low, high)` of the cluster at tile `(x, y)` and slice `z` of `camera`
/// at `aspect`: the tile's corner rays between the slice's distances, the slice `k` starting at
/// `near * (far / near)^(k / 24)`.
pub(crate) fn cluster_box(camera: &Camera, aspect: f32, [x, y, z]: [u32; 3]) -> (Vec3, Vec3) {
    let projection = camera.projection_matrix(aspect);
    let per_meter = (1.0 / projection.x_axis.x, 1.0 / projection.y_axis.y);
    let slice = |k: u32| {
        let ratio = f64::from(camera.far) / f64::from(camera.near);
        (f64::from(camera.near) * ratio.powf(f64::from(k) / f64::from(CLUSTER_Z))) as f32
    };
    let (near, far) = (slice(z), slice(z + 1));
    let ndc = |i: u32, tiles: u32| i as f32 / tiles as f32 * 2.0 - 1.0;
    let corner_a = (ndc(x, CLUSTER_X), -ndc(y + 1, CLUSTER_Y));
    let corner_b = (ndc(x + 1, CLUSTER_X), -ndc(y, CLUSTER_Y));
    let mut low = Vec3::new(f32::MAX, f32::MAX, -far);
    let mut high = Vec3::new(f32::MIN, f32::MIN, -near);
    for (cx, cy) in [corner_a, corner_b] {
        for distance in [near, far] {
            let point = (cx * per_meter.0 * distance, cy * per_meter.1 * distance);
            low.x = low.x.min(point.0);
            low.y = low.y.min(point.1);
            high.x = high.x.max(point.0);
            high.y = high.y.max(point.1);
        }
    }
    (low, high)
}

/// Whether `decal` overlaps the box `low`..`high` by the shader's test, each separating
/// distance scaled by `1 + margin` (a positive margin finds fewer separations).
fn overlaps(decal: &GpuDecalBounds, low: Vec3, high: Vec3, margin: f32) -> bool {
    let [center, half_x, half_y, half_z] = decal.parts();
    let half = (high - low) * 0.5;
    let offset = center - (low + high) * 0.5;
    let separates = |axis: Vec3| {
        let reach = half_x.dot(axis).abs()
            + half_y.dot(axis).abs()
            + half_z.dot(axis).abs()
            + half.dot(axis.abs());
        offset.dot(axis).abs() > reach * (1.0 + margin)
    };
    ![Vec3::X, Vec3::Y, Vec3::Z, half_x, half_y, half_z]
        .into_iter()
        .any(separates)
}

/// What the reference says about a cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Expected {
    /// The record the GPU must hold: the decal indices, newest first.
    Record(Vec<u32>),
    /// A decal lies within the float tolerance of the cluster's boundary: either answer is
    /// right.
    Ambiguous,
}

/// The decal record of cluster `[x, y, z]` for the frame's `decals` (in drawing order): the
/// overlapping decals from the newest, at most [`MAX_DECALS_PER_CLUSTER`].
pub(crate) fn cluster_record(
    decals: &[GpuDecalBounds],
    camera: &Camera,
    aspect: f32,
    cluster: [u32; 3],
) -> Expected {
    let (low, high) = cluster_box(camera, aspect, cluster);
    let mut record = Vec::new();
    for (index, decal) in decals.iter().enumerate().rev() {
        let (inside, outside) = (
            overlaps(decal, low, high, 1e-3),
            overlaps(decal, low, high, -1e-3),
        );
        if inside != outside {
            return Expected::Ambiguous;
        }
        if inside {
            record.push(u32::try_from(index).expect("few decals"));
            if record.len() == MAX_DECALS_PER_CLUSTER as usize {
                break;
            }
        }
    }
    Expected::Record(record)
}
