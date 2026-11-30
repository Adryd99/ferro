//! Particle emitters of a scene (design §6, ADR-0150, ADR-0154): an effect file played at an
//! entity.

use ferro_core::AssetPath;
use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::limits::{Checks, FieldIssue};

/// Plays the particle effect `effect` (`particles/*.ron`) at the entity's `Transform`, with the
/// axes of its file (impacts and smoke along +Y, muzzle flashes along -Z; ADR-0150):
/// `"ParticleEmitter": (effect: "particles/smoke.ron", start_delay: -3.0)`.
///
/// Times are in the scene's time base (ADR-0154): seconds from the start of tick 0, the time of
/// `SimTime::elapsed_secs` at the start of a tick. The effect starts at `start_delay` (negative:
/// before the scene, so a column of smoke is already rising at the first frame); a game that
/// lights an emitter later writes the time it wants there.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParticleEmitter {
    /// The effect file (`particles/smoke.ron`).
    pub effect: AssetPath,
    /// Whether the emitter plays; `false` draws nothing.
    #[serde(default = "playing")]
    pub autoplay: bool,
    /// Starts the effect again each time a run ends (`ParticleEffect::end_time`), the seed one
    /// higher at each run; an effect whose emitters loop never ends and ignores it.
    #[serde(default)]
    pub looping: bool,
    /// Seed of the instance, combined with the seeds of the effect's emitters (ADR-0150).
    #[serde(default)]
    pub seed: u32,
    /// Scene time in seconds at which the effect starts (finite; negative starts it before the
    /// scene).
    #[serde(default)]
    pub start_delay: f32,
}

fn playing() -> bool {
    true
}

impl ParticleEmitter {
    /// An emitter of `effect` that plays from the start of the scene, once, with seed 0.
    pub fn new(effect: AssetPath) -> Self {
        Self {
            effect,
            autoplay: true,
            looping: false,
            seed: 0,
            start_delay: 0.0,
        }
    }

    /// Every field outside its valid range.
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        checks.require(
            "start_delay",
            self.start_delay.is_finite(),
            "a finite time in seconds",
            self.start_delay,
        );
        checks.finish()
    }

    /// The run of the effect shown at scene time `time`, for an effect that ends `end_time`
    /// seconds after it starts (`None`: one that loops): its start time and seed. `None` when
    /// the emitter is off, before its start, and after its run when it does not loop (an end
    /// time that is not a positive finite number counts as one that never ends).
    pub fn run_at(&self, time: f64, end_time: Option<f32>) -> Option<(f64, u32)> {
        let start = f64::from(self.start_delay);
        if !self.autoplay || !start.is_finite() || time.is_nan() || time < start {
            return None;
        }
        let Some(end) = end_time
            .map(f64::from)
            .filter(|end| end.is_finite() && *end > 0.0)
        else {
            return Some((start, self.seed));
        };
        let age = time - start;
        if !self.looping {
            return (age <= end).then_some((start, self.seed));
        }
        let run = (age / end).floor();
        // The seed goes up by one per run, wrapping: the run index modulo 2^32 (a cast alone
        // would saturate, giving every run after the 2^32nd the same seed). The start stays
        // exact enough for an image.
        let seed = self.seed.wrapping_add((run % 4_294_967_296.0) as u32);
        Some((start + run * end, seed))
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, RonSlice};

    use super::ParticleEmitter;

    fn smoke() -> AssetPath {
        AssetPath::parse("particles/smoke.ron").expect("a path")
    }

    #[test]
    fn a_written_emitter_plays_once_from_the_start() {
        let emitter: ParticleEmitter =
            RonSlice::document("s.ron", r#"(effect: "particles/smoke.ron")"#)
                .parse()
                .expect("valid");
        assert_eq!(emitter, ParticleEmitter::new(smoke()));
        assert!(emitter.autoplay && !emitter.looping);
        assert_eq!((emitter.seed, emitter.start_delay), (0, 0.0));
        assert!(emitter.issues().is_empty());
        let typo = RonSlice::document("s.ron", r#"(effect: "particles/smoke.ron", seeds: 3)"#)
            .parse::<ParticleEmitter>()
            .expect_err("typo");
        assert!(
            typo.message.contains("did you mean `seed`?"),
            "{}",
            typo.message
        );
        let missing = RonSlice::document("s.ron", "(seed: 3)")
            .parse::<ParticleEmitter>()
            .expect_err("no effect");
        assert!(missing.message.contains("effect"), "{}", missing.message);
        let broken = ParticleEmitter {
            start_delay: f32::INFINITY,
            ..ParticleEmitter::new(smoke())
        };
        assert_eq!(broken.issues()[0].field, "start_delay");
    }

    #[test]
    fn runs_start_end_and_repeat_with_the_next_seed() {
        let once = ParticleEmitter {
            seed: 7,
            start_delay: 2.0,
            ..ParticleEmitter::new(smoke())
        };
        assert_eq!(once.run_at(1.5, Some(1.0)), None, "not started");
        assert_eq!(once.run_at(2.0, Some(1.0)), Some((2.0, 7)));
        assert_eq!(
            once.run_at(3.0, Some(1.0)),
            Some((2.0, 7)),
            "the last instant"
        );
        assert_eq!(once.run_at(3.25, Some(1.0)), None, "over");
        assert_eq!(
            once.run_at(500.0, None),
            Some((2.0, 7)),
            "a looping effect never ends"
        );
        let repeated = ParticleEmitter {
            looping: true,
            ..once.clone()
        };
        assert_eq!(repeated.run_at(2.5, Some(1.0)), Some((2.0, 7)));
        assert_eq!(repeated.run_at(3.0, Some(1.0)), Some((3.0, 8)), "a new run");
        assert_eq!(repeated.run_at(5.75, Some(1.0)), Some((5.0, 10)));
        assert_eq!(repeated.run_at(1.0, Some(1.0)), None);
        // Run 2^32 + 3 has the seed of run 3: the seed wraps instead of sticking at u32::MAX.
        assert_eq!(
            repeated.run_at(4_294_967_301.5, Some(1.0)),
            Some((4_294_967_301.0, 10))
        );
        let off = ParticleEmitter {
            autoplay: false,
            ..repeated
        };
        assert_eq!(off.run_at(2.5, Some(1.0)), None, "switched off");
        let early = ParticleEmitter {
            start_delay: -3.0,
            ..ParticleEmitter::new(smoke())
        };
        assert_eq!(early.run_at(0.0, None), Some((-3.0, 0)), "pre-warmed smoke");
        assert_eq!(early.run_at(f64::NAN, None), None);
    }
}
