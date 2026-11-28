//! Copies from the GPU to the CPU: row padding of texture copies and blocking buffer maps.

use std::sync::mpsc;
use std::time::Duration;

use crate::error::RenderError;

/// Longest wait for the GPU before a readback gives up (lavapipe renders 960x540 frames in
/// well under a second; a stuck driver must not hang CI).
const READBACK_TIMEOUT: Duration = Duration::from_secs(120);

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
pub(crate) fn map_read(
    device: &wgpu::Device,
    submission: wgpu::SubmissionIndex,
    buffers: &[&wgpu::Buffer],
) -> Result<(), RenderError> {
    let (sender, receiver) = mpsc::channel();
    for (index, buffer) in buffers.iter().enumerate() {
        let sender = sender.clone();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            // The receiver outlives the poll below; a send error cannot happen.
            let _ = sender.send((index, result));
        });
    }
    drop(sender);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(READBACK_TIMEOUT),
        })
        .map_err(|err| RenderError::Readback(format!("waiting for the GPU: {err}")))?;
    for _ in buffers {
        match receiver.recv_timeout(Duration::from_secs(1)) {
            Ok((_, Ok(()))) => {}
            Ok((index, Err(err))) => {
                return Err(RenderError::Readback(format!(
                    "mapping buffer {index}: {err}"
                )));
            }
            Err(_) => {
                return Err(RenderError::Readback(
                    "the GPU finished but a buffer was not mapped".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{padded_bytes_per_row, unpad_rows};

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
}
