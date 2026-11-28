//! Play and stop requests: registered events that gameplay sends instead of calling the engine,
//! so that the simulation is the same with or without audio (ADR-0063).

use ferro_core::math::Vec3;
use ferro_ecs::{Entity, Event};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Asks the audio systems to play a sound in this tick.
///
/// Without `position` the sound is heard from the emitter's `Transform`, if it has one, or at
/// the listener. The sound does not follow the emitter afterwards (use an `AudioEmitter` for
/// that): it stays where it started, as the log says.
#[derive(Event, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlaySound {
    /// Id of the sound event: the content path of its definition (`sounds/rifle_shot.ron`).
    pub sound: String,
    /// Entity that plays the sound: named in the log and part of the variation seed.
    #[event(entity)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitter: Option<Entity>,
    /// World position in meters; default: the emitter's position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<[f32; 3]>")]
    pub position: Option<Vec3>,
    /// Linear gain multiplied into the drawn volume (1.0 = unchanged, at most 4).
    #[serde(default = "unity")]
    pub volume: f32,
    /// Playback-rate factor multiplied into the drawn pitch (1.0 = unchanged, 0.25 to 4).
    #[serde(default = "unity")]
    pub pitch: f32,
}

impl PlaySound {
    /// A request to play `sound` without emitter, position or multipliers.
    pub fn new(sound: impl Into<String>) -> Self {
        Self {
            sound: sound.into(),
            emitter: None,
            position: None,
            volume: 1.0,
            pitch: 1.0,
        }
    }

    /// The same request played by `emitter` (heard from its position unless one is given).
    pub fn with_emitter(self, emitter: Entity) -> Self {
        Self {
            emitter: Some(emitter),
            ..self
        }
    }

    /// The same request heard from `position`.
    pub fn at(self, position: Vec3) -> Self {
        Self {
            position: Some(position),
            ..self
        }
    }

    /// The same request with a gain multiplier.
    pub fn with_volume(self, volume: f32) -> Self {
        Self { volume, ..self }
    }

    /// The same request with a pitch multiplier.
    pub fn with_pitch(self, pitch: f32) -> Self {
        Self { pitch, ..self }
    }
}

/// Asks the audio systems to stop the sounds started by [`PlaySound`] requests that match both
/// filters; a filter left out matches everything, so [`StopSound::all`] stops every requested
/// sound. Sounds of `AudioEmitter` components and sounds played directly on the engine are not
/// affected.
#[derive(Event, Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StopSound {
    /// Only the sounds played by this entity; every emitter (and none) when absent.
    #[event(entity)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitter: Option<Entity>,
    /// Only the voices of this sound event (content path); every sound when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
}

impl StopSound {
    /// A request that stops every sound started by a request.
    pub fn all() -> Self {
        Self::default()
    }

    /// The same request limited to the sounds played by `emitter`.
    pub fn with_emitter(self, emitter: Entity) -> Self {
        Self {
            emitter: Some(emitter),
            ..self
        }
    }

    /// The same request limited to the voices of `sound`.
    pub fn with_sound(self, sound: impl Into<String>) -> Self {
        Self {
            sound: Some(sound.into()),
            ..self
        }
    }
}

/// The default multiplier: unchanged.
fn unity() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_ecs::{Entity, Event};
    use serde_json::json;

    use super::{PlaySound, StopSound};

    #[test]
    fn play_requests_name_their_emitter_and_serialize_compactly() {
        let bot = Entity::from_raw(3, 1);
        let request = PlaySound::new("sounds/rifle_shot.ron")
            .with_emitter(bot)
            .at(Vec3::new(1.0, 2.0, 3.0))
            .with_volume(0.5)
            .with_pitch(1.25);
        assert_eq!(PlaySound::NAME, "PlaySound");
        assert_eq!(request.entity(), Some(bot));
        assert_eq!(request.by(), None);
        assert_eq!(
            serde_json::to_value(&request).expect("json"),
            json!({
                "sound": "sounds/rifle_shot.ron", "emitter": "3v1", "position": [1.0, 2.0, 3.0],
                "volume": 0.5, "pitch": 1.25
            })
        );
        let plain: PlaySound =
            serde_json::from_value(json!({"sound": "sounds/hit.ron"})).expect("defaults");
        assert_eq!(plain, PlaySound::new("sounds/hit.ron"));
        assert_eq!(plain.entity(), None);
        assert!(serde_json::from_value::<PlaySound>(json!({"sound": "a", "volum": 1})).is_err());
    }

    #[test]
    fn stop_requests_are_filters() {
        assert_eq!(StopSound::NAME, "StopSound");
        assert_eq!(
            serde_json::to_value(StopSound::all()).expect("json"),
            json!({})
        );
        let bot = Entity::from_raw(2, 0);
        let request = StopSound::all()
            .with_emitter(bot)
            .with_sound("sounds/reload.ron");
        assert_eq!(request.entity(), Some(bot));
        assert_eq!(
            serde_json::to_value(&request).expect("json"),
            json!({"emitter": "2v0", "sound": "sounds/reload.ron"})
        );
        let back: StopSound =
            serde_json::from_value(json!({"sound": "sounds/music.ron"})).expect("parse");
        assert_eq!(back, StopSound::all().with_sound("sounds/music.ron"));
    }
}
