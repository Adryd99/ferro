//! When the particles of an emitter are born and which of them live at a time (ADR-0150): the
//! spawn calendar of a cycle (rate and bursts) and the ring pool. CPU code in `f64`, exact and
//! repeatable; the GPU only evaluates the particles this module lists.

use super::curve::ValueRange;
use super::format::ParticleEmitter;
use super::hash::{Stream, particle_random};

/// A burst of the calendar.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Burst {
    /// Seconds into the cycle.
    time: f64,
    /// Particles born.
    count: u64,
    /// Index in the cycle of its first particle.
    first: u64,
    /// Particles of the bursts up to and including this one.
    burst_total: u64,
}

/// The births of one emitter: the cycle's rate spawns at `k / rate` and its bursts, in
/// chronological order; at equal times bursts (in file order) come before the rate spawn.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Schedule {
    duration: f64,
    looping: bool,
    rate: f64,
    /// Rate spawns per cycle: every `k` with `k / rate < duration`.
    rate_count: u64,
    /// Bursts by time (stable, so file order on ties).
    bursts: Vec<Burst>,
    /// Particles per cycle.
    per_cycle: u64,
}

/// A particle alive at the time asked: its spawn index, its age and its lifetime in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LiveParticle {
    pub index: u64,
    pub age: f32,
    pub lifetime: f32,
}

impl Schedule {
    /// The calendar of `emitter` (validated: positive duration, rate and burst times in range).
    pub(crate) fn new(emitter: &ParticleEmitter) -> Self {
        let duration = f64::from(emitter.duration);
        let rate = f64::from(emitter.spawn.rate.max(0.0));
        let rate_count = rate_count_where(rate, u64::MAX, |time| time < duration);
        let mut sorted: Vec<(f64, u64)> = emitter
            .spawn
            .bursts
            .iter()
            .map(|burst| (f64::from(burst.time), u64::from(burst.count)))
            .collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut bursts = Vec::with_capacity(sorted.len());
        let mut burst_total = 0;
        for (time, count) in sorted {
            // Rate spawns strictly before the burst's time come first.
            let rate_before = rate_count_where(rate, rate_count, |t| t < time);
            bursts.push(Burst {
                time,
                count,
                first: rate_before + burst_total,
                burst_total: burst_total + count,
            });
            burst_total += count;
        }
        Self {
            duration,
            looping: emitter.looping,
            rate,
            rate_count,
            bursts,
            per_cycle: rate_count + burst_total,
        }
    }

    /// Particles of one cycle.
    #[cfg(test)]
    pub(crate) fn per_cycle(&self) -> u64 {
        self.per_cycle
    }

    /// Particles of a cycle born at times for which `before(time)` holds (a prefix of the
    /// cycle: `before` is monotonic).
    fn in_cycle(&self, before: impl Fn(f64) -> bool) -> u64 {
        let rate = rate_count_where(self.rate, self.rate_count, &before);
        let bursts: u64 = self
            .bursts
            .iter()
            .take_while(|burst| before(burst.time))
            .map(|burst| burst.count)
            .sum();
        rate + bursts
    }

    /// Particles born at emitter ages for which `before(age)` holds, a prefix of time.
    fn born_where(&self, age: f64, inclusive: bool) -> u64 {
        if self.per_cycle == 0 || age.is_nan() || age < 0.0 {
            return 0;
        }
        let in_cycle = |time: f64| self.in_cycle(|t| if inclusive { t <= time } else { t < time });
        if !self.looping {
            return if age >= self.duration {
                self.per_cycle
            } else {
                in_cycle(age)
            };
        }
        let mut cycle = (age / self.duration).floor();
        let mut rest = age - cycle * self.duration;
        if rest < 0.0 {
            cycle -= 1.0;
            rest += self.duration;
        } else if rest >= self.duration {
            cycle += 1.0;
            rest -= self.duration;
        }
        let whole = if cycle.is_finite() && cycle >= 0.0 {
            // Saturates far beyond any reachable age.
            cycle as u64
        } else {
            0
        };
        // Saturating too: an absurd age (1e18 s) counts every particle there can be.
        whole
            .saturating_mul(self.per_cycle)
            .saturating_add(in_cycle(rest))
    }

    /// Particles born by emitter age `age` (inclusive) and before `stop` (exclusive), if any.
    pub(crate) fn born_by(&self, age: f64, stop: Option<f64>) -> u64 {
        let born = self.born_where(age, true);
        match stop {
            Some(stop) => born.min(self.born_where(stop, false)),
            None => born,
        }
    }

    /// Emitter age at which particle `index` is born.
    pub(crate) fn birth(&self, index: u64) -> f64 {
        if self.per_cycle == 0 {
            return 0.0;
        }
        let cycle = index / self.per_cycle;
        let item = index % self.per_cycle;
        cycle as f64 * self.duration + self.item_time(item)
    }

