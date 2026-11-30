//! The engine's shot effects (ADR-0155): every `Shot` of a shooter with `ShotEffects` becomes a
//! record of what its effects show (muzzle, tracer, impact or blood), a bullet hole on world
//! geometry and a sound request. Records and holes are presentation state in a resource that is
//! never registered (ADR-0007); the sound is a request of the simulation (ADR-0063).

use std::collections::VecDeque;

use ferro_audio::PlaySound;
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, SimTime, Tick, TickRate};
use ferro_ecs::{Entity, Resource, World};
use ferro_render::DecalDesc;
use ferro_render::decals::DecalRing;
use ferro_scene::ShotEffects;

use super::event::Shot;
use super::weapon::Hitscan;
use crate::render::convert;

/// Name of [`shot_effects`] in the schedule.
pub const SHOT_EFFECTS: &str = "gameplay_shot_effects";

/// Name of the restore hook [`reset_shot_effects`] (`AppBuilder::add_restore`, ADR-0097).
pub const SHOT_EFFECTS_RESET: &str = "gameplay_shot_effects_reset";

/// Shots whose effects the state keeps for the extract: more than six seconds at ten shots per
/// second, longer than every shot effect lasts.
pub const MAX_SHOT_RECORDS: usize = 64;

/// How far the tracer of a missed shot flies when the shooter has no valid `Hitscan` range, in
/// meters.
const MISS_RANGE_M: f32 = 100.0;

/// Turn of each bullet hole from the one before around the surface normal, in degrees: the
/// golden angle, so that neighbouring holes never look alike.
const HOLE_SPIN_DEGREES: f32 = 137.507_77;

/// Scene time in seconds of an event of tick `tick` at the fraction `at` of the tick (ADR-0154):
/// tick `T` lasts from `T / rate` to `(T + 1) / rate`.
pub fn event_time(tick: Tick, at: f32, rate: TickRate) -> f64 {
    let at = if at.is_finite() {
        f64::from(at.clamp(0.0, 1.0))
    } else {
        0.0
    };
    (tick.0 as f64 + at) / f64::from(rate.hz())
}

/// What a shot hit, for its effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    /// World geometry: impact effects and a bullet hole.
    World,
    /// A hitbox, a character: blood.
    Character,
}

/// Where the round of a shot arrived.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitEffect {
    /// What it hit.
    pub kind: HitKind,
    /// The impact point.
    pub point: Vec3,
    /// Unit normal of the surface (the way back along the shot when the shot had none, or one
    /// that is zero or not finite).
    pub normal: Vec3,
}

/// One shot as its effects show it (ADR-0155): plain data computed from the `Shot` event and the
/// shooter's `ShotEffects` in the tick of the shot.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotRecord {
    /// The shot's number among the shots with effects: the seed of its instances.
    pub number: u32,
    /// The tick of the shot.
    pub tick: Tick,
    /// The shooter.
    pub shooter: Entity,
    /// Scene time of the press ([`event_time`]): when the muzzle effects and the tracer start.
    pub time: f64,
    /// Where the muzzle was: the eye of the shot moved by `ShotEffects::muzzle_offset` along the
    /// axes of the view.
    pub muzzle: Vec3,
    /// Unit direction of the shot.
    pub direction: Vec3,
    /// Way of the tracer, from the muzzle towards the point hit (or the end of the range); none
    /// when the hit is nearer than the muzzle.
    pub tracer_way: Option<Vec3>,
    /// Scene time at which the round arrives (hits only): the tracer goes, the impact starts.
    pub arrival: Option<f64>,
    /// What the shot hit; none for a miss.
    pub hit: Option<HitEffect>,
    /// The muzzle effects.
    pub muzzle_effects: Vec<AssetPath>,
    /// The tracer effect.
    pub tracer_effect: Option<AssetPath>,
    /// The effects where the round arrives: `impact` on the world, `blood` on a character.
    pub hit_effects: Vec<AssetPath>,
}

