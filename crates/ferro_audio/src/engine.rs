//! The audio engine: deterministic decisions, the sound event log and a pluggable backend.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use ferro_core::math::Vec3;
use ferro_core::{AssetPath, ContentRoot, Diagnostic, Tick, TickRate, Transform};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::backend::{AudioBackend, BackendError};
use crate::bus::{Bus, BusVolumes, is_valid_gain};
use crate::clip::Clip;
use crate::definition::{MAX_PITCH, MIN_PITCH, SoundDef, Spatial};
use crate::error::AudioError;
use crate::event::{
    BusVolumeChanged, EmitterId, SoundEvent, SoundHandle, SoundPlayed, SoundStopped,
};
use crate::library::SoundLibrary;
use crate::null::NullBackend;
use crate::spatial::spatialize;
use crate::variation::{Variation, VariationKey, sound_key};

/// Smallest gain or pan change worth sending to the backend when a voice is re-spatialized.
const UPDATE_THRESHOLD: f32 = 1e-4;

/// The [`AudioEngine::instance`] number of the next engine.
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Settings of an [`AudioEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct AudioSettings {
    /// Seed of every random variation: in the ECS the world seed, which the audio systems give
    /// the engine at every tick (`AudioSettings::for_world`, ADR-0063).
    pub seed: u64,
    /// Simulation tick rate, used to turn sound durations into ticks.
    pub tick_rate: TickRate,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            seed: 0,
            tick_rate: TickRate::DEFAULT,
        }
    }
}

/// How one play differs from its definition.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlayParams {
    /// Entity that plays the sound: named in the log and part of the variation seed.
    pub emitter: Option<EmitterId>,
    /// World position of a 3D sound in meters; without one it is heard at the listener.
    pub position: Option<Vec3>,
    /// Linear gain multiplied into the drawn volume (1.0 = unchanged, at most 4).
    pub volume: f32,
    /// Playback-rate factor multiplied into the drawn pitch (1.0 = unchanged, 0.25 to 4).
    pub pitch: f32,
}

impl Default for PlayParams {
    fn default() -> Self {
        Self {
            emitter: None,
            position: None,
            volume: 1.0,
            pitch: 1.0,
        }
    }
}

impl PlayParams {
    /// Default parameters for a sound at `position`.
    pub fn at(position: Vec3) -> Self {
        Self {
            position: Some(position),
            ..Self::default()
        }
    }

    /// The same parameters played by `emitter`.
    pub fn with_emitter(self, emitter: EmitterId) -> Self {
        Self {
            emitter: Some(emitter),
            ..self
        }
    }

    /// The same parameters with a gain multiplier.
    pub fn with_volume(self, volume: f32) -> Self {
        Self { volume, ..self }
    }

    /// The same parameters with a pitch multiplier.
    pub fn with_pitch(self, pitch: f32) -> Self {
        Self { pitch, ..self }
    }
}

/// A loaded sound event.
#[derive(Debug, Clone)]
struct LoadedSound {
    def: SoundDef,
    key: u64,
}

/// A playing sound, as [`AudioEngine::voices`] lists it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveVoice<'a> {
    /// Handle of the voice.
    pub handle: SoundHandle,
    /// Id of the sound event.
    pub sound: &'a str,
    /// Entity that played it, if any.
    pub emitter: Option<EmitterId>,
    /// World position, if any: the latest one given to
    /// [`set_position`](AudioEngine::set_position).
    pub position: Option<Vec3>,
    /// Linear gain last sent to the backend, attenuation included (a move is heard, and
    /// counted here, from the next [`update`](AudioEngine::update)).
    pub volume: f32,
    /// Stereo position last sent to the backend, in `[-1, 1]`.
    pub pan: f32,
    /// Tick at which the voice ends by itself; `None` for a looping sound.
    pub end_tick: Option<Tick>,
}

/// What the engine remembers about a playing sound.
#[derive(Debug, Clone)]
struct Voice {
    sound: String,
    emitter: Option<EmitterId>,
    spatial: Option<Spatial>,
    position: Option<Vec3>,
    /// Linear gain before the distance attenuation.
    gain: f32,
    /// Last volume sent to the backend.
    volume: f32,
    /// Last pan sent to the backend.
    pan: f32,
    end_tick: Option<Tick>,
}

/// Plays sound events with deterministic variation, 3D attenuation and panning, and logs every
/// play, stop and bus change as a [`SoundEvent`] (ADR-0061, ADR-0062).
///
/// Call [`update`](Self::update) at the start of every simulation tick, before the systems that
/// play sounds; write [`take_events`](Self::take_events) to `out/events.jsonl`. The log is the
/// same whatever the backend: the device only executes what the engine decided.
pub struct AudioEngine<B: AudioBackend = Box<dyn AudioBackend>> {
    backend: B,
    instance: u64,
    settings: AudioSettings,
    sounds: BTreeMap<String, LoadedSound>,
    durations: BTreeMap<AssetPath, f64>,
    listener: Transform,
    bus_volumes: BusVolumes,
    tick: Tick,
    play_counts: BTreeMap<(Option<EmitterId>, u64), u32>,
    voices: BTreeMap<SoundHandle, Voice>,
    next_handle: u64,
    events: Vec<SoundEvent>,
    backend_errors: u64,
}

impl AudioEngine {
    /// An engine on the null backend, with the same boxed type as one on a device. The backend
    /// keeps no copy of the events ([`NullBackend::without_log`]): use
    /// [`take_events`](Self::take_events), or `AudioEngine::new(NullBackend::new(), ..)` to
    /// inspect what the backend received.
    pub fn null(settings: AudioSettings) -> Self {
        Self::new(Box::new(NullBackend::without_log()), settings)
    }
}

impl<B: AudioBackend> AudioEngine<B> {
    /// An engine with no sound loaded, at tick 0, with the listener at the origin looking
    /// along -Z and every bus at volume 1.
    pub fn new(backend: B, settings: AudioSettings) -> Self {
        Self {
            backend,
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            settings,
            sounds: BTreeMap::new(),
            durations: BTreeMap::new(),
            listener: Transform::IDENTITY,
            bus_volumes: BusVolumes::default(),
            tick: Tick(0),
            play_counts: BTreeMap::new(),
            voices: BTreeMap::new(),
            next_handle: 1,
            events: Vec::new(),
            backend_errors: 0,
        }
    }

    /// Validates `library`, decodes every audio file it uses (relative to `content_root`, with
    /// the exact letter case of [`ContentRoot`]) and makes its sounds playable, replacing the
    /// previous ones. All or nothing: on error every problem is reported and the engine is
    /// unchanged. Playing voices continue.
    pub fn load(&mut self, library: &SoundLibrary, content_root: &Path) -> Result<(), AudioError> {
        let mut diagnostics = validate(library);
        if !diagnostics.is_empty() {
            return Err(AudioError::Content(diagnostics));
        }
        let root = ContentRoot::new(content_root);
        let mut clips = BTreeMap::new();
        let mut failures: BTreeMap<AssetPath, String> = BTreeMap::new();
        for (id, def) in library.iter() {
            for (index, file) in def.files.iter().enumerate() {
                if !clips.contains_key(file) && !failures.contains_key(file) {
                    match decode(&root, file) {
                        Ok(clip) => {
                            clips.insert(file.clone(), clip);
                        }
                        Err(reason) => {
                            failures.insert(file.clone(), reason);
                        }
                    }
                }
                if let Some(reason) = failures.get(file) {
                    diagnostics.push(file_problem(library, id, index, file, reason));
                }
            }
        }
        if !diagnostics.is_empty() {
            return Err(AudioError::Content(diagnostics));
        }
        self.load_clips(library, clips)
    }

    /// Like [`load`](Self::load) with audio already decoded (e.g. generated tones): every file
    /// used by `library` must be in `clips`; unused clips are dropped.
    pub fn load_clips(
        &mut self,
        library: &SoundLibrary,
        mut clips: BTreeMap<AssetPath, Clip>,
    ) -> Result<(), AudioError> {
        let mut diagnostics = validate(library);
        for (id, def) in library.iter() {
            for (index, file) in def.files.iter().enumerate() {
                let reason = match clips.get(file) {
                    None => Some("no decoded audio was given for this file"),
                    Some(clip) if clip.sample_rate() == 0 => Some("the audio has no sample rate"),
                    Some(clip) if clip.num_frames() == 0 => Some("the file contains no audio"),
                    Some(_) => None,
                };
                if let Some(reason) = reason {
                    diagnostics.push(file_problem(library, id, index, file, reason));
                }
            }
        }
        if !diagnostics.is_empty() {
            return Err(AudioError::Content(diagnostics));
        }
        let used: BTreeSet<&AssetPath> = library
            .iter()
            .flat_map(|(_, def)| def.files.iter())
            .collect();
        clips.retain(|file, _| used.contains(file));
        self.backend.set_clips(&clips)?;
        self.durations = clips
            .iter()
            .map(|(file, clip)| (file.clone(), clip.duration()))
            .collect();
        self.sounds = library
            .iter()
            .map(|(id, def)| {
                let sound = LoadedSound {
                    def: def.clone(),
                    key: sound_key(id),
                };
                (id.to_owned(), sound)
            })
            .collect();
        tracing::debug!(
            sounds = self.sounds.len(),
            files = self.durations.len(),
            backend = self.backend.name(),
            "sounds loaded"
        );
        Ok(())
    }

    /// Starts tick `tick`: later plays are stamped with it, the errors the output reported by
    /// itself are logged and counted, voices that ended by then are released, and 3D voices
    /// are re-spatialized for the current listener and positions.
    pub fn update(&mut self, tick: Tick) {
        if tick != self.tick {
            self.play_counts.clear();
        }
        self.tick = tick;
        for err in self.backend.take_errors() {
            self.backend_failed("stream", &err);
        }
        let ended: Vec<SoundHandle> = self
            .voices
            .iter()
            .filter(|(_, voice)| voice.end_tick.is_some_and(|end| end <= tick))
            .map(|(&handle, _)| handle)
            .collect();
        for handle in ended {
            self.voices.remove(&handle);
            self.backend.release(handle);
        }
        for (&handle, voice) in &mut self.voices {
            let (Some(spatial), Some(position)) = (voice.spatial, voice.position) else {
                continue;
            };
            let heard = spatialize(&self.listener, position, &spatial);
            let volume = voice.gain * heard.attenuation;
            let moved = (volume - voice.volume).abs() > UPDATE_THRESHOLD
                || (heard.pan - voice.pan).abs() > UPDATE_THRESHOLD;
            if !moved {
                continue;
            }
            voice.volume = volume;
            voice.pan = heard.pan;
            if let Err(err) = self.backend.update_voice(handle, volume, heard.pan) {
                // `self` is borrowed by the voice loop: count here instead of `backend_failed`.
                self.backend_errors += 1;
                warn_backend(self.backend.name(), "update_voice", &err);
            }
        }
    }

    /// Plays the sound `sound` (the content path of its definition) and returns its handle.
    ///
    /// The variation is drawn from (seed, tick, emitter, sound, play index); a 3D sound with a
    /// position is attenuated and panned for the current listener. A backend failure (e.g. too
    /// many voices on the device) is logged and counted but still returns a handle, so that
    /// gameplay never depends on the machine.
    pub fn play(&mut self, sound: &str, params: PlayParams) -> Result<SoundHandle, AudioError> {
        check_params(&params)?;
        let Some(loaded) = self.sounds.get(sound) else {
            return Err(AudioError::UnknownSound(sound.to_owned()));
        };
        let count = self
            .play_counts
            .entry((params.emitter, loaded.key))
            .or_insert(0);
        let key = VariationKey {
            tick: self.tick,
            emitter: params.emitter,
            sound: loaded.key,
            play_index: *count,
        };
        *count = count.saturating_add(1);
        let def = &loaded.def;
        let variation = Variation::draw(def, self.settings.seed, &key);
        let Some(file) = def.files.get(variation.file).cloned() else {
            let problem = Diagnostic::error("the sound has no audio file")
                .in_file(sound)
                .field("files");
            return Err(AudioError::Content(vec![problem]));
        };
        let (spatial, bus, looping) = (def.spatial, def.bus, def.looping);

        let gain = variation.volume * params.volume;
        let pitch = variation.pitch * params.pitch;
        let heard = spatial
            .zip(params.position)
            .map(|(spatial, position)| spatialize(&self.listener, position, &spatial));
        let attenuation = heard.map_or(1.0, |heard| heard.attenuation);
        let pan = heard.map_or(0.0, |heard| heard.pan);
        let end_tick = (!looping).then(|| self.end_tick(&file, pitch));
        let handle = SoundHandle(self.next_handle);
        self.next_handle += 1;

        let record = SoundPlayed {
            tick: self.tick,
            handle,
            sound: sound.to_owned(),
            file,
            emitter: params.emitter,
            position: params.position,
            distance: heard.map(|heard| heard.distance),
            bus,
            volume: gain * attenuation,
            pitch,
            pan,
            attenuation,
            looping,
            end_tick,
        };
        if let Err(err) = self.backend.play(&record) {
            self.backend_failed("play", &err);
        }
        let voice = Voice {
            sound: record.sound.clone(),
            emitter: params.emitter,
            spatial,
            position: params.position,
            gain,
            volume: record.volume,
            pan,
            end_tick,
        };
        self.voices.insert(handle, voice);
        self.events.push(SoundEvent::SoundPlayed(record));
        Ok(handle)
    }

    /// Stops a playing sound and logs it; false (and nothing logged) when it already ended.
    pub fn stop(&mut self, handle: SoundHandle) -> bool {
        let Some(voice) = self.voices.remove(&handle) else {
            return false;
        };
        let record = SoundStopped {
            tick: self.tick,
            handle,
            sound: voice.sound,
            emitter: voice.emitter,
        };
        if let Err(err) = self.backend.stop(&record) {
            self.backend_failed("stop", &err);
        }
        self.events.push(SoundEvent::SoundStopped(record));
        true
    }

    /// Moves the emitter of a playing sound; heard from the next [`update`](Self::update).
    /// Returns false when the sound already ended.
    pub fn set_position(
        &mut self,
        handle: SoundHandle,
        position: Vec3,
    ) -> Result<bool, AudioError> {
        check_position("emitter position", position)?;
        Ok(match self.voices.get_mut(&handle) {
            Some(voice) => {
                voice.position = Some(position);
                true
            }
            None => false,
        })
    }

    /// Sets where the listener is and where it looks (its -Z); scale is ignored. Used by the
    /// next plays immediately and by playing 3D sounds from the next [`update`](Self::update).
    pub fn set_listener(&mut self, listener: &Transform) -> Result<(), AudioError> {
        check_position("listener position", listener.translation)?;
        let rotation = listener.rotation;
        if !rotation.is_finite() || rotation.length_squared() < 1e-12 {
            return Err(AudioError::InvalidValue {
                what: "listener rotation",
                expected: "a finite, non-zero quaternion",
                found: format!("{rotation:?}"),
            });
        }
        self.listener = Transform {
            translation: listener.translation,
            rotation: rotation.normalize(),
            scale: Vec3::ONE,
        };
        Ok(())
    }

    /// Sets the linear volume of `bus` (0 to 4, 1 = unchanged) and logs the change.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) -> Result<(), AudioError> {
        if !is_valid_gain(volume) {
            return Err(AudioError::InvalidValue {
                what: "bus volume",
                expected: "a finite linear gain between 0 and 4",
                found: format!("{volume:?}"),
            });
        }
        if self.bus_volumes.get(bus) == volume {
            return Ok(());
        }
        self.bus_volumes.set(bus, volume);
        let change = BusVolumeChanged {
            tick: self.tick,
            bus,
            volume,
        };
        if let Err(err) = self.backend.set_bus_volume(&change) {
            self.backend_failed("set_bus_volume", &err);
        }
        self.events.push(SoundEvent::BusVolumeChanged(change));
        Ok(())
    }

    /// Linear volume of `bus`.
    pub fn bus_volume(&self, bus: Bus) -> f32 {
        self.bus_volumes.get(bus)
    }

    /// Linear volume of every bus.
    pub fn bus_volumes(&self) -> BusVolumes {
        self.bus_volumes
    }

    /// The listener (normalized rotation, unit scale).
    pub fn listener(&self) -> &Transform {
        &self.listener
    }

    /// The current tick, as given to [`update`](Self::update).
    pub fn tick(&self) -> Tick {
        self.tick
    }

    /// The current settings.
    pub fn settings(&self) -> &AudioSettings {
        &self.settings
    }

    /// Replaces the seed and the tick rate used from the next play on; playing voices keep
    /// their end tick. In the ECS `audio_begin_tick` gives the engine the world's at every
    /// tick (ADR-0063).
    pub fn set_settings(&mut self, settings: AudioSettings) {
        self.settings = settings;
    }

    /// A number that tells this engine apart from every other engine of the process, so that
    /// the audio systems notice a replaced engine. Never logged and never part of a decision.
    pub fn instance(&self) -> u64 {
        self.instance
    }

    /// True while the sound plays (it was not stopped and its end tick is not reached).
    pub fn is_playing(&self, handle: SoundHandle) -> bool {
        self.voices.contains_key(&handle)
    }

    /// Number of playing sounds.
    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }

    /// The playing sounds in play order (by handle).
    pub fn voices(&self) -> impl Iterator<Item = ActiveVoice<'_>> {
        self.voices
            .iter()
            .map(|(&handle, voice)| active_voice(handle, voice))
    }

    /// The playing sound `handle`, or `None` once it ended or was stopped.
    pub fn voice(&self, handle: SoundHandle) -> Option<ActiveVoice<'_>> {
        self.voices
            .get(&handle)
            .map(|voice| active_voice(handle, voice))
    }

    /// Ids of the loaded sounds, in order.
    pub fn sound_ids(&self) -> impl Iterator<Item = &str> {
        self.sounds.keys().map(String::as_str)
    }

    /// Events logged since the last [`take_events`](Self::take_events).
    pub fn events(&self) -> &[SoundEvent] {
        &self.events
    }

    /// Removes and returns the logged events, oldest first (for `out/events.jsonl`).
    pub fn take_events(&mut self) -> Vec<SoundEvent> {
        std::mem::take(&mut self.events)
    }

    /// Number of backend failures so far, refused requests and stream errors alike (logged as
    /// warnings, never in the event log).
    pub fn backend_errors(&self) -> u64 {
        self.backend_errors
    }

    /// The backend.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// The backend, mutably (e.g. to drive kira's mock backend in tests).
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Tick at which a non-looping voice of `file` played at `pitch` from now ends: its
    /// duration in ticks, rounded up, at least one.
    fn end_tick(&self, file: &AssetPath, pitch: f32) -> Tick {
        let seconds = self.durations.get(file).copied().unwrap_or(0.0) / f64::from(pitch);
        let ticks = (seconds * f64::from(self.settings.tick_rate.hz())).ceil();
        let ticks = if ticks >= 1.0 { ticks as u64 } else { 1 };
        Tick(self.tick.0.saturating_add(ticks))
    }

    fn backend_failed(&mut self, action: &'static str, err: &BackendError) {
        self.backend_errors += 1;
        warn_backend(self.backend.name(), action, err);
    }
}

impl<B: AudioBackend> fmt::Debug for AudioEngine<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioEngine")
            .field("backend", &self.backend.name())
            .field("settings", &self.settings)
            .field("tick", &self.tick)
            .field("sounds", &self.sounds.len())
            .field("voices", &self.voices.len())
            .field("pending_events", &self.events.len())
            .finish_non_exhaustive()
    }
}

fn active_voice(handle: SoundHandle, voice: &Voice) -> ActiveVoice<'_> {
    ActiveVoice {
        handle,
        sound: &voice.sound,
        emitter: voice.emitter,
        position: voice.position,
        volume: voice.volume,
        pan: voice.pan,
        end_tick: voice.end_tick,
    }
}

fn warn_backend(backend: &str, action: &str, err: &BackendError) {
    tracing::warn!(
        backend,
        action,
        error = %err,
        "audio backend failed; the event log is unaffected"
    );
}

/// Finds `file` in the content folder and decodes it; on failure, says why in the words of a
/// diagnostic's `found`: the content folder's explanation (another letter case on disk, a close
/// name) or the decoder's.
fn decode(root: &ContentRoot, file: &AssetPath) -> Result<Clip, String> {
    let path = root.resolve(file).map_err(|error| error.to_string())?;
    Clip::decode_file(&path)
}

/// The validation problems of every definition, in the definition's file and, when its text is
/// known, at the line of the field.
fn validate(library: &SoundLibrary) -> Vec<Diagnostic> {
    library
        .iter()
        .flat_map(|(id, def)| {
            def.validate()
                .into_iter()
                .map(move |problem| library.place(id, problem))
        })
        .collect()
}

/// A problem with the audio file `files[index]` of the sound `id`, at the line of that string.
fn file_problem(
    library: &SoundLibrary,
    id: &str,
    index: usize,
    file: &AssetPath,
    reason: &str,
) -> Diagnostic {
    let problem = Diagnostic::error(format!("cannot load audio file `{file}`"))
        .field(format!("files[{index}]"))
        .expected("a readable mono or stereo .wav, .ogg, .flac or .mp3 file in content/")
        .found(reason.to_owned());
    library.place(id, problem)
}

fn check_params(params: &PlayParams) -> Result<(), AudioError> {
    if !is_valid_gain(params.volume) {
        return Err(AudioError::InvalidValue {
            what: "play volume",
            expected: "a finite linear gain between 0 and 4",
            found: format!("{:?}", params.volume),
        });
    }
    if !(params.pitch.is_finite() && (MIN_PITCH..=MAX_PITCH).contains(&params.pitch)) {
        return Err(AudioError::InvalidValue {
            what: "play pitch",
            expected: "a finite playback-rate factor between 0.25 and 4",
            found: format!("{:?}", params.pitch),
        });
    }
    if let Some(position) = params.position {
        check_position("play position", position)?;
    }
    Ok(())
}

fn check_position(what: &'static str, position: Vec3) -> Result<(), AudioError> {
    if position.is_finite() {
        Ok(())
    } else {
        Err(AudioError::InvalidValue {
            what,
            expected: "finite coordinates in meters",
            found: format!("{position:?}"),
        })
    }
}

#[cfg(test)]
mod tests;