    /// Seconds into the cycle at which its particle `item` is born.
    fn item_time(&self, item: u64) -> f64 {
        let next = self
            .bursts
            .partition_point(|burst| burst.first + burst.count <= item);
        if let Some(burst) = self.bursts.get(next)
            && burst.first <= item
        {
            return burst.time;
        }
        let bursts_before = next
            .checked_sub(1)
            .map_or(0, |last| self.bursts[last].burst_total);
        let k = item - bursts_before;
        k as f64 / self.rate
    }

    /// The particles alive at emitter age `age` with a pool of `pool` places, oldest first:
    /// among the `pool` born most recently (a newer particle takes the place of the one born
    /// `pool` spawns before it), those younger than their lifetime, drawn from `lifetime` with
    /// the emitter's `seed`.
    pub(crate) fn live(
        &self,
        age: f64,
        stop: Option<f64>,
        pool: u32,
        lifetime: ValueRange,
        seed: u32,
        out: &mut Vec<LiveParticle>,
    ) {
        let start = out.len();
        let born = self.born_by(age, stop);
        let oldest = born.saturating_sub(u64::from(pool));
        let longest = f64::from(lifetime.max.max(lifetime.min));
        for index in (oldest..born).rev() {
            let particle_age = (age - self.birth(index)).max(0.0);
            if particle_age >= longest {
                // Births never go back in time: every older particle is older still.
                break;
            }
            let life = lifetime.lerp(particle_random(seed, index as u32, Stream::Lifetime));
            if particle_age < f64::from(life) {
                out.push(LiveParticle {
                    index,
                    age: particle_age as f32,
                    lifetime: life,
                });
            }
        }
        out[start..].reverse();
    }
}

/// Rate spawns `k < limit` whose time `k / rate` satisfies `before`, a monotonic test: the
/// largest such `k` plus one, found from `floor` and corrected so that the count agrees exactly
/// with the times [`Schedule::item_time`] computes.
fn rate_count_where(rate: f64, limit: u64, before: impl Fn(f64) -> bool) -> u64 {
    if rate.is_nan() || rate <= 0.0 || limit == 0 || !before(0.0) {
        return 0;
    }
    let time = |k: u64| k as f64 / rate;
    // Invariant: `before(time(low))`, and `high` is the limit or fails `before`.
    let mut low = 0_u64;
    let mut step = 1_u64;
    let mut high = loop {
        let candidate = low.saturating_add(step);
        if candidate >= limit {
            break limit;
        }
        if !before(time(candidate)) {
            break candidate;
        }
        low = candidate;
        step = step.saturating_mul(2);
    };
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if before(time(middle)) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low + 1
}

#[cfg(test)]
mod tests {
    use super::{LiveParticle, Schedule};
    use crate::particles::curve::ValueRange;
    use crate::particles::format::{Burst, ParticleEmitter, Spawn};

    fn emitter(rate: f32, bursts: &[(f32, u32)], duration: f32, looping: bool) -> ParticleEmitter {
        ParticleEmitter {
            duration,
            looping,
            spawn: Spawn {
                rate,
                bursts: bursts
                    .iter()
                    .map(|&(time, count)| Burst { time, count })
                    .collect(),
            },
            ..ParticleEmitter::default()
        }
    }

    /// Every birth of `cycles` cycles, by brute force: the rate times and the burst particles,
    /// merged by time with bursts first on ties.
    fn brute_force(emitter: &ParticleEmitter, cycles: u32) -> Vec<f64> {
        let duration = f64::from(emitter.duration);
        let mut items: Vec<(f64, u8, usize)> = Vec::new();
        let rate = f64::from(emitter.spawn.rate);
        if rate > 0.0 {
            let mut k = 0_u64;
            while (k as f64 / rate) < duration {
                items.push((k as f64 / rate, 1, 0));
                k += 1;
            }
        }
        for (order, burst) in emitter.spawn.bursts.iter().enumerate() {
            for _ in 0..burst.count {
                items.push((f64::from(burst.time), 0, order));
            }
        }
        items.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        (0..cycles)
            .flat_map(|cycle| {
                items
                    .iter()
                    .map(move |item| f64::from(cycle) * duration + item.0)
            })
            .collect()
    }

    #[test]
    fn births_merge_rate_and_bursts_in_time_order() {
        let emitter = emitter(2.0, &[(1.0, 2), (0.0, 3)], 2.0, true);
        let schedule = Schedule::new(&emitter);
        assert_eq!(schedule.per_cycle(), 9);
        let expected = brute_force(&emitter, 3);
        let found: Vec<f64> = (0..27).map(|index| schedule.birth(index)).collect();
        assert_eq!(found, expected);
        assert_eq!(
            &found[..9],
            [0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.5],
            "bursts before the rate spawn at the same time"
        );
        // Counts agree with the births at and between them.
        for (index, &birth) in expected.iter().enumerate() {
            let born = schedule.born_by(birth, None);
            assert!(born > index as u64, "particle {index} is born by {birth}");
            assert_eq!(
                schedule.born_by(birth - 1e-9, None),
                expected.iter().filter(|&&b| b < birth - 1e-9).count() as u64
            );
        }
    }

