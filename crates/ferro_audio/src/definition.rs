//! Sound event definitions: the content of `sounds/**/*.ron` (ADR-0060).
//!
//! ```ron
//! // sounds/rifle_shot.ron
//! SoundDef(
//!     files: ["sounds/rifle_shot_01.wav", "sounds/rifle_shot_02.wav"],
//!     volume: (0.9, 1.0),   // linear gains: 1.0 = unchanged, 0.5 = -6 dB
//!     pitch: (0.96, 1.04),  // playback-rate factors: 2.0 = one octave up
//!     bus: Sfx,
//!     spatial: (min_distance: 2.0, max_distance: 80.0, rolloff: Inverse),
//! )
//! ```

use ferro_core::{AssetPath, Diagnostic, RonSlice};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::bus::{Bus, MAX_GAIN};
use crate::error::AudioError;
use crate::library::place;

/// Lowest accepted playback-rate factor (two octaves down).
pub const MIN_PITCH: f32 = 0.25;

/// Highest accepted playback-rate factor (two octaves up).
pub const MAX_PITCH: f32 = 4.0;

/// Extensions of the audio files the decoder reads.
pub const AUDIO_EXTENSIONS: [&str; 4] = ["wav", "ogg", "flac", "mp3"];

/// A sound event as declared in a `sounds/*.ron` file: which files can play, how loud, at which
/// pitch, on which bus, and whether it is heard in 3D.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SoundDef {
    /// Audio files relative to `content/`, one per variation; each play picks one at random.
    pub files: Vec<AssetPath>,
    /// Range of the linear gain drawn on every play (1.0 = unchanged, 0.5 = -6 dB).
    #[serde(default)]
    pub volume: ValueRange,
    /// Range of the playback-rate factor drawn on every play (1.0 = original pitch).
    #[serde(default)]
    pub pitch: ValueRange,
    /// Bus the sound plays on: `Sfx` (default), `Music` or `Voice`.
    #[serde(default)]
    pub bus: Bus,
    /// Present for sounds heard in 3D: fades with distance and pans with direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spatial: Option<Spatial>,
    /// Plays until stopped instead of once (music, ambiences).
    #[serde(default, skip_serializing_if = "is_false")]
    pub looping: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A closed interval written as a tuple `(min, max)`; a play draws a value inside it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(from = "(f32, f32)", into = "(f32, f32)")]
pub struct ValueRange {
    /// Smallest value.
    pub min: f32,
    /// Largest value.
    pub max: f32,
}

impl ValueRange {
    /// A range that always gives `value`.
    pub const fn fixed(value: f32) -> Self {
        Self {
            min: value,
            max: value,
        }
    }

    /// The value at `u` in `[0, 1)`: `min + (max - min) * u` (exactly `min` when both are equal).
    pub fn lerp(self, u: f32) -> f32 {
        self.min + (self.max - self.min) * u
    }
}

impl Default for ValueRange {
    fn default() -> Self {
        Self::fixed(1.0)
    }
}

impl From<(f32, f32)> for ValueRange {
    fn from((min, max): (f32, f32)) -> Self {
        Self { min, max }
    }
}

impl From<ValueRange> for (f32, f32) {
    fn from(range: ValueRange) -> Self {
        (range.min, range.max)
    }
}

/// How a 3D sound fades with the distance from the listener (ADR-0062).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Spatial {
    /// Distance in meters up to which the sound plays at full volume (default 1).
    pub min_distance: f32,
    /// Distance in meters from which the sound is silent (default 50).
    pub max_distance: f32,
    /// Shape of the fade between the two distances.
    pub rolloff: Rolloff,
}

impl Default for Spatial {
    fn default() -> Self {
        Self {
            min_distance: 1.0,
            max_distance: 50.0,
            rolloff: Rolloff::Inverse,
        }
    }
}

/// Shape of the volume fade between `min_distance` and `max_distance`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Rolloff {
    /// Straight line from full volume to silence.
    Linear,
    /// Inverse of the distance (`min/d`), offset to reach silence at `max_distance` (default):
    /// loud close by, long quiet tail.
    #[default]
    Inverse,
}

