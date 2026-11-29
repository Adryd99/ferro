//! Difficulty presets (ADR-0172): the bot's parameters of a session, the component of the
//! files in `difficulty/`, and the draws a round makes from them.

use ferro_core::Rng;
use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::Peek;
use crate::problem::{Problem, ordered, positive};

/// The bot of a session at a difficulty: `difficulty/medium.ron` is
/// `Prefab(components: { "Difficulty": (...) })`, instanced by a session as its child
/// `difficulty`, whose `overrides` change single fields (ADR-0091).
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Difficulty {
    /// `(min, max)`: the bot's reaction time in milliseconds, drawn every round.
    pub reaction_ms: [u32; 2],
    /// Chance that a shot of the bot hits the player, in [0, 1].
    pub accuracy: f32,
    /// How fast the bot moves out of cover and back, in meters per second.
    pub peek_speed: f32,
    /// Weights of the peek drawn every round.
    pub peek_weights: PeekWeights,
    /// `(min, max)`: how long a wide or shoulder peek stays out, in milliseconds.
    pub peek_pause_ms: [u32; 2],
    /// `(min, max)`: how long the bot waits behind cover before every peek, in milliseconds.
    pub cover_pause_ms: [u32; 2],
    /// Time between two shots of the bot, in milliseconds.
    pub fire_interval_ms: u32,
    /// Damage of a hit of the bot on the player.
    pub damage: u32,
}

/// Weights of the four peeks: `(wide: 3, jiggle: 2, shoulder: 1, hold: 1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeekWeights {
    /// Weight of [`Peek::Wide`].
    #[serde(default)]
    pub wide: u32,
    /// Weight of [`Peek::Jiggle`].
    #[serde(default)]
    pub jiggle: u32,
    /// Weight of [`Peek::Shoulder`].
    #[serde(default)]
    pub shoulder: u32,
    /// Weight of [`Peek::Hold`].
    #[serde(default)]
    pub hold: u32,
}

impl PeekWeights {
    /// The weight of `peek`.
    pub fn of(&self, peek: Peek) -> u32 {
        match peek {
            Peek::Wide => self.wide,
            Peek::Jiggle => self.jiggle,
            Peek::Shoulder => self.shoulder,
            Peek::Hold => self.hold,
        }
    }

    /// The sum of the weights.
    pub fn total(&self) -> u64 {
        Peek::ALL.iter().map(|&peek| u64::from(self.of(peek))).sum()
    }

    /// A peek drawn with these weights: one draw of `rng`, `range(0..total)`, then the peek
    /// whose cumulative weight passes it in the order wide, jiggle, shoulder, hold. With no
    /// weight at all, a hold without a draw.
    pub fn draw(&self, rng: &mut Rng) -> Peek {
        let total = self.total();
        if total == 0 {
            return Peek::Hold;
        }
        let mut pick = rng.range(0..total);
        for peek in Peek::ALL {
            let weight = u64::from(self.of(peek));
            if pick < weight {
                return peek;
            }
            pick -= weight;
        }
        Peek::Hold
    }
}

/// A value of `(min, max)` drawn with `rng` (one draw, `range(min..=max)`), the bounds in
/// either order.
pub fn draw_ms(range: [u32; 2], rng: &mut Rng) -> u32 {
    let (low, high) = (range[0].min(range[1]), range[0].max(range[1]));
    rng.range(low..=high)
}