    #[test]
    fn odd_rates_and_durations_match_the_brute_force_calendar() {
        for (rate, duration, bursts) in [
            (3.0, 1.0, vec![]),
            (7.3, 0.9, vec![(0.25, 4)]),
            (60.0, 0.5, vec![(0.0, 1), (0.1, 2), (0.1, 3)]),
            (0.0, 0.3, vec![(0.2, 5), (0.0, 2)]),
        ] {
            let emitter = emitter(rate, &bursts, duration, true);
            let schedule = Schedule::new(&emitter);
            let expected = brute_force(&emitter, 4);
            assert_eq!(schedule.per_cycle() as usize * 4, expected.len());
            for (index, &birth) in expected.iter().enumerate() {
                assert!(
                    (schedule.birth(index as u64) - birth).abs() < 1e-12,
                    "rate {rate}, particle {index}"
                );
            }
        }
    }

    #[test]
    fn one_shot_emitters_stop_after_their_cycle_and_stops_end_births() {
        let once = Schedule::new(&emitter(10.0, &[(0.0, 4)], 0.5, false));
        assert_eq!(once.per_cycle(), 9);
        assert_eq!(once.born_by(-0.1, None), 0, "not started");
        assert_eq!(
            once.born_by(0.0, None),
            5,
            "the burst and the first rate spawn"
        );
        assert_eq!(once.born_by(0.25, None), 7);
        assert_eq!(once.born_by(10.0, None), 9, "one cycle only");
        let looping = Schedule::new(&emitter(10.0, &[], 1.0, true));
        assert_eq!(looping.born_by(2.95, None), 30);
        assert_eq!(
            looping.born_by(2.95, Some(1.5)),
            15,
            "nothing born from the stop on"
        );
        assert_eq!(looping.born_by(2.95, Some(1.55)), 16);
        assert_eq!(
            looping.born_by(1.0, Some(1.0)),
            10,
            "a stop at a birth prevents it"
        );
    }

    #[test]
    fn the_ring_pool_keeps_the_newest_and_lifetimes_end_particles() {
        // 10 per second, each living 0.35 s: about four alive at a time.
        let schedule = Schedule::new(&emitter(10.0, &[], 1.0, true));
        let life = ValueRange::fixed(0.35);
        let mut live = Vec::new();
        schedule.live(2.0, None, 64, life, 9, &mut live);
        let indices: Vec<u64> = live.iter().map(|p| p.index).collect();
        assert_eq!(indices, [17, 18, 19, 20], "oldest first");
        assert!((live[0].age - 0.3).abs() < 1e-6 && live[3].age == 0.0);
        // A pool of two keeps the two newest: the older ones were overwritten.
        live.clear();
        schedule.live(2.0, None, 2, life, 9, &mut live);
        assert_eq!(live.iter().map(|p| p.index).collect::<Vec<_>>(), [19, 20]);
        // Random lifetimes stay in their range and end particles one by one.
        live.clear();
        schedule.live(5.0, None, 64, ValueRange::new(0.1, 0.6), 3, &mut live);
        assert!(!live.is_empty());
        for LiveParticle { age, lifetime, .. } in &live {
            assert!((0.1..=0.6).contains(lifetime) && age < lifetime);
        }
        // Appending keeps what the list held.
        let before = live.len();
        schedule.live(5.0, None, 64, ValueRange::new(0.1, 0.6), 3, &mut live);
        assert_eq!(live.len(), 2 * before);
    }

    #[test]
    fn absurd_ages_saturate_the_count_instead_of_overflowing() {
        // 20 per second in one-second cycles: 1e18 cycles of 20 do not fit in a u64.
        let schedule = Schedule::new(&emitter(20.0, &[], 1.0, true));
        for age in [1.0e18, 1.0e30, f64::MAX] {
            assert_eq!(schedule.born_by(age + 0.5, None), u64::MAX, "{age}");
            let mut live = Vec::new();
            schedule.live(age, None, 64, ValueRange::fixed(1.0), 2, &mut live);
            assert!(live.len() <= 64, "the pool bounds the work at {age}");
        }
        // Ages a game reaches stay exact.
        assert_eq!(schedule.born_by(1.0e9 + 0.5, None), 20_000_000_011);
    }

    #[test]
    fn bursts_live_until_their_lifetime() {
        let schedule = Schedule::new(&emitter(0.0, &[(0.0, 24)], 0.05, false));
        let count = |age: f64, pool: u32| {
            let mut live = Vec::new();
            schedule.live(age, None, pool, ValueRange::fixed(0.5), 1, &mut live);
            live.len()
        };
        assert_eq!(count(0.0, 32), 24);
        assert_eq!(count(0.49, 32), 24);
        assert_eq!(count(0.5, 32), 0, "dead at exactly their lifetime");
        assert_eq!(count(0.2, 16), 16, "a smaller pool keeps the last 16");
        assert_eq!(count(-0.01, 32), 0);
    }
}