impl SoundDef {
    /// A non-spatial sound with one file and default settings.
    pub fn new(file: AssetPath) -> Self {
        Self {
            files: vec![file],
            volume: ValueRange::default(),
            pitch: ValueRange::default(),
            bus: Bus::default(),
            spatial: None,
            looping: false,
        }
    }

    /// Parses and validates the text of a definition file; `file` names it in the diagnostics
    /// of the [`AudioError::Content`] error, which have the line, the column and the field path
    /// (`spatial.max_distance`, ADR-0093).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, AudioError> {
        let document = RonSlice::document(file, text);
        let def: Self = document
            .parse()
            .map_err(|diagnostic| AudioError::Content(vec![diagnostic]))?;
        let problems = def.validate();
        if problems.is_empty() {
            Ok(def)
        } else {
            Err(AudioError::Content(
                problems
                    .into_iter()
                    .map(|problem| place(&document, problem))
                    .collect(),
            ))
        }
    }

    /// Checks every rule of ADR-0060. The problems name the offending field but no file.
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        self.check_files(&mut problems);
        check_range(
            self.volume,
            (0.0, MAX_GAIN),
            "volume",
            "(min, max) linear gains with 0 <= min <= max <= 4, where 1.0 = unchanged and \
             0.5 = -6 dB",
            &mut problems,
        );
        check_range(
            self.pitch,
            (MIN_PITCH, MAX_PITCH),
            "pitch",
            "(min, max) playback-rate factors with 0.25 <= min <= max <= 4, where 1.0 = original \
             pitch and 2.0 = one octave up",
            &mut problems,
        );
        if self.bus == Bus::Master {
            problems.push(
                Diagnostic::error("sounds cannot play on the master bus")
                    .field("bus")
                    .expected("one of `Sfx`, `Music`, `Voice`")
                    .found("`Master`"),
            );
        }
        if let Some(spatial) = &self.spatial {
            check_spatial(spatial, &mut problems);
        }
        problems
    }

    fn check_files(&self, problems: &mut Vec<Diagnostic>) {
        if self.files.is_empty() {
            problems.push(
                Diagnostic::error("a sound needs at least one audio file")
                    .field("files")
                    .expected("a list of audio files, e.g. [\"sounds/shot_01.wav\"]")
                    .found("[]"),
            );
        }
        for (index, file) in self.files.iter().enumerate() {
            let field = format!("files[{index}]");
            if file.label().is_some() {
                problems.push(
                    Diagnostic::error("an audio file cannot select a part with `#`")
                        .field(field)
                        .expected("a plain file path")
                        .found(format!("`{file}`")),
                );
                continue;
            }
            let supported = file
                .extension()
                .is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.as_str()));
            if !supported {
                problems.push(
                    Diagnostic::error("unsupported audio format")
                        .field(field)
                        .expected("a .wav, .ogg, .flac or .mp3 file")
                        .found(format!("`{file}`")),
                );
            }
        }
    }
}

fn check_range(
    range: ValueRange,
    (low, high): (f32, f32),
    field: &str,
    expected: &str,
    problems: &mut Vec<Diagnostic>,
) {
    let message = if !range.min.is_finite() || !range.max.is_finite() {
        "must be finite numbers"
    } else if range.min > range.max {
        "has its minimum above its maximum"
    } else if range.min < low || range.max > high {
        "is outside the accepted bounds"
    } else {
        return;
    };
    problems.push(
        Diagnostic::error(format!("`{field}` {message}"))
            .field(field)
            .expected(expected)
            .found(format!("({:?}, {:?})", range.min, range.max)),
    );
}

