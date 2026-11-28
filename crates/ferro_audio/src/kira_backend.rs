//! Real audio output through kira (feature `audio-device`, ADR-0062).
//!
//! The `Master` bus is a sub-track of kira's main track and the `Sfx`, `Music` and `Voice` buses
//! are sub-tracks of `Master`; the main track stays at 0 dB, so its effects see the final mix.
//! Each voice is a kira static sound whose volume, playback rate and panning are the values the
//! engine computed and logged; kira only mixes.

use std::collections::BTreeMap;
use std::fmt;

use ferro_core::AssetPath;
use kira::backend::Backend;
use kira::backend::cpal::CpalBackend;
use kira::backend::mock::MockBackend;
use kira::sound::PlaybackState;
use kira::sound::static_sound::{StaticSoundHandle, StaticSoundSettings};
use kira::track::{TrackBuilder, TrackHandle};
use kira::{
    AudioManager, AudioManagerSettings, Decibels, PlaySoundError, ResourceLimitReached, Tween,
};

use crate::backend::{AudioBackend, BackendError};
use crate::bus::{Bus, gain_to_db};
use crate::clip::Clip;
use crate::event::{BusVolumeChanged, SoundHandle, SoundPlayed, SoundStopped};

/// Plays the engine's voices through a kira mixer. `B` is kira's output: [`CpalBackend`] for the
/// real device ([`KiraBackend::open_default_device`]), kira's [`MockBackend`] in tests.
pub struct KiraBackend<B: Backend = CpalBackend> {
    manager: AudioManager<B>,
    buses: BusTracks,
    clips: BTreeMap<AssetPath, Clip>,
    voices: BTreeMap<SoundHandle, StaticSoundHandle>,
}

/// A kira output that may fail after it started, such as a device that disappears. Implemented
/// for [`CpalBackend`] and [`MockBackend`]; a custom output can rely on the default (no errors).
pub trait StreamErrors {
    /// Removes and returns the oldest error the output reported, if any.
    fn pop_stream_error(&mut self) -> Option<String> {
        None
    }
}

impl StreamErrors for CpalBackend {
    /// kira's queue of stream errors (it keeps 64 and counts the ones it had to drop).
    fn pop_stream_error(&mut self) -> Option<String> {
        self.pop_error().map(|err| err.to_string())
    }
}

impl StreamErrors for MockBackend {}

/// The kira tracks of the four buses: master under kira's main track, the others under master.
struct BusTracks {
    master: TrackHandle,
    sfx: TrackHandle,
    music: TrackHandle,
    voice: TrackHandle,
}

impl BusTracks {
    /// The track of `bus`.
    fn get_mut(&mut self, bus: Bus) -> &mut TrackHandle {
        match bus {
            Bus::Master => &mut self.master,
            Bus::Sfx => &mut self.sfx,
            Bus::Music => &mut self.music,
            Bus::Voice => &mut self.voice,
        }
    }
}

impl KiraBackend<CpalBackend> {
    /// Opens the system's default output device.
    pub fn open_default_device() -> Result<Self, BackendError> {
        let manager = AudioManager::<CpalBackend>::new(AudioManagerSettings::default())
            .map_err(|err| BackendError::Device(err.to_string()))?;
        Self::with_manager(manager)
    }
}

impl<B: Backend> KiraBackend<B>
where
    B::Error: fmt::Debug,
{
    /// Creates a kira mixer with `settings` (kira backend settings, main-track effects,
    /// capacities) and adds the bus tracks.
    pub fn new(settings: AudioManagerSettings<B>) -> Result<Self, BackendError> {
        let manager =
            AudioManager::new(settings).map_err(|err| BackendError::Device(format!("{err:?}")))?;
        Self::with_manager(manager)
    }
}

impl<B: Backend> KiraBackend<B> {
    /// Adds the bus tracks to an existing kira mixer: master under its main track, then sfx,
    /// music and voice under master.
    pub fn with_manager(mut manager: AudioManager<B>) -> Result<Self, BackendError> {
        let mut master = manager
            .add_sub_track(TrackBuilder::new())
            .map_err(no_track)?;
        let sfx = master
            .add_sub_track(TrackBuilder::new())
            .map_err(no_track)?;
        let music = master
            .add_sub_track(TrackBuilder::new())
            .map_err(no_track)?;
        let voice = master
            .add_sub_track(TrackBuilder::new())
            .map_err(no_track)?;
        let buses = BusTracks {
            master,
            sfx,
            music,
            voice,
        };
        Ok(Self {
            manager,
            buses,
            clips: BTreeMap::new(),
            voices: BTreeMap::new(),
        })
    }