impl Difficulty {
    /// The values a session cannot use: unordered ranges, an accuracy outside [0, 1], a speed
    /// or interval that is not positive, no peek with a weight.
    pub fn problems(&self) -> Vec<Problem> {
        let mut problems: Vec<Problem> = [
            ordered("Difficulty.reaction_ms", self.reaction_ms),
            ordered("Difficulty.peek_pause_ms", self.peek_pause_ms),
            ordered("Difficulty.cover_pause_ms", self.cover_pause_ms),
            positive("Difficulty.peek_speed", self.peek_speed),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !(0.0..=1.0).contains(&self.accuracy) {
            problems.push(Problem::new(
                "Difficulty.accuracy",
                "a chance in [0, 1]",
                self.accuracy,
            ));
        }
        if self.fire_interval_ms == 0 {
            problems.push(Problem::new(
                "Difficulty.fire_interval_ms",
                "at least 1 ms",
                0,
            ));
        }
        if self.peek_weights.total() == 0 {
            problems.push(Problem::new(
                "Difficulty.peek_weights",
                "at least one peek with a weight above 0",
                "every weight 0",
            ));
        }
        problems
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;

    use ferro_core::Rng;

    use super::{Difficulty, PeekWeights, draw_ms};
    use crate::components::Peek;

    pub(crate) fn medium() -> Difficulty {
        Difficulty {
            reaction_ms: [250, 350],
            accuracy: 0.3,
            peek_speed: 4.0,
            peek_weights: PeekWeights {
                wide: 3,
                jiggle: 2,
                shoulder: 1,
                hold: 1,
            },
            peek_pause_ms: [300, 600],
            cover_pause_ms: [400, 900],
            fire_interval_ms: 150,
            damage: 30,
        }
    }

    #[test]
    fn peeks_are_drawn_by_weight() {
        let weights = medium().peek_weights;
        let mut rng = Rng::from_seed(5);
        let mut counts = BTreeMap::new();
        for _ in 0..7000 {
            *counts.entry(weights.draw(&mut rng)).or_insert(0_u32) += 1;
        }
        let share = |peek: Peek| f64::from(counts[&peek]) / 7000.0;
        for (peek, expected) in [
            (Peek::Wide, 3.0 / 7.0),
            (Peek::Jiggle, 2.0 / 7.0),
            (Peek::Shoulder, 1.0 / 7.0),
            (Peek::Hold, 1.0 / 7.0),
        ] {
            assert!(
                (share(peek) - expected).abs() < 0.02,
                "{peek:?}: {} vs {expected}",
                share(peek)
            );
        }
        let only_jiggle = PeekWeights {
            jiggle: 1,
            ..PeekWeights::default()
        };
        assert!((0..50).all(|_| only_jiggle.draw(&mut rng) == Peek::Jiggle));
        assert_eq!(PeekWeights::default().draw(&mut rng), Peek::Hold);
    }

    #[test]
    fn ranges_are_inclusive_in_either_order() {
        let mut rng = Rng::from_seed(1);
        let draws: Vec<u32> = (0..200).map(|_| draw_ms([300, 200], &mut rng)).collect();
        assert!(draws.iter().all(|ms| (200..=300).contains(ms)));
        assert_eq!(draw_ms([7, 7], &mut rng), 7);
    }

    #[test]
    fn a_preset_reads_from_ron_and_reports_what_a_session_cannot_use() {
        let preset: Difficulty = ferro_core::from_ron(
            "(reaction_ms: (250, 350), accuracy: 0.3, peek_speed: 4.0,
              peek_weights: (wide: 3, jiggle: 2, shoulder: 1, hold: 1),
              peek_pause_ms: (300, 600), cover_pause_ms: (400, 900),
              fire_interval_ms: 150, damage: 30)",
            "difficulty/medium.ron",
        )
        .expect("a preset");
        assert_eq!(preset, medium());
        assert!(preset.problems().is_empty());
        let broken = Difficulty {
            reaction_ms: [400, 300],
            accuracy: 1.5,
            peek_speed: 0.0,
            peek_weights: PeekWeights::default(),
            fire_interval_ms: 0,
            ..medium()
        };
        let fields: Vec<String> = broken.problems().into_iter().map(|p| p.field).collect();
        assert_eq!(
            fields,
            [
                "Difficulty.reaction_ms",
                "Difficulty.peek_speed",
                "Difficulty.accuracy",
                "Difficulty.fire_interval_ms",
                "Difficulty.peek_weights"
            ]
        );
    }
}
