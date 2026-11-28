//! Sound event records: one JSON object per line of `out/events.jsonl` (design §9, ADR-0061).
//!
//! A bot 10 m ahead and to the right of a listener at `(0, 1.7, 0)`, with an `Inverse` rolloff
//! between 2 m and 60 m (line broken here for reading):
//!
//! ```json
//! {"kind":"sound_played","tick":120,"handle":3,"sound":"sounds/rifle_shot.ron",
//!  "file":"sounds/rifle_shot_02.wav","emitter":7,"position":[6.0,1.7,-8.0],"distance":10.0,
//!  "bus":"Sfx","volume":0.16034482,"pitch":1.01,"pan":0.6,"attenuation":0.1724138,
//!  "end_tick":184}
//! ```

use ferro_core::math::Vec3;
use ferro_core::{AssetPath, Tick};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::bus::Bus;

/// Identifier of a playing sound (a voice), unique within one engine and increasing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SoundHandle(pub u64);

/// Identifier of the entity a sound comes from (an ECS entity mapped to a number by the caller),
/// used in logs and to derive the play's variation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct EmitterId(pub u64);

/// One entry of the sound event log, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SoundEvent {
    /// A sound started.
    SoundPlayed(SoundPlayed),
    /// A sound was stopped before its end.
    SoundStopped(SoundStopped),
    /// The volume of a bus changed.
    BusVolumeChanged(BusVolumeChanged),
}

impl SoundEvent {
    /// Tick the event happened at.
    pub fn tick(&self) -> Tick {
        match self {
            Self::SoundPlayed(event) => event.tick,
            Self::SoundStopped(event) => event.tick,
            Self::BusVolumeChanged(event) => event.tick,
        }
    }
}

/// A sound started, with every value the backend received.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SoundPlayed {
    /// Tick of the play.
    pub tick: Tick,
    /// Handle of the new voice.
    pub handle: SoundHandle,
    /// Id of the sound event (content path of its definition, e.g. `sounds/rifle_shot.ron`).
    pub sound: String,
    /// Audio file chosen among the variations.
    pub file: AssetPath,
    /// Entity that played it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitter: Option<EmitterId>,
    /// World position in meters, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<[f32; 3]>")]
    pub position: Option<Vec3>,
    /// Distance from the listener in meters, for 3D sounds with a position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    /// Bus the sound plays on.
    pub bus: Bus,
    /// Final linear gain sent to the backend: variation × play parameter × attenuation (the bus
    /// volumes come on top).
    pub volume: f32,
    /// Final playback-rate factor: variation × play parameter.
    pub pitch: f32,
    /// Stereo position in `[-1, 1]` (0 for 2D sounds).
    pub pan: f32,
    /// Linear gain due to the distance (1 for 2D sounds).
    pub attenuation: f32,
    /// True for sounds that repeat until stopped.
    #[serde(default, skip_serializing_if = "is_false")]
    pub looping: bool,
    /// Tick at which the voice ends by itself; absent for looping sounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_tick: Option<Tick>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A sound was stopped before its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SoundStopped {
    /// Tick of the stop.
    pub tick: Tick,
    /// Handle of the stopped voice.
    pub handle: SoundHandle,
    /// Id of the sound event.
    pub sound: String,
}

/// The volume of a bus changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BusVolumeChanged {
    /// Tick of the change.
    pub tick: Tick,
    /// The bus.
    pub bus: Bus,
    /// New linear volume.
    pub volume: f32,
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{AssetPath, Tick};
    use serde_json::json;

    use super::{BusVolumeChanged, EmitterId, SoundEvent, SoundHandle, SoundPlayed, SoundStopped};
    use crate::bus::Bus;

    fn played() -> SoundPlayed {
        SoundPlayed {
            tick: Tick(120),
            handle: SoundHandle(3),
            sound: "sounds/rifle_shot.ron".into(),
            file: AssetPath::parse("sounds/rifle_shot_02.wav").expect("valid"),
            emitter: Some(EmitterId(7)),
            position: Some(Vec3::new(8.0, 1.5, 4.0)),
            distance: Some(9.25),
            bus: Bus::Sfx,
            volume: 0.5,
            pitch: 1.25,
            pan: -0.375,
            attenuation: 0.5,
            looping: false,
            end_tick: Some(Tick(184)),
        }
    }

    #[test]
    fn sound_played_has_the_documented_json_shape() {
        let event = SoundEvent::SoundPlayed(played());
        assert_eq!(
            serde_json::to_value(&event).expect("json"),
            json!({
                "kind": "sound_played", "tick": 120, "handle": 3,
                "sound": "sounds/rifle_shot.ron", "file": "sounds/rifle_shot_02.wav",
                "emitter": 7, "position": [8.0, 1.5, 4.0], "distance": 9.25, "bus": "Sfx",
                "volume": 0.5, "pitch": 1.25, "pan": -0.375, "attenuation": 0.5,
                "end_tick": 184
            })
        );
        assert_eq!(event.tick(), Tick(120));
    }

    #[test]
    fn optional_fields_are_omitted_and_restored() {
        let event = SoundEvent::SoundPlayed(SoundPlayed {
            emitter: None,
            position: None,
            distance: None,
            looping: true,
            end_tick: None,
            ..played()
        });
        let line = serde_json::to_string(&event).expect("json");
        assert!(
            !line.contains("emitter") && !line.contains("end_tick"),
            "{line}"
        );
        assert!(line.contains("\"looping\":true"), "{line}");
        let back: SoundEvent = serde_json::from_str(&line).expect("parse back");
        assert_eq!(back, event);
    }

    #[test]
    fn every_kind_round_trips() {
        let events = [
            SoundEvent::SoundPlayed(played()),
            SoundEvent::SoundStopped(SoundStopped {
                tick: Tick(130),
                handle: SoundHandle(3),
                sound: "sounds/rifle_shot.ron".into(),
            }),
            SoundEvent::BusVolumeChanged(BusVolumeChanged {
                tick: Tick(0),
                bus: Bus::Music,
                volume: 0.25,
            }),
        ];
        for event in events {
            let line = serde_json::to_string(&event).expect("json");
            assert_eq!(
                serde_json::from_str::<SoundEvent>(&line).expect("parse"),
                event
            );
        }
        let stopped = serde_json::to_value(SoundEvent::SoundStopped(SoundStopped {
            tick: Tick(1),
            handle: SoundHandle(2),
            sound: "s.ron".into(),
        }))
        .expect("json");
        assert_eq!(stopped["kind"], "sound_stopped");
    }

    #[test]
    fn the_schema_lists_every_kind() {
        let schema = serde_json::to_string(&schemars::schema_for!(SoundEvent)).expect("schema");
        for kind in ["sound_played", "sound_stopped", "bus_volume_changed"] {
            assert!(schema.contains(kind), "{kind} missing in {schema}");
        }
    }
}