    /// The kira mixer (e.g. to drive kira's mock backend in tests).
    pub fn manager_mut(&mut self) -> &mut AudioManager<B> {
        &mut self.manager
    }

    /// Playback state of a voice as kira reports it, while the backend still tracks it.
    pub fn voice_state(&self, handle: SoundHandle) -> Option<PlaybackState> {
        self.voices.get(&handle).map(StaticSoundHandle::state)
    }

    /// Playback position of a voice in seconds as kira reports it.
    pub fn voice_position(&self, handle: SoundHandle) -> Option<f64> {
        self.voices.get(&handle).map(StaticSoundHandle::position)
    }

    /// Number of voices the backend still tracks.
    pub fn tracked_voices(&self) -> usize {
        self.voices.len()
    }
}

impl<B: Backend> fmt::Debug for KiraBackend<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KiraBackend")
            .field("clips", &self.clips.len())
            .field("voices", &self.voices.len())
            .finish_non_exhaustive()
    }
}

/// Short fade for volume and pan changes and for stops (kira's default, 10 ms).
fn smoothing() -> Tween {
    Tween::default()
}

fn decibels(gain: f32) -> Decibels {
    Decibels(gain_to_db(gain))
}

fn no_track(err: ResourceLimitReached) -> BackendError {
    BackendError::Rejected(format!("cannot add a bus track: {err}"))
}

