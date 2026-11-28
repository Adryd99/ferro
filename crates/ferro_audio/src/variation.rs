//! Seeded random variation of every play (design §8, ADR-0061).
//!
//! Every random value is a stable `xxh3_64` hash of who plays what and when, never the next
//! number of a shared generator: adding or removing an unrelated sound cannot change the pitch
//! of a shot. The byte layout below is a contract; changing it changes every recorded log.

use ferro_core::Tick;
use xxhash_rust::xxh3::{xxh3_64, xxh3_64_with_seed};

use crate::definition::SoundDef;
use crate::event::EmitterId;

/// Stream of the variation file choice.
const FILE_STREAM: u8 = 0;
/// Stream of the volume draw.
const VOLUME_STREAM: u8 = 1;
/// Stream of the pitch draw.
const PITCH_STREAM: u8 = 2;

/// Stable 64-bit key of a sound id (`xxh3_64` of its UTF-8 bytes).
pub fn sound_key(id: &str) -> u64 {
    xxh3_64(id.as_bytes())
}

/// Everything a play's variation is derived from, besides the seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VariationKey {
    /// Tick of the play.
    pub tick: Tick,
    /// Entity that plays the sound, if any.
    pub emitter: Option<EmitterId>,
    /// [`sound_key`] of the sound id.
    pub sound: u64,
    /// How many times the same emitter already played the same sound in this tick.
    pub play_index: u32,
}

impl VariationKey {
    /// The 30 hashed bytes, little-endian: tick, emitter flag, emitter id, sound key, play index,
    /// stream.
    fn bytes(&self, stream: u8) -> [u8; 30] {
        let mut bytes = [0; 30];
        bytes[0..8].copy_from_slice(&self.tick.0.to_le_bytes());
        bytes[8] = u8::from(self.emitter.is_some());
        let emitter = self.emitter.map_or(0, |emitter| emitter.0);
        bytes[9..17].copy_from_slice(&emitter.to_le_bytes());
        bytes[17..25].copy_from_slice(&self.sound.to_le_bytes());
        bytes[25..29].copy_from_slice(&self.play_index.to_le_bytes());
        bytes[29] = stream;
        bytes
    }

    /// The raw 64-bit draw of `stream` (0 file, 1 volume, 2 pitch) for this key.
    pub(crate) fn hash(&self, seed: u64, stream: u8) -> u64 {
        xxh3_64_with_seed(&self.bytes(stream), seed)
    }
}

/// Maps a hash to `[0, 1)` with its top 24 bits, exactly representable in `f32`.
pub fn unit_interval(hash: u64) -> f32 {
    (hash >> 40) as f32 / (1u32 << 24) as f32
}

/// The random choices of one play.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variation {
    /// Index into [`SoundDef::files`].
    pub file: usize,
    /// Linear gain drawn from [`SoundDef::volume`].
    pub volume: f32,
    /// Playback-rate factor drawn from [`SoundDef::pitch`].
    pub pitch: f32,
}

