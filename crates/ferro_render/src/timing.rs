//! GPU pass timings with timestamp queries (design §6), when the adapter supports them.

use crate::error::RenderError;

/// Timestamp queries for up to `passes` render passes (two timestamps each).
#[derive(Debug)]
pub(crate) struct GpuTimer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    passes: u32,
    period_ns: f64,
}

impl GpuTimer {
    /// A timer for `passes` passes, or `None` if the device has no timestamp queries.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, passes: u32) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let count = passes * 2;
        let size = u64::from(count) * wgpu::QUERY_SIZE as u64;
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("pass timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("timestamp resolve"),
            size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("timestamp readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            queries,
            resolve,
            readback,
            passes,
            period_ns: f64::from(queue.get_timestamp_period()),
        })
    }

    /// Timestamp writes of frame pass `pass` made of one render pass (begin and end).
    pub(crate) fn pass_writes(&self, pass: usize) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.part_writes(pass, true, true)
    }

    /// Timestamp writes of one render pass among several that make up frame pass `pass`: the
    /// first writes the beginning (`begin`), the last the end (`end`).
    pub(crate) fn part_writes(
        &self,
        pass: usize,
        begin: bool,
        end: bool,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let pass = u32::try_from(pass)
            .ok()
            .filter(|&pass| pass < self.passes)?;
        (begin || end).then(|| wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: begin.then_some(pass * 2),
            end_of_pass_write_index: end.then_some(pass * 2 + 1),
        })
    }

    /// Timestamp writes of frame pass `pass` made of one compute pass.
    pub(crate) fn compute_writes(
        &self,
        pass: usize,
    ) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        let pass = u32::try_from(pass)
            .ok()
            .filter(|&pass| pass < self.passes)?;
        Some(wgpu::ComputePassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(pass * 2),
            end_of_pass_write_index: Some(pass * 2 + 1),
        })
    }

    /// Records the copy of the timestamps into the readback buffer.
    pub(crate) fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.resolve_query_set(&self.queries, 0..self.passes * 2, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.readback, 0, self.resolve.size());
    }

    /// The readback buffer, to map together with the frame's other readbacks.
    pub(crate) fn readback(&self) -> &wgpu::Buffer {
        &self.readback
    }

    /// Duration of each pass in milliseconds; call once [`Self::readback`] is mapped. The
    /// buffer is unmapped in every case.
    pub(crate) fn read_mapped(&self) -> Result<Vec<f64>, RenderError> {
        let durations = self
            .readback
            .get_mapped_range(..)
            .map(|view| {
                let ticks: Vec<u64> = view
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|bytes| u64::from_le_bytes(*bytes))
                    .collect();
                ticks
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[begin, end]| durations_ms(begin, end, self.period_ns))
                    .collect()
            })
            .map_err(|err| RenderError::Readback(format!("timestamps: {err}")));
        self.readback.unmap();
        durations
    }
}

/// Milliseconds between two timestamps of `period_ns` nanoseconds per tick.
fn durations_ms(begin: u64, end: u64, period_ns: f64) -> f64 {
    end.saturating_sub(begin) as f64 * period_ns / 1.0e6
}

#[cfg(test)]
mod tests {
    use super::durations_ms;

    #[test]
    fn durations_convert_ticks_to_milliseconds() {
        assert_eq!(durations_ms(1_000, 3_000_000, 1.0), 2.999);
        assert_eq!(durations_ms(10, 20, 1.0e5), 1.0);
        assert_eq!(durations_ms(20, 10, 1.0), 0.0, "never negative");
    }
}
