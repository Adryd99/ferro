//! Mixer buses (design §8) and volume units (ADR-0060).
//!
//! Every volume in Ferro is a **linear amplitude gain**: `1.0` leaves a sound unchanged, `0.5` is
//! about -6 dB, `0.0` is silence. Decibels appear only where a backend needs them
//! ([`gain_to_db`]).

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Largest accepted linear gain (+12 dB): larger values are almost always a unit mistake, such
/// as a percentage written instead of a gain.
pub const MAX_GAIN: f32 = 4.0;

/// Gains at or below this value are silent (-60 dB, the silence threshold of kira).
pub const SILENT_GAIN: f32 = 0.001;

/// A mixer bus. Sounds play on [`Bus::Sfx`], [`Bus::Music`] or [`Bus::Voice`]; [`Bus::Master`]
/// is the parent of the three and scales everything.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
pub enum Bus {
    /// Parent of every other bus; no sound plays on it directly.
    Master,
    /// Sound effects: weapons, impacts, footsteps, interface (the default).
    #[default]
    Sfx,
    /// Music.
    Music,
    /// Voice lines and announcer.
    Voice,
}

impl Bus {
    /// Every bus, master first.
    pub const ALL: [Self; 4] = [Self::Master, Self::Sfx, Self::Music, Self::Voice];

    /// Name as written in RON and JSON (`Sfx`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Master => "Master",
            Self::Sfx => "Sfx",
            Self::Music => "Music",
            Self::Voice => "Voice",
        }
    }
}

impl fmt::Display for Bus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Linear volume of every bus, e.g. the volume sliders of a settings menu.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BusVolumes {
    /// Master volume, applied on top of the other three.
    pub master: f32,
    /// Sound effects.
    pub sfx: f32,
    /// Music.
    pub music: f32,
    /// Voice.
    pub voice: f32,
}

impl Default for BusVolumes {
    fn default() -> Self {
        Self {
            master: 1.0,
            sfx: 1.0,
            music: 1.0,
            voice: 1.0,
        }
    }
}

impl BusVolumes {
    /// Volume of `bus`.
    pub fn get(&self, bus: Bus) -> f32 {
        match bus {
            Bus::Master => self.master,
            Bus::Sfx => self.sfx,
            Bus::Music => self.music,
            Bus::Voice => self.voice,
        }
    }

    /// Sets the volume of `bus`.
    pub fn set(&mut self, bus: Bus, volume: f32) {
        match bus {
            Bus::Master => self.master = volume,
            Bus::Sfx => self.sfx = volume,
            Bus::Music => self.music = volume,
            Bus::Voice => self.voice = volume,
        }
    }
}

/// True for a finite gain in `[0, MAX_GAIN]`.
pub(crate) fn is_valid_gain(gain: f32) -> bool {
    gain.is_finite() && (0.0..=MAX_GAIN).contains(&gain)
}

/// Converts a linear gain to decibels (`20·log10(gain)`); gains at or below [`SILENT_GAIN`]
/// give -60 dB, which backends treat as silence.
pub fn gain_to_db(gain: f32) -> f32 {
    if gain > SILENT_GAIN {
        20.0 * gain.log10()
    } else {
        -60.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Bus, BusVolumes, gain_to_db, is_valid_gain};

    #[test]
    fn bus_names_match_their_serialized_form() {
        for bus in Bus::ALL {
            let json = serde_json::to_string(&bus).expect("serialize");
            assert_eq!(json, format!("\"{}\"", bus.name()));
            assert_eq!(bus.to_string(), bus.name());
        }
        assert_eq!(Bus::default(), Bus::Sfx);
    }

    #[test]
    fn volumes_are_per_bus_and_default_to_unity() {
        let mut volumes = BusVolumes::default();
        assert!(Bus::ALL.iter().all(|&bus| volumes.get(bus) == 1.0));
        volumes.set(Bus::Music, 0.25);
        assert_eq!(volumes.get(Bus::Music), 0.25);
        assert_eq!(volumes.get(Bus::Sfx), 1.0);
        let partial: BusVolumes = serde_json::from_str(r#"{"music": 0.5}"#).expect("partial");
        assert_eq!(partial.music, 0.5);
        assert_eq!(partial.master, 1.0);
    }

    #[test]
    fn gains_convert_to_decibels() {
        assert_eq!(gain_to_db(1.0), 0.0);
        assert!((gain_to_db(0.5) - -6.0206).abs() < 1e-3);
        assert!((gain_to_db(4.0) - 12.0412).abs() < 1e-3);
        assert_eq!(gain_to_db(0.0), -60.0);
        assert_eq!(gain_to_db(0.0005), -60.0);
        assert!(is_valid_gain(0.0) && is_valid_gain(4.0));
        assert!(!is_valid_gain(-0.1) && !is_valid_gain(4.5) && !is_valid_gain(f32::NAN));
    }
}