impl Variation {
    /// Draws the variation of `def` for `key` with the audio `seed`.
    pub fn draw(def: &SoundDef, seed: u64, key: &VariationKey) -> Self {
        let files = u64::try_from(def.files.len()).unwrap_or(u64::MAX).max(1);
        let file = usize::try_from(key.hash(seed, FILE_STREAM) % files).unwrap_or(0);
        Self {
            file,
            volume: def
                .volume
                .lerp(unit_interval(key.hash(seed, VOLUME_STREAM))),
            pitch: def.pitch.lerp(unit_interval(key.hash(seed, PITCH_STREAM))),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, Tick};
    use xxhash_rust::xxh3::xxh3_64;

    use super::{Variation, VariationKey, sound_key, unit_interval};
    use crate::definition::{SoundDef, ValueRange};
    use crate::event::EmitterId;

    fn def() -> SoundDef {
        let file = |name: &str| AssetPath::parse(name).expect("valid");
        SoundDef {
            files: vec![file("a.wav"), file("b.wav"), file("c.wav"), file("d.wav")],
            volume: ValueRange { min: 0.5, max: 1.0 },
            pitch: ValueRange { min: 0.9, max: 1.1 },
            ..SoundDef::new(file("a.wav"))
        }
    }

    fn key(tick: u64, emitter: Option<u64>, play_index: u32) -> VariationKey {
        VariationKey {
            tick: Tick(tick),
            emitter: emitter.map(EmitterId),
            sound: sound_key("sounds/shot.ron"),
            play_index,
        }
    }

    #[test]
    fn uses_the_standard_xxh3() {
        // Reference vector of XXH3_64bits("") from the xxHash specification.
        assert_eq!(xxh3_64(b""), 0x2D06_8005_38D3_94C2);
    }

    #[test]
    fn the_hash_scheme_is_stable() {
        // Pinned values: if these change, every recorded event log changes (ADR-0061).
        let k = key(120, Some(7), 0);
        assert_eq!(sound_key("sounds/shot.ron"), 0xD9B9_10B2_10D0_424C);
        assert_eq!(k.hash(42, 0), 0xCEF9_1B33_9D74_784D);
        let v = Variation::draw(&def(), 42, &k);
        assert_eq!((v.file, v.volume, v.pitch), (1, 0.724_281_8, 0.919_871_6));
    }

    #[test]
    fn same_inputs_give_the_same_variation() {
        let a = Variation::draw(&def(), 42, &key(120, Some(7), 0));
        let b = Variation::draw(&def(), 42, &key(120, Some(7), 0));
        assert_eq!(a, b);
    }

    #[test]
    fn every_input_changes_the_draw() {
        let base = key(120, Some(7), 0);
        let others = [
            key(121, Some(7), 0),
            key(120, Some(8), 0),
            key(120, None, 0),
            key(120, Some(7), 1),
            VariationKey {
                sound: sound_key("sounds/hit.ron"),
                ..base
            },
        ];
        for other in others {
            assert_ne!(base.hash(42, 1), other.hash(42, 1), "{other:?}");
        }
        assert_ne!(base.hash(42, 1), base.hash(43, 1), "seed");
        assert_ne!(base.hash(42, 1), base.hash(42, 2), "stream");
        // No emitter is not the same as emitter 0.
        assert_ne!(key(5, None, 0).hash(1, 0), key(5, Some(0), 0).hash(1, 0));
    }

    #[test]
    fn draws_stay_in_range_and_cover_every_file() {
        let def = def();
        let mut used = [false; 4];
        let mut volume_sum = 0.0f64;
        let count = 4000;
        for tick in 0..count {
            let v = Variation::draw(&def, 7, &key(tick, Some(1), 0));
            used[v.file] = true;
            assert!((0.5..1.0).contains(&v.volume), "{v:?}");
            assert!((0.9..1.1).contains(&v.pitch), "{v:?}");
            volume_sum += f64::from(v.volume);
        }
        assert!(used.iter().all(|&u| u), "{used:?}");
        let mean = volume_sum / count as f64;
        assert!((mean - 0.75).abs() < 0.01, "mean volume {mean}");
    }

    #[test]
    fn fixed_ranges_give_exact_values() {
        let def = SoundDef {
            volume: ValueRange::fixed(0.8),
            pitch: ValueRange::fixed(1.0),
            ..def()
        };
        let v = Variation::draw(&def, 3, &key(9, None, 0));
        assert_eq!((v.volume, v.pitch), (0.8, 1.0));
    }

    #[test]
    fn unit_interval_spans_zero_to_almost_one() {
        assert_eq!(unit_interval(0), 0.0);
        assert_eq!(unit_interval(u64::MAX), 1.0 - 1.0 / 16_777_216.0);
        assert!(unit_interval(u64::MAX) < 1.0);
    }
}
