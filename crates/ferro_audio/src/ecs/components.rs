//! The registered components of the audio integration: plain data written by the game and the
//! scenes, only read by the audio systems (ADR-0007, ADR-0063).

use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Marks the entity whose `Transform` is the listener, usually the player's camera. The
/// listener is the first entity in entity order with both this and a `Transform` (one without
/// `Transform` is reported once); with none, the listener stays where it was.
#[derive(
    Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq,
)]
#[serde(deny_unknown_fields)]
pub struct AudioListener {}

/// A sound the entity keeps playing from its `Transform` while it has this component, e.g. a
/// looping hum that follows a moving target.
///
/// The audio systems start it, move it with the entity every tick, start it again when it ends
/// (a sound that does not loop repeats, with a new variation), restart it when the value
/// changes and stop it once the component or the entity is gone. `StopSound` requests do not
/// touch it: remove the component instead.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AudioEmitter {
    /// Id of the sound event: the content path of its definition (`sounds/generator.ron`).
    pub sound: String,
    /// Linear gain multiplied into the drawn volume (1.0 = unchanged, at most 4).
    #[serde(default = "unity")]
    pub volume: f32,
    /// Playback-rate factor multiplied into the drawn pitch (1.0 = unchanged, 0.25 to 4).
    #[serde(default = "unity")]
    pub pitch: f32,
}

impl AudioEmitter {
    /// An emitter of `sound` with unchanged volume and pitch.
    pub fn new(sound: impl Into<String>) -> Self {
        Self {
            sound: sound.into(),
            volume: 1.0,
            pitch: 1.0,
        }
    }

    /// The same emitter with a gain multiplier.
    pub fn with_volume(self, volume: f32) -> Self {
        Self { volume, ..self }
    }

    /// The same emitter with a pitch multiplier.
    pub fn with_pitch(self, pitch: f32) -> Self {
        Self { pitch, ..self }
    }

    /// True when `other` plays the same sound the same way: compared bit by bit, so that a
    /// value never differs from itself (not even NaN, which the engine refuses once).
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.sound == other.sound
            && self.volume.to_bits() == other.volume.to_bits()
            && self.pitch.to_bits() == other.pitch.to_bits()
    }
}

/// The default multiplier: unchanged.
fn unity() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use ferro_ecs::Component;
    use serde_json::json;

    use super::{AudioEmitter, AudioListener};

    #[test]
    fn components_have_stable_names_and_plain_json() {
        assert_eq!(
            (AudioListener::NAME, AudioEmitter::NAME),
            ("AudioListener", "AudioEmitter")
        );
        assert_eq!(
            serde_json::to_value(AudioListener {}).expect("json"),
            json!({})
        );
        let emitter = AudioEmitter::new("sounds/hum.ron").with_volume(0.5);
        assert_eq!(
            serde_json::to_value(&emitter).expect("json"),
            json!({"sound": "sounds/hum.ron", "volume": 0.5, "pitch": 1.0})
        );
    }

    #[test]
    fn missing_multipliers_default_to_unity_and_typos_are_rejected() {
        let emitter: AudioEmitter =
            serde_json::from_value(json!({"sound": "sounds/hum.ron"})).expect("defaults");
        assert_eq!(emitter, AudioEmitter::new("sounds/hum.ron"));
        let typo = serde_json::from_value::<AudioEmitter>(json!({"sound": "a.ron", "volum": 1}));
        assert!(typo.is_err(), "unknown fields are errors");
        assert!(serde_json::from_value::<AudioListener>(json!({"x": 1})).is_err());
        let schema = serde_json::to_value(schemars::schema_for!(AudioEmitter)).expect("schema");
        assert_eq!(schema["required"], json!(["sound"]));
        assert_eq!(schema["properties"]["volume"]["default"], json!(1.0));
    }

    #[test]
    fn sameness_is_bitwise() {
        let hum = AudioEmitter::new("sounds/hum.ron");
        assert!(hum.same_as(&hum.clone()));
        assert!(!hum.same_as(&hum.clone().with_pitch(1.5)));
        assert!(!hum.same_as(&AudioEmitter::new("sounds/fan.ron")));
        let broken = hum.with_volume(f32::NAN);
        assert!(broken.same_as(&broken.clone()), "NaN is not a change");
    }
}
