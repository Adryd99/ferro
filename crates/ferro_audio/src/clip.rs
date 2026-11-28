//! Decoded audio held in memory.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use kira::Frame;
use kira::sound::static_sound::{StaticSoundData, StaticSoundSettings};

/// Decoded audio: stereo frames at a sample rate. Clones share the samples.
#[derive(Clone, PartialEq)]
pub struct Clip {
    data: StaticSoundData,
}

impl Clip {
    /// A clip from mono samples in `[-1, 1]`, e.g. a generated tone.
    pub fn from_mono(sample_rate: u32, samples: &[f32]) -> Self {
        Self::from_frames(sample_rate, samples.iter().map(|&s| Frame::from_mono(s)))
    }

    /// A clip from stereo frames `[left, right]`.
    pub fn from_stereo(sample_rate: u32, frames: &[[f32; 2]]) -> Self {
        Self::from_frames(sample_rate, frames.iter().map(|&[l, r]| Frame::new(l, r)))
    }

    fn from_frames(sample_rate: u32, frames: impl Iterator<Item = Frame>) -> Self {
        let frames: Arc<[Frame]> = frames.collect();
        Self {
            data: StaticSoundData {
                sample_rate,
                frames,
                settings: StaticSoundSettings::default(),
                slice: None,
            },
        }
    }

    /// Decodes a wav, ogg, flac or mp3 file (mono or stereo) with kira's decoder.
    pub(crate) fn decode_file(path: &Path) -> Result<Self, String> {
        StaticSoundData::from_file(path)
            .map(|data| Self { data })
            .map_err(|err| err.to_string())
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.data.sample_rate
    }

    /// Number of stereo frames.
    pub fn num_frames(&self) -> usize {
        self.data.num_frames()
    }

    /// Length in seconds (0 for a clip without a sample rate).
    pub fn duration(&self) -> f64 {
        if self.data.sample_rate == 0 {
            0.0
        } else {
            self.num_frames() as f64 / f64::from(self.data.sample_rate)
        }
    }

    /// The kira data, for the kira backend.
    #[cfg_attr(not(feature = "audio-device"), expect(dead_code))]
    pub(crate) fn data(&self) -> &StaticSoundData {
        &self.data
    }
}

impl fmt::Debug for Clip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clip")
            .field("sample_rate", &self.sample_rate())
            .field("frames", &self.num_frames())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::Clip;

    #[test]
    fn duration_comes_from_frames_and_rate() {
        let clip = Clip::from_mono(8000, &[0.0; 4000]);
        assert_eq!(clip.num_frames(), 4000);
        assert_eq!(clip.duration(), 0.5);
        let stereo = Clip::from_stereo(48_000, &[[0.1, -0.1]; 480]);
        assert_eq!(stereo.duration(), 0.01);
        assert_eq!(Clip::from_mono(0, &[0.0]).duration(), 0.0);
        assert_eq!(
            format!("{clip:?}"),
            "Clip { sample_rate: 8000, frames: 4000 }"
        );
    }

    #[test]
    fn decoding_reports_missing_and_corrupt_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = Clip::decode_file(&dir.path().join("missing.wav")).expect_err("missing");
        assert!(!missing.is_empty());
        let corrupt = dir.path().join("corrupt.wav");
        std::fs::write(&corrupt, b"definitely not audio").expect("write");
        assert!(Clip::decode_file(&corrupt).is_err());
    }
}