/// The presentation state of the shots (ADR-0155): the records of the last
/// [`MAX_SHOT_RECORDS`] shots with effects, the ring of bullet holes and the count of shots. A
/// resource that is never registered: in no snapshot and no state hash. Only [`shot_effects`]
/// writes it, the extract reads it and [`reset_shot_effects`] removes it after a restore.
#[derive(Debug, Clone, Default)]
pub struct ShotEffectsState {
    shots: VecDeque<ShotRecord>,
    holes: DecalRing,
    fired: u32,
}

impl Resource for ShotEffectsState {
    const NAME: &'static str = "ShotEffectsState";
}

impl ShotEffectsState {
    /// The kept shot records, oldest first.
    pub fn shots(&self) -> impl ExactSizeIterator<Item = &ShotRecord> {
        self.shots.iter()
    }

    /// The bullet holes, oldest first (the renderer's ring, ADR-0153).
    pub fn holes(&self) -> &DecalRing {
        &self.holes
    }

    /// Shots with effects seen so far (wrapping): the number of the next one.
    pub fn fired(&self) -> u32 {
        self.fired
    }

    fn push(&mut self, record: ShotRecord) {
        while self.shots.len() >= MAX_SHOT_RECORDS {
            self.shots.pop_front();
        }
        self.shots.push_back(record);
    }
}

/// `gameplay_shot_effects` (phase `PostUpdate`, right after `propagate_transforms`): for every
/// `Shot` sent in this tick so far, in send order, whose shooter has a `ShotEffects` with
/// anything in it, records its effects in the [`ShotEffectsState`] (inserted at the first one),
/// pushes its bullet hole on world geometry into the ring and sends the `PlaySound` of its
/// sound from the eye of the shot (when the audio's events are registered). Values out of range
/// fall back to what is safe (no hole, the muzzle at the eye, the default tracer speed); the
/// extract reports them.
pub fn shot_effects(world: &mut World) {
    if !world.contains_event::<Shot>() {
        return;
    }
    let Some(time) = world.get_resource::<SimTime>().map(|time| *time) else {
        return;
    };
    let shots: Vec<Shot> = world.events::<Shot>().to_vec();
    let mut fired = Vec::new();
    for shot in shots {
        let Some(effects) = world.get::<ShotEffects>(shot.by).map(|e| e.clone()) else {
            continue;
        };
        if effects.is_empty() {
            continue;
        }
        let range = world
            .get::<Hitscan>(shot.by)
            .map(|weapon| weapon.range_m)
            .filter(|range| range.is_finite() && *range > 0.0)
            .unwrap_or(MISS_RANGE_M);
        fired.push((shot, effects, range));
    }
    if fired.is_empty() {
        return;
    }
    if !world.contains_resource::<ShotEffectsState>() {
        world.insert_resource(ShotEffectsState::default());
    }
    let sounds = world.contains_event::<PlaySound>();
    let mut requests = Vec::new();
    {
        let mut state = world.resource_mut::<ShotEffectsState>();
        for (shot, effects, range) in fired {
            let number = state.fired;
            state.fired = number.wrapping_add(1);
            let (record, hole) = record(&shot, &effects, range, number, time.rate);
            if let Some(hole) = hole {
                state.holes.push(hole);
            }
            state.push(record);
            if let Some(sound) = effects.sound.as_ref().filter(|_| sounds) {
                requests.push(
                    PlaySound::new(sound.to_string())
                        .with_emitter(shot.by)
                        .at(shot.origin),
                );
            }
        }
    }
    for request in requests {
        world.send_event(request);
    }
}

/// `gameplay_shot_effects_reset`, the restore hook of [`SHOT_EFFECTS_RESET`]: removes the
/// [`ShotEffectsState`], so that after `App::restore` (to an earlier or a later snapshot) no
/// shot of the other timeline shows and the next shot is number 0 again (ADR-0155). The state is
/// not registered, so the state hash does not change.
pub fn reset_shot_effects(world: &mut World) {
    world.remove_resource::<ShotEffectsState>();
}

