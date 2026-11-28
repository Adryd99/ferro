//! Copies from the GPU to the CPU: row padding of texture copies and blocking buffer maps.

use std::sync::mpsc;
use std::time::Duration;

use crate::error::RenderError;
use crate::gpu::catch_errors;

/// Longest wait for the GPU before a readback gives up (lavapipe renders 960x540 frames in
/// well under a second; a stuck driver must not hang CI).
const READBACK_TIMEOUT: Duration = Duration::from_secs(120);

/// A buffer to map, with the name errors use for it (`capture image`, `pass timestamps`).
pub(crate) type NamedBuffer<'a> = (&'static str, &'a wgpu::Buffer);

/// Bytes per row of a `width`-pixel RGBA8 copy, padded to wgpu's 256-byte row alignment.
pub(crate) fn padded_bytes_per_row(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// Tight RGBA8 rows from a copy with `padded` bytes per row.
pub(crate) fn unpad_rows(data: &[u8], width: u32, height: u32, padded: u32) -> Vec<u8> {
    let row = width as usize * 4;
    data.chunks_exact(padded as usize)
        .take(height as usize)
        .flat_map(|chunk| &chunk[..row])
        .copied()
        .collect()
}

/// Maps `buffers` for reading after `submission` completes and blocks until they are mapped.
///
/// On failure no buffer is left mapped or waiting for a map, so the next frame can copy into
/// the same buffers again.
pub(crate) fn map_read(
    device: &wgpu::Device,
    submission: wgpu::SubmissionIndex,
    buffers: &[NamedBuffer<'_>],
) -> Result<(), RenderError> {
    let result = map_all(device, submission, buffers);
    if result.is_err() {
        release(device, buffers);
    }
    result
}

fn map_all(
    device: &wgpu::Device,
    submission: wgpu::SubmissionIndex,
    buffers: &[NamedBuffer<'_>],
) -> Result<(), RenderError> {
    let (sender, receiver) = mpsc::channel();
    catch_errors(device, "mapping readback buffers", || {
        for (index, (_, buffer)) in buffers.iter().enumerate() {
            let sender = sender.clone();
            buffer.map_async(wgpu::MapMode::Read, .., move |result| {
                // After a failed readback nobody waits for the result any more.
                let _ = sender.send((index, result));
            });
        }
    })?;
    drop(sender);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(READBACK_TIMEOUT),
        })
        .map_err(|err| RenderError::Readback(format!("waiting for the GPU: {err}")))?;
    let mut mapped = vec![false; buffers.len()];
    for _ in buffers {
        match receiver.recv_timeout(Duration::from_secs(1)) {
            Ok((index, Ok(()))) => mapped[index] = true,
            Ok((index, Err(err))) => {
                return Err(RenderError::Readback(format!(
                    "mapping the {} buffer: {err}",
                    buffers[index].0
                )));
            }
            Err(_) => {
                let missing: Vec<&str> = buffers
                    .iter()
                    .zip(&mapped)
                    .filter(|(_, mapped)| !**mapped)
                    .map(|((name, _), _)| *name)
                    .collect();
                return Err(RenderError::Readback(format!(
                    "the GPU finished but the {} buffer was not mapped",
                    missing.join(" and ")
                )));
            }
        }
    }
    Ok(())
}

/// Unmaps `buffers` after a failed readback: a map still waiting is aborted, a finished one is
/// undone. Unmapping a buffer whose map failed is a wgpu validation error, caught here: there
/// is nothing left to undo.
fn release(device: &wgpu::Device, buffers: &[NamedBuffer<'_>]) {
    for (name, buffer) in buffers {
        if let Err(err) = catch_errors(device, "releasing a readback buffer", || buffer.unmap()) {
            tracing::debug!(buffer = name, %err, "readback buffer was not mapped");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{map_read, padded_bytes_per_row, unpad_rows};
    use crate::test_support;

    #[test]
    fn rows_are_padded_to_256_bytes() {
        assert_eq!(padded_bytes_per_row(64), 256);
        assert_eq!(padded_bytes_per_row(65), 512);
        assert_eq!(padded_bytes_per_row(320), 1280);
        assert_eq!(padded_bytes_per_row(1), 256);
    }

    #[test]
    fn unpadding_keeps_only_pixels() {
        // Two rows of one pixel, each padded to 8 bytes.
        let data = [1, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8, 9, 9, 9, 9];
        assert_eq!(unpad_rows(&data, 1, 2, 8), vec![1, 2, 3, 4, 5, 6, 7, 8]);
    }

    fn readback_buffer(device: &wgpu::Device, label: &str) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: 256,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    #[test]
    fn a_failed_readback_leaves_the_buffers_usable() {
        let Some(gpu) = test_support::gpu() else {
            return;
        };
        let (device, queue) = (gpu.device(), gpu.queue());
        let image = readback_buffer(device, "image");
        let timestamps = readback_buffer(device, "timestamps");
        let buffers = [("capture image", &image), ("pass timestamps", &timestamps)];

        // A map left over from an earlier frame makes the next map of that buffer fail.
        timestamps.map_async(wgpu::MapMode::Read, .., |_| {});
        let err = map_read(device, queue.submit(None), &buffers).expect_err("already mapped");
        assert!(
            err.to_string()
                .contains("mapping the pass timestamps buffer"),
            "{err}"
        );
        // Both buffers were released: the next readback maps them again.
        map_read(device, queue.submit(None), &buffers).expect("readback after a failure");
        for (_, buffer) in buffers {
            buffer.unmap();
        }

        // A buffer that cannot be mapped at all is an error, not a wgpu panic, and releasing it
        // afterwards is harmless.
        timestamps.destroy();
        let err = map_read(device, queue.submit(None), &buffers).expect_err("destroyed");
        assert!(matches!(err, crate::RenderError::Gpu { .. }), "{err}");
        map_read(device, queue.submit(None), &buffers[..1]).expect("the image buffer still maps");
        image.unmap();
    }
}
