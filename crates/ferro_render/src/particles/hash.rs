//! The integer hash behind every random number of the particles (ADR-0150): PCG (Jarzynski and
//! Olano, "Hash Functions for GPU Rendering", 2020) of the emitter seed, the spawn index and an
//! attribute stream. Mirrors `pcg` and `particle_random` of `shaders/particle_data.wgsl`; no
//! floating-point state, so the CPU and the GPU draw the same values.

/// Random stream of each particle attribute (WGSL `STREAM_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the GPU draws these streams; tests mirror them on the CPU"
    )
)]
pub(crate) enum Stream {
    /// Lifetime (drawn on the CPU).
    Lifetime = 0,
    /// Initial speed.
    Speed = 1,
    /// First and second numbers of the direction.
    DirectionA = 2,
    DirectionB = 3,
    /// Numbers of the position in the shape.
    PositionA = 4,
    PositionB = 5,
    PositionC = 6,
    /// Size multiplier.
    Size = 7,
    /// Initial angle.
    Angle = 8,
    /// Angular speed.
    Spin = 9,
    /// Atlas frame of `Random`.
    Frame = 10,
    /// Rotation axis of mesh particles.
    AxisA = 11,
    AxisB = 12,
}

/// One round of the PCG hash.
pub(crate) fn pcg(value: u32) -> u32 {
    let state = value.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

/// The hash of particle `index` of the emitter with `seed` in `stream`.
pub(crate) fn particle_hash(seed: u32, index: u32, stream: Stream) -> u32 {
    pcg(pcg(seed ^ pcg(index)) ^ stream as u32)
}

/// A number in `[0, 1)` from the 24 high bits of a hash: exact in `f32` on every device.
pub(crate) fn unit(hash: u32) -> f32 {
    (hash >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// The number of particle `index` in `stream`, in `[0, 1)`.
pub(crate) fn particle_random(seed: u32, index: u32, stream: Stream) -> f32 {
    unit(particle_hash(seed, index, stream))
}

/// The seed of emitter `emitter` of an effect whose file gives it `file_seed`, in an instance
/// seeded with `instance_seed`.
pub(crate) fn emitter_seed(instance_seed: u32, file_seed: u32, emitter: u32) -> u32 {
    pcg(instance_seed ^ pcg(file_seed ^ pcg(emitter)))
}

#[cfg(test)]
mod tests {
    use super::{Stream, emitter_seed, particle_random, pcg, unit};

    #[test]
    fn the_hash_matches_the_reference_values() {
        // Values of the reference implementation (pcg_hash of Jarzynski and Olano).
        assert_eq!(pcg(0), 129_708_002);
        assert_eq!(pcg(1), 2_831_084_092);
        assert_ne!(pcg(2), pcg(3));
    }

    #[test]
    fn units_stay_below_one_and_streams_differ() {
        assert_eq!(unit(0), 0.0);
        assert!(unit(u32::MAX) < 1.0);
        assert_eq!(unit(u32::MAX), 16_777_215.0 / 16_777_216.0);
        let a = particle_random(7, 3, Stream::Speed);
        let b = particle_random(7, 3, Stream::Size);
        let c = particle_random(7, 4, Stream::Speed);
        assert!(a != b && a != c);
        assert_eq!(a, particle_random(7, 3, Stream::Speed), "a pure function");
        assert_ne!(emitter_seed(1, 0, 0), emitter_seed(1, 0, 1));
        assert_ne!(emitter_seed(1, 0, 0), emitter_seed(2, 0, 0));
        assert_ne!(emitter_seed(1, 0, 0), emitter_seed(1, 5, 0));
    }

    #[test]
    fn numbers_cover_the_unit_interval_evenly() {
        let mut buckets = [0_u32; 10];
        for index in 0..10_000 {
            let u = particle_random(42, index, Stream::Lifetime);
            buckets[(u * 10.0) as usize] += 1;
        }
        assert!(
            buckets.iter().all(|&b| (900..1100).contains(&b)),
            "{buckets:?}"
        );
    }
}