/// The record of `shot` with `effects` (the shooter's weapon reaching `range` meters) and its
/// bullet hole, if it leaves one the renderer can draw.
fn record(
    shot: &Shot,
    effects: &ShotEffects,
    range: f32,
    number: u32,
    rate: TickRate,
) -> (ShotRecord, Option<DecalDesc>) {
    let time = event_time(shot.tick, shot.at, rate);
    let direction = shot.direction.normalize_or(Vec3::NEG_Z);
    let muzzle = muzzle(shot.origin, direction, effects.muzzle_offset);
    let hit = shot.point.and_then(|point| {
        let kind = match (shot.entity, &shot.part) {
            (Some(_), Some(_)) => HitKind::Character,
            (Some(_), None) => HitKind::World,
            (None, _) => return None,
        };
        let normal = shot
            .normal
            .map_or(-direction, |normal| normal.normalize_or(-direction));
        Some(HitEffect {
            kind,
            point,
            normal,
        })
    });
    let target = hit.map_or(shot.origin + direction * range, |hit| hit.point);
    let way = target - muzzle;
    let tracer_way = (way.length_squared() > 1e-8 && way.dot(direction) > 0.0).then_some(way);
    // A way too long for an `f32` length has no finite flight: the round arrives at once.
    let flight = tracer_way.map_or(0.0, |way| f64::from(way.length() / effects.round_speed()));
    let arrival = hit.map(|_| time + if flight.is_finite() { flight } else { 0.0 });
    let hit_effects = match hit.map(|hit| hit.kind) {
        Some(HitKind::World) => effects.impact.clone(),
        Some(HitKind::Character) => effects.blood.clone(),
        None => Vec::new(),
    };
    let hole = match (hit, arrival, &effects.hole) {
        (Some(hit), Some(arrival), Some(hole))
            if hit.kind == HitKind::World && hole.issues().is_empty() =>
        {
            let spin = (number % 360) as f32 * HOLE_SPIN_DEGREES % 360.0;
            convert::bullet_hole(hole, hit.point, hit.normal, arrival, spin)
        }
        _ => None,
    };
    let record = ShotRecord {
        number,
        tick: shot.tick,
        shooter: shot.by,
        time,
        muzzle,
        direction,
        tracer_way,
        arrival,
        hit,
        muzzle_effects: effects.muzzle.clone(),
        tracer_effect: effects.tracer.clone(),
        hit_effects,
    };
    (record, hole)
}

