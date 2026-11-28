//! The backend of headless runs and tests: plays nothing, records everything (design §8).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::AssetPath;

use crate::backend::{AudioBackend, BackendError};
use crate::bus::{Bus, BusVolumes};
use crate::clip::Clip;
use crate::event::{BusVolumeChanged, SoundEvent, SoundHandle, SoundPlayed, SoundStopped};

/// Plays nothing but records every event it receives (`sound_played` with tick, sound, file,
/// emitter, position, volume, pitch, pan and bus; stops; bus volume changes) and mirrors what a
/// device would be playing right now, so that "the shot was played at tick 120" can be checked
/// without hearing it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NullBackend {
    events: Vec<SoundEvent>,
    voices: BTreeMap<SoundHandle, SoundPlayed>,
    bus_volumes: BusVolumes,
    clips: BTreeSet<AssetPath>,
    voice_updates: u64,
}

impl NullBackend {
    /// A backend with nothing recorded.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every event received so far, in order.
    pub fn events(&self) -> &[SoundEvent] {
        &self.events
    }

    /// Removes and returns the recorded events (the voices stay).
    pub fn take_events(&mut self) -> Vec<SoundEvent> {
        std::mem::take(&mut self.events)
    }

    /// The voice `handle` as it would sound now (volume and pan include the latest updates),
    /// or `None` once it was stopped or released.
    pub fn voice(&self, handle: SoundHandle) -> Option<&SoundPlayed> {
        self.voices.get(&handle)
    }

    /// Every active voice, by handle.
    pub fn voices(&self) -> impl Iterator<Item = &SoundPlayed> {
        self.voices.values()
    }

    /// Current linear volume of `bus`.
    pub fn bus_volume(&self, bus: Bus) -> f32 {
        self.bus_volumes.get(bus)
    }

    /// True when `file` was given by the last [`AudioBackend::set_clips`].
    pub fn has_clip(&self, file: &AssetPath) -> bool {
        self.clips.contains(file)
    }

    /// Number of gain and pan updates received.
    pub fn voice_updates(&self) -> u64 {
        self.voice_updates
    }
}

impl AudioBackend for NullBackend {
    fn name(&self) -> &'static str {
        "null"
    }

    fn set_clips(&mut self, clips: &BTreeMap<AssetPath, Clip>) -> Result<(), BackendError> {
        self.clips = clips.keys().cloned().collect();
        Ok(())
    }

    fn play(&mut self, sound: &SoundPlayed) -> Result<(), BackendError> {
        if !self.clips.contains(&sound.file) {
            return Err(BackendError::UnknownClip(sound.file.to_string()));
        }
        self.events.push(SoundEvent::SoundPlayed(sound.clone()));
        self.voices.insert(sound.handle, sound.clone());
        Ok(())
    }

    fn update_voice(
        &mut self,
        handle: SoundHandle,
        volume: f32,
        pan: f32,
    ) -> Result<(), BackendError> {
        self.voice_updates += 1;
        if let Some(voice) = self.voices.get_mut(&handle) {
            voice.volume = volume;
            voice.pan = pan;
        }
        Ok(())
    }

    fn stop(&mut self, stop: &SoundStopped) -> Result<(), BackendError> {
        self.events.push(SoundEvent::SoundStopped(stop.clone()));
        self.voices.remove(&stop.handle);
        Ok(())
    }

    fn release(&mut self, handle: SoundHandle) {
        self.voices.remove(&handle);
    }

    fn set_bus_volume(&mut self, change: &BusVolumeChanged) -> Result<(), BackendError> {
        self.events
            .push(SoundEvent::BusVolumeChanged(change.clone()));
        self.bus_volumes.set(change.bus, change.volume);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ferro_core::{AssetPath, Tick};

    use super::NullBackend;
    use crate::backend::{AudioBackend, BackendError};
    use crate::bus::Bus;
    use crate::clip::Clip;
    use crate::event::{BusVolumeChanged, SoundEvent, SoundHandle, SoundPlayed, SoundStopped};

    fn file() -> AssetPath {
        AssetPath::parse("sounds/a.wav").expect("valid")
    }

    fn played(handle: u64) -> SoundPlayed {
        SoundPlayed {
            tick: Tick(5),
            handle: SoundHandle(handle),
            sound: "sounds/a.ron".into(),
            file: file(),
            emitter: None,
            position: None,
            distance: None,
            bus: Bus::Sfx,
            volume: 0.5,
            pitch: 1.0,
            pan: 0.0,
            attenuation: 1.0,
            looping: false,
            end_tick: Some(Tick(9)),
        }
    }

    fn backend() -> NullBackend {
        let mut backend = NullBackend::new();
        let clips = BTreeMap::from([(file(), Clip::from_mono(100, &[0.0; 10]))]);
        backend.set_clips(&clips).expect("clips");
        backend
    }

    #[test]
    fn records_events_and_mirrors_active_voices() {
        let mut backend = backend();
        assert!(backend.has_clip(&file()));
        backend.play(&played(1)).expect("play");
        backend.play(&played(2)).expect("play");
        backend
            .update_voice(SoundHandle(1), 0.25, -0.5)
            .expect("update");
        let voice = backend.voice(SoundHandle(1)).expect("active");
        assert_eq!((voice.volume, voice.pan), (0.25, -0.5));
        assert_eq!(backend.voice_updates(), 1);

        let stop = SoundStopped {
            tick: Tick(6),
            handle: SoundHandle(1),
            sound: "sounds/a.ron".into(),
        };
        backend.stop(&stop).expect("stop");
        backend.release(SoundHandle(2));
        assert_eq!(backend.voices().count(), 0);

        let change = BusVolumeChanged {
            tick: Tick(7),
            bus: Bus::Music,
            volume: 0.3,
        };
        backend.set_bus_volume(&change).expect("volume");
        assert_eq!(backend.bus_volume(Bus::Music), 0.3);
        assert_eq!(backend.bus_volume(Bus::Sfx), 1.0);

        let events = backend.take_events();
        assert_eq!(
            events,
            [
                SoundEvent::SoundPlayed(played(1)),
                SoundEvent::SoundPlayed(played(2)),
                SoundEvent::SoundStopped(stop),
                SoundEvent::BusVolumeChanged(change),
            ]
        );
        assert!(backend.events().is_empty());
    }

    #[test]
    fn refuses_files_it_was_not_given() {
        let mut backend = NullBackend::new();
        assert_eq!(
            backend.play(&played(1)),
            Err(BackendError::UnknownClip("sounds/a.wav".into()))
        );
        assert!(backend.events().is_empty());
    }
}