impl<B> AudioBackend for KiraBackend<B>
where
    B: Backend + StreamErrors + Send + Sync,
{
    fn name(&self) -> &'static str {
        "kira"
    }

    fn set_clips(&mut self, clips: &BTreeMap<AssetPath, Clip>) -> Result<(), BackendError> {
        self.clips = clips.clone();
        Ok(())
    }

    fn play(&mut self, sound: &SoundPlayed) -> Result<(), BackendError> {
        let clip = self
            .clips
            .get(&sound.file)
            .ok_or_else(|| BackendError::UnknownClip(sound.file.to_string()))?;
        let mut settings = StaticSoundSettings::new()
            .volume(decibels(sound.volume))
            .playback_rate(f64::from(sound.pitch))
            .panning(sound.pan);
        if sound.looping {
            settings = settings.loop_region(..);
        }
        let data = clip.data().with_settings(settings);
        let played = self.buses.get_mut(sound.bus).play(data);
        let handle = played.map_err(|err| match err {
            PlaySoundError::SoundLimitReached => BackendError::SoundLimit(sound.bus),
            PlaySoundError::IntoSoundError(()) => {
                BackendError::Rejected("kira could not start the sound".to_owned())
            }
        })?;
        self.voices.insert(sound.handle, handle);
        Ok(())
    }

    fn update_voice(
        &mut self,
        handle: SoundHandle,
        volume: f32,
        pan: f32,
    ) -> Result<(), BackendError> {
        if let Some(voice) = self.voices.get_mut(&handle) {
            voice.set_volume(decibels(volume), smoothing());
            voice.set_panning(pan, smoothing());
        }
        Ok(())
    }

    fn stop(&mut self, stop: &SoundStopped) -> Result<(), BackendError> {
        if let Some(mut voice) = self.voices.remove(&stop.handle) {
            voice.stop(smoothing());
        }
        Ok(())
    }

    fn release(&mut self, handle: SoundHandle) {
        // Dropping a kira handle does not stop the sound: its tail plays out.
        self.voices.remove(&handle);
    }

    fn set_bus_volume(&mut self, change: &BusVolumeChanged) -> Result<(), BackendError> {
        self.buses
            .get_mut(change.bus)
            .set_volume(decibels(change.volume), smoothing());
        Ok(())
    }

    fn take_errors(&mut self) -> Vec<BackendError> {
        let output = self.manager.backend_mut();
        std::iter::from_fn(|| output.pop_stream_error())
            .map(BackendError::Stream)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::f32::consts::{PI, SQRT_2};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use ferro_core::math::Vec3;
    use ferro_core::{AssetPath, Tick};
    use kira::backend::mock::{MockBackend, MockBackendSettings};
    use kira::effect::{Effect, EffectBuilder};
    use kira::info::Info;
    use kira::sound::PlaybackState;
    use kira::track::MainTrackBuilder;
    use kira::{AudioManagerSettings, Frame};

    use super::KiraBackend;
    use crate::backend::{AudioBackend, BackendError};
    use crate::bus::Bus;
    use crate::clip::Clip;
    use crate::definition::{SoundDef, Spatial};
    use crate::engine::{AudioEngine, AudioSettings, PlayParams};
    use crate::event::{SoundEvent, SoundHandle, SoundPlayed};
    use crate::library::SoundLibrary;

    /// Sample rate of the mock output and of the test clips (no resampling).
    const RATE: u32 = 1000;
    /// Frames kira renders per mock `process` call (its default internal buffer).
    const BLOCK: usize = 128;
    /// Sounds a kira track can hold at once (`TrackBuilder` default).
    const TRACK_SOUNDS: usize = 128;

    type Captured = Arc<Mutex<Vec<Frame>>>;

    /// Records what reaches kira's main track: the output of the master bus track, so every
    /// bus volume (master included) is measured.
    struct Meter(Captured);

    impl Effect for Meter {
        fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
            self.0.lock().expect("meter lock").extend_from_slice(input);
        }
    }

    impl EffectBuilder for Meter {
        type Handle = ();

        fn build(self) -> (Box<dyn Effect>, Self::Handle) {
            (Box::new(self), ())
        }
    }

    fn id(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid path")
    }

    /// An engine on kira's mock backend with three sounds over a constant 0.5 signal: `dc.ron`
    /// (2 s, 2D), `dc3d.ron` (2 s, 3D, full volume up to 10 m) and `music.ron` (2 s, music
    /// bus), plus a 0.3 s `short.ron`.
    fn engine_with(looping: bool) -> (AudioEngine<KiraBackend<MockBackend>>, Captured) {
        let captured = Captured::default();
        let settings = AudioManagerSettings {
            main_track_builder: MainTrackBuilder::new().with_effect(Meter(captured.clone())),
            backend_settings: MockBackendSettings { sample_rate: RATE },
            ..AudioManagerSettings::default()
        };
        let backend = KiraBackend::new(settings).expect("mock backend");
        let mut engine = AudioEngine::new(backend, AudioSettings::default());

        let mut library = SoundLibrary::new();
        library.insert(id("sounds/dc.ron"), SoundDef::new(id("sounds/dc.wav")));
        let spatial = Spatial {
            min_distance: 10.0,
            max_distance: 100.0,
            ..Spatial::default()
        };
        library.insert(
            id("sounds/dc3d.ron"),
            SoundDef {
                spatial: Some(spatial),
                ..SoundDef::new(id("sounds/dc.wav"))
            },
        );
        library.insert(
            id("sounds/music.ron"),
            SoundDef {
                bus: Bus::Music,
                ..SoundDef::new(id("sounds/dc.wav"))
            },
        );
        library.insert(
            id("sounds/short.ron"),
            SoundDef {
                looping,
                ..SoundDef::new(id("sounds/short.wav"))
            },
        );
        let clips = BTreeMap::from([
            (id("sounds/dc.wav"), Clip::from_mono(RATE, &[0.5; 2000])),
            (id("sounds/short.wav"), Clip::from_mono(RATE, &[0.5; 300])),
        ]);
        engine.load_clips(&library, clips).expect("load");
        (engine, captured)
    }

    /// Renders `blocks` blocks through the mock backend and returns what the meter heard.
    fn render(
        engine: &mut AudioEngine<KiraBackend<MockBackend>>,
        captured: &Captured,
        blocks: usize,
    ) -> Vec<Frame> {
        for _ in 0..blocks {
            let mock = engine.backend_mut().manager_mut().backend_mut();
            mock.on_start_processing();
            mock.process();
        }
        std::mem::take(&mut *captured.lock().expect("meter lock"))
    }

    /// Mean of the left and right channels over the second half of `frames` (after any fade).
    fn level(frames: &[Frame]) -> (f32, f32) {
        let tail = &frames[frames.len() / 2..];
        let n = tail.len() as f32;
        let left = tail.iter().map(|f| f.left).sum::<f32>() / n;
        let right = tail.iter().map(|f| f.right).sum::<f32>() / n;
        (left, right)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn kira_receives_the_logged_volume() {
        let (mut engine, captured) = engine_with(false);
        engine
            .play("sounds/dc.ron", PlayParams::default().with_volume(0.5))
            .expect("play");
        let frames = render(&mut engine, &captured, 2);
        assert_eq!(frames.len(), 2 * BLOCK);
        let (left, right) = level(&frames);
        assert!(close(left, 0.25) && close(right, 0.25), "{left} {right}");
    }

    #[test]
    fn kira_receives_the_logged_pan() {
        let (mut engine, captured) = engine_with(false);
        // 10 m to the right of the listener: full volume, hard right.
        engine
            .play("sounds/dc3d.ron", PlayParams::at(Vec3::new(10.0, 0.0, 0.0)))
            .expect("play");
        let Some(SoundEvent::SoundPlayed(played)) = engine.events().first() else {
            panic!("no sound_played event");
        };
        assert_eq!((played.attenuation, played.pan), (1.0, 1.0));
        let (left, right) = level(&render(&mut engine, &captured, 2));
        // kira's constant-power pan law: hard right is the right channel times sqrt(2).
        assert!(
            close(left, 0.0) && close(right, 0.5 * SQRT_2),
            "{left} {right}"
        );
    }

    #[test]
    fn listener_turns_reach_kira_through_update() {
        let (mut engine, captured) = engine_with(false);
        engine
            .play("sounds/dc3d.ron", PlayParams::at(Vec3::new(10.0, 0.0, 0.0)))
            .expect("play");
        render(&mut engine, &captured, 1);
        // Turn the listener to face +X: the source is now straight ahead.
        let facing = ferro_core::Transform::from_yaw_degrees(-90.0);
        engine.set_listener(&facing).expect("listener");
        engine.update(Tick(1));
        let (left, right) = level(&render(&mut engine, &captured, 2));
        assert!(close(left, 0.5) && close(right, 0.5), "{left} {right}");
    }

    #[test]
    fn bus_volumes_scale_their_tracks() {
        let (mut engine, captured) = engine_with(false);
        engine
            .play("sounds/dc.ron", PlayParams::default())
            .expect("play");
        render(&mut engine, &captured, 1);
        engine.set_bus_volume(Bus::Sfx, 0.5).expect("volume");
        let (left, _) = level(&render(&mut engine, &captured, 2));
        assert!(close(left, 0.25), "sfx at 0.5: {left}");
        engine.set_bus_volume(Bus::Master, 0.5).expect("volume");
        let (left, right) = level(&render(&mut engine, &captured, 2));
        assert!(
            close(left, 0.125) && close(right, 0.125),
            "master at 0.5 halves everything: {left} {right}"
        );

        engine.set_bus_volume(Bus::Music, 0.0).expect("volume");
        engine
            .play("sounds/music.ron", PlayParams::default())
            .expect("play music");
        let (left, _) = level(&render(&mut engine, &captured, 2));
        assert!(
            close(left, 0.125),
            "music at 0 is silent and leaves sfx alone: {left}"
        );
        engine.set_bus_volume(Bus::Music, 1.0).expect("volume");
        let (left, _) = level(&render(&mut engine, &captured, 2));
        // sfx 0.5 · 0.5 plus music 1.0 · 0.5, both under master 0.5.
        assert!(close(left, 0.375), "music back on: {left}");
        assert!(engine.backend_mut().take_errors().is_empty());
        assert_eq!(engine.backend_errors(), 0);
    }

    #[test]
    fn a_full_bus_is_counted_but_still_logged() {
        let (mut engine, _) = engine_with(false);
        // kira frees a slot only when it renders, so without rendering the sfx track fills up.
        for _ in 0..=TRACK_SOUNDS {
            engine
                .play("sounds/dc.ron", PlayParams::default())
                .expect("play");
        }
        assert_eq!(engine.backend_errors(), 1, "the one play over the limit");
        assert_eq!(engine.backend().tracked_voices(), TRACK_SOUNDS);
        assert_eq!(
            engine.events().len(),
            TRACK_SOUNDS + 1,
            "every play is logged"
        );
        assert_eq!(engine.active_voices(), TRACK_SOUNDS + 1);

        let Some(SoundEvent::SoundPlayed(last)) = engine.events().last().cloned() else {
            panic!("no sound_played event");
        };
        let over = SoundPlayed {
            handle: SoundHandle(1000),
            ..last
        };
        assert_eq!(
            engine.backend_mut().play(&over),
            Err(BackendError::SoundLimit(Bus::Sfx))
        );
    }

    #[test]
    fn pitch_changes_the_playback_speed() {
        let (mut engine, captured) = engine_with(false);
        let normal = engine
            .play("sounds/dc.ron", PlayParams::default())
            .expect("play");
        let fast = engine
            .play("sounds/dc.ron", PlayParams::default().with_pitch(2.0))
            .expect("play");
        render(&mut engine, &captured, 4);
        let backend = engine.backend();
        let normal = backend.voice_position(normal).expect("tracked");
        let fast = backend.voice_position(fast).expect("tracked");
        assert!(normal > 0.3, "normal voice advanced {normal}");
        assert!((fast / normal - 2.0).abs() < 0.05, "{fast} vs {normal}");
    }

    #[test]
    fn stopped_and_finished_sounds_fall_silent_but_loops_go_on() {
        let (mut engine, captured) = engine_with(false);
        let long = engine
            .play("sounds/dc.ron", PlayParams::default())
            .expect("play");
        render(&mut engine, &captured, 1);
        assert!(engine.stop(long));
        assert_eq!(engine.backend().tracked_voices(), 0);
        let (left, _) = level(&render(&mut engine, &captured, 2));
        assert!(close(left, 0.0), "stopped: {left}");

        let short = engine
            .play("sounds/short.ron", PlayParams::default())
            .expect("play");
        assert_eq!(
            engine.backend().voice_state(short),
            Some(PlaybackState::Playing)
        );
        let (left, _) = level(&render(&mut engine, &captured, 6));
        assert!(
            close(left, 0.0),
            "a 0.3 s sound is over after 0.77 s: {left}"
        );
        assert_eq!(
            engine.backend().voice_state(short),
            Some(PlaybackState::Stopped)
        );

        let (mut loops, loop_meter) = engine_with(true);
        loops
            .play("sounds/short.ron", PlayParams::default())
            .expect("play");
        let (left, _) = level(&render(&mut loops, &loop_meter, 6));
        assert!(close(left, 0.5), "a looping sound keeps playing: {left}");
    }

    #[test]
    fn unknown_files_are_refused() {
        let (mut engine, _) = engine_with(false);
        let record = SoundPlayed {
            tick: Tick(0),
            handle: SoundHandle(99),
            sound: "sounds/missing.ron".into(),
            file: id("sounds/missing.wav"),
            emitter: None,
            position: None,
            distance: None,
            bus: Bus::Sfx,
            volume: 1.0,
            pitch: 1.0,
            pan: 0.0,
            attenuation: 1.0,
            looping: false,
            end_tick: Some(Tick(1)),
        };
        assert_eq!(
            engine.backend_mut().play(&record),
            Err(BackendError::UnknownClip("sounds/missing.wav".into()))
        );
        assert_eq!(engine.backend().tracked_voices(), 0);
    }

    #[test]
    fn master_bus_records_play_on_the_master_track() {
        // Definitions cannot use the master bus, but a backend still honors such a record.
        let (mut engine, captured) = engine_with(false);
        let record = SoundPlayed {
            tick: Tick(0),
            handle: SoundHandle(50),
            sound: "sounds/dc.ron".into(),
            file: id("sounds/dc.wav"),
            emitter: None,
            position: None,
            distance: None,
            bus: Bus::Master,
            volume: 0.5,
            pitch: 1.0,
            pan: 0.0,
            attenuation: 1.0,
            looping: false,
            end_tick: Some(Tick(256)),
        };
        engine.backend_mut().play(&record).expect("play on master");
        let (left, right) = level(&render(&mut engine, &captured, 2));
        assert!(close(left, 0.25) && close(right, 0.25), "{left} {right}");
    }

    /// A quiet 440 Hz tone with a smooth start and end (no click).
    fn sine(sample_rate: u32, seconds: f32) -> Clip {
        let count = (sample_rate as f32 * seconds) as usize;
        let samples: Vec<f32> = (0..count)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                let envelope = (PI * i as f32 / count as f32).sin();
                0.02 * envelope * (2.0 * PI * 440.0 * t).sin()
            })
            .collect();
        Clip::from_mono(sample_rate, &samples)
    }

    #[test]
    fn plays_a_sine_on_the_default_device_when_one_exists() {
        let backend = match KiraBackend::open_default_device() {
            Ok(backend) => backend,
            Err(err) => {
                eprintln!("skipped: no audio output device ({err})");
                return;
            }
        };
        let mut engine = AudioEngine::new(backend, AudioSettings::default());
        let mut library = SoundLibrary::new();
        library.insert(id("sounds/sine.ron"), SoundDef::new(id("sounds/sine.wav")));
        let clips = BTreeMap::from([(id("sounds/sine.wav"), sine(48_000, 0.3))]);
        engine.load_clips(&library, clips).expect("load");
        let handle = engine
            .play("sounds/sine.ron", PlayParams::default())
            .expect("play");

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut position = 0.0;
        while position <= 0.0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            position = engine.backend().voice_position(handle).unwrap_or(0.0);
        }
        assert!(
            position > 0.0,
            "the device opened but never played the tone"
        );
        engine.update(Tick(1)); // drains the stream errors into the counter
        assert_eq!(engine.backend_errors(), 0, "device or stream errors");
    }
}