/// The muzzle of a shot from `eye` along `forward` (unit): `offset` meters along the axes of the
/// view, +X right, +Y up and -Z forward (a vertical shot takes +X as its right). A non-finite
/// offset leaves the muzzle at the eye.
pub fn muzzle(eye: Vec3, forward: Vec3, offset: [f32; 3]) -> Vec3 {
    let offset = Vec3::from_array(offset);
    if !offset.is_finite() {
        return eye;
    }
    let right = forward.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(forward);
    eye + right * offset.x + up * offset.y - forward * offset.z
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{AssetPath, Tick, TickRate};
    use ferro_ecs::Entity;
    use ferro_input::Aim;
    use ferro_scene::{BulletHole, DEFAULT_TRACER_SPEED, ShotEffects};

    use super::{HitKind, MAX_SHOT_RECORDS, ShotEffectsState, event_time, muzzle, record};
    use crate::gameplay::Shot;
    use crate::gameplay::shot::ShotImpact;

    fn path(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("a path")
    }

    fn rifle() -> ShotEffects {
        ShotEffects {
            muzzle: vec![path("particles/flash.ron")],
            muzzle_offset: [0.1, -0.1, -0.5],
            tracer: Some(path("particles/tracer.ron")),
            impact: vec![path("particles/sparks.ron")],
            blood: vec![path("particles/blood.ron")],
            hole: Some(BulletHole::default()),
            ..ShotEffects::default()
        }
    }

    fn aim(at: f32) -> Aim {
        Aim {
            yaw: 0.0,
            pitch: 0.0,
            forward: Vec3::NEG_Z,
            at,
            shown_tick: Some(Tick(9)),
            alpha: 1.0,
        }
    }

    fn shot(impact: Option<ShotImpact>) -> Shot {
        let eye = Vec3::new(0.0, 1.62, 0.0);
        Shot::new(Entity::from_raw(0, 0), Tick(10), &aim(0.5), eye, impact)
    }

    #[test]
    fn times_count_ticks_from_the_scene_start() {
        let rate = TickRate::DEFAULT;
        assert_eq!(event_time(Tick(0), 0.0, rate), 0.0);
        assert_eq!(event_time(Tick(128), 0.5, rate), 1.0 + 0.5 / 128.0);
        assert_eq!(event_time(Tick(3), f32::NAN, rate), 3.0 / 128.0);
        assert_eq!(event_time(Tick(3), 2.0, rate), 4.0 / 128.0, "clamped");
    }

    #[test]
    fn the_muzzle_follows_the_axes_of_the_view() {
        let eye = Vec3::new(1.0, 1.62, 0.0);
        let ahead = muzzle(eye, Vec3::NEG_Z, [0.1, -0.2, -0.5]);
        assert!(
            ahead.abs_diff_eq(Vec3::new(1.1, 1.42, -0.5), 1e-6),
            "{ahead}"
        );
        let left = muzzle(eye, Vec3::NEG_X, [0.1, 0.0, -0.5]);
        assert!(
            left.abs_diff_eq(Vec3::new(0.5, 1.62, -0.1), 1e-6),
            "turned left, the right is -Z: {left}"
        );
        let down = muzzle(eye, Vec3::NEG_Y, [0.1, 0.0, 0.0]);
        assert!(down.abs_diff_eq(Vec3::new(1.1, 1.62, 0.0), 1e-6), "{down}");
        assert_eq!(muzzle(eye, Vec3::NEG_Z, [f32::NAN, 0.0, 0.0]), eye);
    }

    #[test]
    fn a_wall_hit_arrives_after_the_flight_and_leaves_a_hole() {
        let wall = ShotImpact {
            entity: Entity::from_raw(4, 0),
            part: None,
            point: Vec3::new(0.0, 1.62, -25.0),
            normal: Vec3::Z,
            distance: 25.0,
        };
        let (shot_record, hole) = record(&shot(Some(wall)), &rifle(), 200.0, 3, TickRate::DEFAULT);
        let time = 10.5 / 128.0;
        assert_eq!(shot_record.time, time);
        assert_eq!(shot_record.number, 3);
        assert!(
            shot_record
                .muzzle
                .abs_diff_eq(Vec3::new(0.1, 1.52, -0.5), 1e-6)
        );
        let way = shot_record.tracer_way.expect("a tracer");
        assert!(way.abs_diff_eq(Vec3::new(-0.1, 0.1, -24.5), 1e-5));
        let arrival = shot_record.arrival.expect("a hit");
        assert!((arrival - (time + f64::from(way.length() / 250.0))).abs() < 1e-9);
        let hit = shot_record.hit.expect("a hit");
        assert_eq!((hit.kind, hit.normal), (HitKind::World, Vec3::Z));
        assert_eq!(shot_record.hit_effects, [path("particles/sparks.ron")]);
        let hole = hole.expect("a hole on the wall");
        assert_eq!(hole.start_time, arrival);
        assert!(
            hole.transform
                .transform_point3(Vec3::ZERO)
                .abs_diff_eq(wall_point(), 1e-6)
        );
    }

    fn wall_point() -> Vec3 {
        Vec3::new(0.0, 1.62, -25.0)
    }

    #[test]
    fn characters_bleed_and_misses_fly_to_the_end_of_the_range() {
        let head = ShotImpact {
            entity: Entity::from_raw(2, 0),
            part: Some("head".to_owned()),
            point: Vec3::new(0.0, 1.62, -9.86),
            normal: Vec3::ZERO,
            distance: 9.86,
        };
        let (bled, hole) = record(&shot(Some(head)), &rifle(), 200.0, 0, TickRate::DEFAULT);
        assert!(hole.is_none(), "no hole on a character");
        let hit = bled.hit.expect("a hit");
        assert_eq!(hit.kind, HitKind::Character);
        assert_eq!(hit.normal, Vec3::Z, "no normal: back along the shot");
        assert_eq!(bled.hit_effects, [path("particles/blood.ron")]);

        let (missed, hole) = record(&shot(None), &rifle(), 50.0, 1, TickRate::DEFAULT);
        assert!(hole.is_none() && missed.hit.is_none() && missed.arrival.is_none());
        assert!(missed.hit_effects.is_empty());
        let way = missed.tracer_way.expect("a tracer");
        assert!((missed.muzzle + way).abs_diff_eq(Vec3::new(0.0, 1.62, -50.0), 1e-4));
    }

    #[test]
    fn a_hit_nearer_than_the_muzzle_has_no_tracer_and_arrives_at_once() {
        let close = ShotImpact {
            entity: Entity::from_raw(4, 0),
            part: None,
            point: Vec3::new(0.0, 1.62, -0.3),
            normal: Vec3::Z,
            distance: 0.3,
        };
        let (shot_record, _) = record(&shot(Some(close)), &rifle(), 200.0, 0, TickRate::DEFAULT);
        assert_eq!(shot_record.tracer_way, None);
        assert_eq!(shot_record.arrival, Some(shot_record.time));
    }

    #[test]
    fn the_state_keeps_the_last_records() {
        let mut state = ShotEffectsState::default();
        for tick in 0..(MAX_SHOT_RECORDS as u64 + 5) {
            let (shot_record, _) = record(&shot(None), &rifle(), 50.0, 0, TickRate::DEFAULT);
            state.push(super::ShotRecord {
                tick: Tick(tick),
                ..shot_record
            });
        }
        assert_eq!(state.shots().len(), MAX_SHOT_RECORDS);
        assert_eq!(
            state.shots().next().map(|record| record.tick),
            Some(Tick(5))
        );
    }

    /// A hit on the wall 25 m ahead of the eye.
    fn wall() -> ShotImpact {
        ShotImpact {
            entity: Entity::from_raw(4, 0),
            part: None,
            point: wall_point(),
            normal: Vec3::Z,
            distance: 25.0,
        }
    }

    #[test]
    fn a_hole_too_small_to_draw_is_out_of_range_and_not_made() {
        // 0.1 mm: a box of volume 1e-12, which the renderer would refuse in every frame.
        let effects = ShotEffects {
            hole: Some(BulletHole {
                size: 1e-4,
                ..BulletHole::default()
            }),
            ..rifle()
        };
        let fields: Vec<&str> = effects.issues().iter().map(|issue| issue.field).collect();
        assert_eq!(fields, ["hole.size"]);
        let (shot_record, hole) =
            record(&shot(Some(wall())), &effects, 200.0, 0, TickRate::DEFAULT);
        assert!(hole.is_none(), "no hole in the ring");
        assert_eq!(
            shot_record.hit_effects,
            [path("particles/sparks.ron")],
            "the rest of the shot shows"
        );
    }

    #[test]
    fn a_round_too_slow_flies_at_the_default_speed() {
        // 1e-40 m/s would make the flight, and the hole's start, an infinite time.
        let effects = ShotEffects {
            tracer_speed: 1e-40,
            ..rifle()
        };
        let fields: Vec<&str> = effects.issues().iter().map(|issue| issue.field).collect();
        assert_eq!(fields, ["tracer_speed"]);
        let (shot_record, hole) =
            record(&shot(Some(wall())), &effects, 200.0, 0, TickRate::DEFAULT);
        let way = shot_record.tracer_way.expect("a tracer");
        let arrival = shot_record.arrival.expect("a hit");
        let expected = shot_record.time + f64::from(way.length() / DEFAULT_TRACER_SPEED);
        assert!((arrival - expected).abs() < 1e-9, "{arrival} != {expected}");
        let hole = hole.expect("a hole at a finite time");
        assert_eq!(hole.start_time, arrival);
    }

    #[test]
    fn a_normal_that_is_not_finite_points_back_along_the_shot() {
        let tilted = ShotImpact {
            normal: Vec3::new(f32::INFINITY, 0.0, 1.0),
            ..wall()
        };
        let (shot_record, hole) =
            record(&shot(Some(tilted)), &rifle(), 200.0, 0, TickRate::DEFAULT);
        assert_eq!(shot_record.hit.map(|hit| hit.normal), Some(Vec3::Z));
        assert!(hole.is_some());
    }
}