fn check_spatial(spatial: &Spatial, problems: &mut Vec<Diagnostic>) {
    let min = spatial.min_distance;
    if !(min.is_finite() && min > 0.0) {
        problems.push(
            Diagnostic::error("`min_distance` must be a positive distance")
                .field("spatial.min_distance")
                .expected("a distance in meters greater than 0")
                .found(format!("{min:?}")),
        );
    }
    let max = spatial.max_distance;
    if !(max.is_finite() && max > min) {
        problems.push(
            Diagnostic::error("`max_distance` must be beyond `min_distance`")
                .field("spatial.max_distance")
                .expected(format!(
                    "a distance in meters greater than min_distance ({min:?})"
                ))
                .found(format!("{max:?}")),
        );
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, to_ron};

    use super::{Rolloff, SoundDef, Spatial, ValueRange};
    use crate::bus::Bus;

    fn path(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid path")
    }

    fn errors(text: &str) -> Vec<ferro_core::Diagnostic> {
        SoundDef::from_ron(text, "sounds/test.ron")
            .expect_err("must be rejected")
            .into_diagnostics()
    }

    #[test]
    fn parses_a_full_definition() {
        let text = r#"
            // A rifle shot with three variations.
            SoundDef(
                files: ["sounds/shot_01.wav", "sounds/shot_02.ogg", "sounds/shot_03.flac"],
                volume: (0.8, 1.0),
                pitch: (0.95, 1.05),
                bus: Voice,
                spatial: (min_distance: 2.0, max_distance: 80.0, rolloff: Linear),
                looping: true,
            )
        "#;
        let def = SoundDef::from_ron(text, "sounds/shot.ron").expect("valid");
        assert_eq!(def.files.len(), 3);
        assert_eq!(def.files[1], path("sounds/shot_02.ogg"));
        assert_eq!(def.volume, ValueRange { min: 0.8, max: 1.0 });
        assert_eq!(
            def.pitch,
            ValueRange {
                min: 0.95,
                max: 1.05
            }
        );
        assert_eq!(def.bus, Bus::Voice);
        assert_eq!(
            def.spatial,
            Some(Spatial {
                min_distance: 2.0,
                max_distance: 80.0,
                rolloff: Rolloff::Linear
            })
        );
        assert!(def.looping);
    }

    #[test]
    fn omitted_fields_take_their_defaults() {
        let def = SoundDef::from_ron(r#"(files: ["sounds/click.wav"])"#, "sounds/click.ron")
            .expect("valid");
        assert_eq!(def, SoundDef::new(path("sounds/click.wav")));
        assert_eq!(def.volume, ValueRange::fixed(1.0));
        assert_eq!(def.bus, Bus::Sfx);
        assert!(def.spatial.is_none() && !def.looping);

        let spatial = SoundDef::from_ron(
            r#"(files: ["sounds/step.wav"], spatial: (max_distance: 20.0))"#,
            "sounds/step.ron",
        )
        .expect("valid");
        assert_eq!(
            spatial.spatial,
            Some(Spatial {
                max_distance: 20.0,
                ..Spatial::default()
            })
        );
        let all_defaults = SoundDef::from_ron(
            r#"(files: ["sounds/step.wav"], spatial: ())"#,
            "sounds/s.ron",
        )
        .expect("valid");
        assert_eq!(all_defaults.spatial, Some(Spatial::default()));
    }

    #[test]
    fn round_trips_through_ron() {
        let def = SoundDef {
            spatial: Some(Spatial::default()),
            volume: ValueRange {
                min: 0.5,
                max: 0.75,
            },
            ..SoundDef::new(path("sounds/hit.wav"))
        };
        let text = to_ron(&def).expect("serialize");
        assert!(text.starts_with("SoundDef("), "{text}");
        assert!(!text.contains("looping"), "defaults stay implicit: {text}");
        assert_eq!(
            SoundDef::from_ron(&text, "sounds/hit.ron").expect("parse"),
            def
        );
    }

    #[test]
    fn syntax_and_type_errors_come_from_the_parser_with_positions() {
        let problems =
            errors("SoundDef(\n    files: [\"sounds/a.wav\"],\n    volum: (1.0, 1.0),\n)");
        assert_eq!(problems.len(), 1);
        let problem = &problems[0];
        assert_eq!(problem.file.as_deref(), Some("sounds/test.ron"));
        assert_eq!((problem.line, problem.column), (Some(3), Some(5)));
        assert_eq!(
            problem.field.as_deref(),
            Some("volum"),
            "the field path, not the type name"
        );
        assert!(
            problem.message.ends_with("did you mean `volume`?"),
            "{problem}"
        );
        assert!(
            problem
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("`volume`") && e.contains("`spatial`")),
            "{problem}"
        );
        let problems = errors("(files: [\"sounds/a.wav\"], bus: Ui)");
        assert_eq!(problems[0].found.as_deref(), Some("`Ui`"));
        let problems = errors("(files: [\"../a.wav\"])");
        assert!(
            problems[0].message.contains("must not contain"),
            "{}",
            problems[0]
        );
    }

    #[test]
    fn semantic_errors_carry_field_line_and_expectation() {
        let text = "SoundDef(\n    files: [\n        \"sounds/a.wav\",\n        \"sounds/b.aiff\",\n    ],\n    volume: (-6.0, 0.0),\n    pitch: (2.0, 1.0),\n    bus: Master,\n    spatial: (min_distance: 0.0, max_distance: -1.0),\n)";
        let problems = errors(text);
        let by_field = |field: &str| {
            problems
                .iter()
                .find(|p| p.field.as_deref() == Some(field))
                .unwrap_or_else(|| panic!("no problem for {field}: {problems:?}"))
        };
        let format = by_field("files[1]");
        assert_eq!((format.line, format.column), (Some(4), Some(9)));
        assert_eq!(format.found.as_deref(), Some("`sounds/b.aiff`"));
        let volume = by_field("volume");
        assert_eq!(volume.line, Some(6));
        assert_eq!(volume.found.as_deref(), Some("(-6.0, 0.0)"));
        assert!(
            volume
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("linear gains"))
        );
        let pitch = by_field("pitch");
        assert!(
            pitch.message.contains("minimum above its maximum"),
            "{pitch}"
        );
        assert_eq!(by_field("bus").line, Some(8));
        assert_eq!(by_field("spatial.min_distance").line, Some(9));
        assert_eq!(
            by_field("spatial.max_distance").found.as_deref(),
            Some("-1.0")
        );
        assert!(
            problems
                .iter()
                .all(|p| p.file.as_deref() == Some("sounds/test.ron"))
        );
        assert_eq!(problems.len(), 6);
    }

    #[test]
    fn a_field_left_to_its_default_points_at_the_field_that_holds_it() {
        let text =
            "SoundDef(\n    files: [\"sounds/a.wav\"],\n    spatial: (min_distance: 60.0),\n)";
        let problems = errors(text);
        let [problem] = problems.as_slice() else {
            panic!("one problem expected: {problems:?}");
        };
        assert_eq!(problem.field.as_deref(), Some("spatial.max_distance"));
        assert_eq!(
            (problem.line, problem.column),
            (Some(3), Some(5)),
            "`max_distance` keeps its default: the error points at `spatial`"
        );
    }

    #[test]
    fn rejects_empty_lists_labels_and_unit_mistakes() {
        let empty = errors("(files: [])");
        assert_eq!(empty[0].field.as_deref(), Some("files"));
        let label = errors(r#"(files: ["sounds/a.wav#intro"])"#);
        assert!(label[0].message.contains('#'));
        // Percentages and semitones instead of gains and factors.
        assert_eq!(
            errors(r#"(files: ["sounds/a.wav"], volume: (80.0, 100.0))"#).len(),
            1
        );
        assert_eq!(
            errors(r#"(files: ["sounds/a.wav"], pitch: (-2.0, 2.0))"#).len(),
            1
        );
        let nan = SoundDef {
            volume: ValueRange::fixed(f32::NAN),
            ..SoundDef::new(path("sounds/a.wav"))
        };
        assert!(nan.validate()[0].message.contains("finite"));
    }

    #[test]
    fn json_schema_describes_the_format() {
        let schema = serde_json::to_value(schemars::schema_for!(SoundDef)).expect("schema");
        let properties = &schema["properties"];
        for field in ["files", "volume", "pitch", "bus", "spatial", "looping"] {
            assert!(properties.get(field).is_some(), "missing {field}: {schema}");
        }
        assert_eq!(schema["required"], serde_json::json!(["files"]));
        assert_eq!(schema["additionalProperties"], serde_json::json!(false));
    }
}
