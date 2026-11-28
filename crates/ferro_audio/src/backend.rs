//! What plays the sounds: the contract between the engine and an output (ADR-0062).
//!
//! The engine decides everything (variation, attenuation, pan, lifetimes) and logs it; a backend
//! only executes. [`NullBackend`](crate::NullBackend) executes nothing and records what it
//! receives; `KiraBackend` (feature `audio-device`) plays through kira.

use std::collections::BTreeMap;

use ferro_core::AssetPath;
use thiserror::Error;

use crate::bus::Bus;
use crate::clip::Clip;
use crate::event::{BusVolumeChanged, SoundHandle, SoundPlayed, SoundStopped};

/// An audio output driven by the engine. Calls arrive in a deterministic order; volumes are
/// linear gains and pans are in `[-1, 1]`.
pub trait AudioBackend: Send + Sync {
    /// Short name for logs and reports (`null`, `kira`).
    fn name(&self) -> &'static str;

    /// Replaces the decoded audio files that [`play`](Self::play) can use.
    fn set_clips(&mut self, clips: &BTreeMap<AssetPath, Clip>) -> Result<(), BackendError>;

    /// Starts the voice described by a `sound_played` record.
    fn play(&mut self, sound: &SoundPlayed) -> Result<(), BackendError>;

    /// Changes the gain and pan of an active voice after its emitter or the listener moved.
    fn update_voice(
        &mut self,
        handle: SoundHandle,
        volume: f32,
        pan: f32,
    ) -> Result<(), BackendError>;

    /// Stops an active voice (with a fade short enough to avoid a click).
    fn stop(&mut self, stop: &SoundStopped) -> Result<(), BackendError>;

    /// Forgets a voice that ended by itself.
    fn release(&mut self, handle: SoundHandle);

    /// Sets the linear volume of a bus.
    fn set_bus_volume(&mut self, change: &BusVolumeChanged) -> Result<(), BackendError>;

    /// Removes and returns the failures the output reported by itself since the last call,
    /// such as a device unplugged or a broken stream (none by default). The engine drains them
    /// in every [`update`](crate::AudioEngine::update).
    fn take_errors(&mut self) -> Vec<BackendError> {
        Vec::new()
    }
}

impl<T: AudioBackend + ?Sized> AudioBackend for Box<T> {
    fn name(&self) -> &'static str {
        (**self).name()
    }

    fn set_clips(&mut self, clips: &BTreeMap<AssetPath, Clip>) -> Result<(), BackendError> {
        (**self).set_clips(clips)
    }

    fn play(&mut self, sound: &SoundPlayed) -> Result<(), BackendError> {
        (**self).play(sound)
    }

    fn update_voice(
        &mut self,
        handle: SoundHandle,
        volume: f32,
        pan: f32,
    ) -> Result<(), BackendError> {
        (**self).update_voice(handle, volume, pan)
    }

    fn stop(&mut self, stop: &SoundStopped) -> Result<(), BackendError> {
        (**self).stop(stop)
    }

    fn release(&mut self, handle: SoundHandle) {
        (**self).release(handle);
    }

    fn set_bus_volume(&mut self, change: &BusVolumeChanged) -> Result<(), BackendError> {
        (**self).set_bus_volume(change)
    }

    fn take_errors(&mut self) -> Vec<BackendError> {
        (**self).take_errors()
    }
}

/// Why a backend could not do what the engine asked. These failures depend on the machine, so
/// the engine logs and counts them but never lets them change the simulation or the event log.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BackendError {
    /// The audio output device cannot be opened.
    #[error("cannot open the audio output device: {0}")]
    Device(String),
    /// The output stream failed after it started (e.g. the device was unplugged).
    #[error("the audio output stream failed: {0}")]
    Stream(String),
    /// A voice refers to a file that was not given to [`AudioBackend::set_clips`].
    #[error("audio file `{0}` is not loaded in the backend")]
    UnknownClip(String),
    /// A bus already plays as many sounds as it can.
    #[error("the {0} bus cannot play more sounds at once")]
    SoundLimit(Bus),
    /// Any other refusal, with the backend's explanation.
    #[error("the audio backend refused the request: {0}")]
    Rejected(String),
}

/// The backend of a windowed run: the default output device when this build has the
/// `audio-device` feature and the device opens; otherwise the null backend, so that a machine
/// without audio output can still run the game. A device that fails to open logs a warning; a
/// build without the `audio-device` feature only logs at debug level. The null fallback keeps no
/// copy of the events ([`NullBackend::without_log`](crate::NullBackend::without_log)): the
/// engine's log is the record.
pub fn device_or_null() -> Box<dyn AudioBackend> {
    #[cfg(feature = "audio-device")]
    match crate::KiraBackend::open_default_device() {
        Ok(backend) => return Box::new(backend),
        Err(err) => tracing::warn!(error = %err, "no audio output; sounds are only logged"),
    }
    #[cfg(not(feature = "audio-device"))]
    tracing::debug!("built without the audio-device feature; sounds are only logged");
    Box::new(crate::NullBackend::without_log())
}
