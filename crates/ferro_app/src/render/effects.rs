//! The effects of a frame (ADR-0154, ADR-0155): the scene time, the particle instances of the
//! emitters and of the shots, the static decals, the bullet holes and the decal atlas. Like the
//! rest of the extract it reads the world and never writes it.

use std::collections::BTreeSet;

use ferro_core::{AssetPath, SimTime, Transform};
use ferro_ecs::{Entity, World};
use ferro_render::decals::{DecalRing, MAX_DECALS};
use ferro_render::{DecalAtlas, DecalDesc, ParticleInstance};
use ferro_scene::{Decal, ParticleEmitter, ShotEffects};

use crate::gameplay::{HitKind, ShotEffectsState, ShotRecord};
use crate::render::cache::{ATLAS_ALBEDO, EffectUse, GpuCache, Loading};
use crate::render::camera::display_name;
use crate::render::convert;
use crate::render::error::ExtractIssue;
use crate::render::poses::Poses;

/// The scene time in seconds of a frame of `world` blended by `alpha` (ADR-0154): `(N + alpha)
/// / rate` for `N` the last tick run (`SimTime.tick - 1`), `alpha` limited to [0, 1] (NaN counts
/// as 1); 0 before the first tick (the loaded state) and without `SimTime`. An event of tick `T`
/// at the fraction `at` happens at `(T + at) / rate` (`gameplay::event_time`), so the state after
/// tick `T` is at `(T + 1) / rate`.
pub fn scene_time(world: &World, alpha: f32) -> f64 {
    let Some(time) = world.get_resource::<SimTime>().map(|time| *time) else {
        return 0.0;
    };
    let Some(last) = time.tick.0.checked_sub(1) else {
        return 0.0;
    };
    let alpha = if alpha.is_nan() {
        1.0
    } else {
        f64::from(alpha.clamp(0.0, 1.0))
    };
    (last as f64 + alpha) / f64::from(time.rate.hz())
}

/// The effects of a frame.
pub(crate) struct FrameEffects {
    /// Particle instances: the scene's emitters in entity order, then the shots, oldest first.
    pub(crate) particles: Vec<ParticleInstance>,
    /// Static decals in entity order.
    pub(crate) decals: Vec<DecalDesc>,
    /// The bullet holes of the shots.
    pub(crate) bullet_holes: DecalRing,
    /// The decal atlas, when the frame has a decal or the world's shots leave holes.
    pub(crate) atlas: Option<DecalAtlas>,
}

/// The effects of `world` at scene time `time`, at the poses blended by `alpha`, uploading what
/// they need on first use; problems of single entities and files go to `issues`.
pub(crate) fn frame_effects(
    world: &World,
    cache: &mut GpuCache,
    load: &mut Loading<'_>,
    (poses, alpha): (&Poses, f32),
    time: f64,
    issues: &mut Vec<ExtractIssue>,
) -> FrameEffects {
    let mut particles = emitters(world, cache, load, (poses, alpha), time, issues);
    shot_config_issues(world, issues);
    let bullet_holes = match world.get_resource::<ShotEffectsState>() {
        Some(state) => {
            let mut shots = ShotInstances {
                world,
                time,
                reported: BTreeSet::new(),
                instances: &mut particles,
            };
            for record in state.shots() {
                shots.add(record, cache, load, issues);
            }
            state.holes().clone()
        }
        None => DecalRing::default(),
    };
    let decals = decals(world, (poses, alpha), issues);
    // A world whose shots leave holes loads the atlas with its first frame, not at the first
    // hole (the engine's atlas takes a moment to generate).
    let atlas = if decals.is_empty() && bullet_holes.is_empty() && !makes_holes(world) {
        None
    } else {
        match cache.decal_atlas(load) {
            Ok(atlas) => Some(atlas),
            Err(failure) => {
                issues.push(
                    ExtractIssue::resource_error(
                        ATLAS_ALBEDO,
                        format!(
                            "the decal atlas cannot be used ({}); decals are drawn without it",
                            failure.message
                        ),
                    )
                    .with_diagnostics(failure.diagnostics),
                );
                None
            }
        }
    };
    FrameEffects {
        particles,
        decals,
        bullet_holes,
        atlas,
    }
}

/// The instances of the scene's `ParticleEmitter`s in entity order, at their poses blended by
/// `alpha`: the runs that have started and not ended at `time`.
fn emitters(
    world: &World,
    cache: &mut GpuCache,
    load: &mut Loading<'_>,
    (poses, alpha): (&Poses, f32),
    time: f64,
    issues: &mut Vec<ExtractIssue>,
) -> Vec<ParticleInstance> {
    let found: Vec<(Entity, ParticleEmitter, Transform)> = {
        let mut query = world.query::<(&ParticleEmitter, &Transform)>();
        query
            .iter()
            .map(|(entity, (emitter, transform))| (entity, emitter.clone(), *transform))
            .collect()
    };
    let mut instances = Vec::new();
    for (entity, emitter, transform) in found {
        if let Some(issue) = emitter.issues().into_iter().next() {
            issues.push(ExtractIssue::entity_error(
                &display_name(world, entity),
                &format!("ParticleEmitter.{}", issue.field),
                format!(
                    "emitter field out of range: expected {}, found {}; not drawn",
                    issue.expected, issue.found
                ),
            ));
            continue;
        }
        if !emitter.autoplay {
            continue;
        }
        let effect = match cache.effect(&emitter.effect, load) {
            Ok(effect) => effect,
            Err(failure) => {
                issues.push(
                    ExtractIssue::entity_error(
                        &display_name(world, entity),
                        "ParticleEmitter.effect",
                        failure.message,
                    )
                    .with_diagnostics(failure.diagnostics),
                );
                continue;
            }
        };
        let Some((start_time, seed)) = emitter.run_at(time, effect.end_time) else {
            continue;
        };
        let matrix = poses.pose(entity, &transform, alpha).matrix();
        if !matrix.is_finite() {
            issues.push(ExtractIssue::entity_error(
                &display_name(world, entity),
                "Transform",
                "the transform is not finite; the emitter is not drawn",
            ));
            continue;
        }
        instances.push(ParticleInstance {
            seed,
            ..ParticleInstance::new(effect.handle, matrix, start_time)
        });
    }
    instances
}

/// Whether `world` draws with the decal atlas: it has static decals, bullet holes, or shooters
/// whose shots leave holes (ADR-0154; the preload of ADR-0193 loads it before the first frame).
pub(crate) fn uses_atlas(world: &World) -> bool {
    let has_decals = {
        let mut decals = world.query::<&Decal>();
        decals.iter().next().is_some()
    };
    has_decals
        || world
            .get_resource::<ShotEffectsState>()
            .is_some_and(|state| !state.holes().is_empty())
        || makes_holes(world)
}

/// Whether an entity of `world` has shot effects that leave bullet holes.
fn makes_holes(world: &World) -> bool {
    let mut query = world.query::<&ShotEffects>();
    query.iter().any(|(_, effects)| effects.hole.is_some())
}

/// The first field out of range of every `ShotEffects` in entity order, as an error each: the
/// shots fall back to what is safe (ADR-0155).
fn shot_config_issues(world: &World, issues: &mut Vec<ExtractIssue>) {
    let mut query = world.query::<&ShotEffects>();
    for (entity, effects) in query.iter() {
        if let Some(issue) = effects.issues().into_iter().next() {
            issues.push(ExtractIssue::entity_error(
                &display_name(world, entity),
                &format!("ShotEffects.{}", issue.field),
                format!(
                    "shot effects field out of range: expected {}, found {}; the shots use a \
                     safe value",
                    issue.expected, issue.found
                ),
            ));
        }
    }
}

/// Builds the particle instances of the shot records.
struct ShotInstances<'a> {
    world: &'a World,
    time: f64,
    /// Effect files already reported in this frame.
    reported: BTreeSet<AssetPath>,
    instances: &'a mut Vec<ParticleInstance>,
}

impl ShotInstances<'_> {
    /// Adds the instances of `record` running at the frame's time (ADR-0155): the muzzle effects
    /// from the press, the tracer until the round arrives (or to its end for a miss), the impact
    /// or blood from the arrival, every one seeded with the shot's number.
    fn add(
        &mut self,
        record: &ShotRecord,
        cache: &mut GpuCache,
        load: &mut Loading<'_>,
        issues: &mut Vec<ExtractIssue>,
    ) {
        let time = self.time;
        let seed = record.number;
        for (index, path) in record.muzzle_effects.iter().enumerate() {
            let field = || format!("ShotEffects.muzzle[{index}]");
            if let Some(effect) = self.effect(record, path, &field, cache, load, issues)
                && running(record.time, effect, time)
            {
                self.instances.push(
                    ParticleInstance::along(
                        effect.handle,
                        record.muzzle,
                        record.direction,
                        record.time,
                    )
                    .with_seed(seed),
                );
            }
        }
        let tracer = || "ShotEffects.tracer".to_owned();
        if let (Some(path), Some(way)) = (&record.tracer_effect, record.tracer_way)
            && let Some(effect) = self.effect(record, path, &tracer, cache, load, issues)
        {
            let end = record
                .arrival
                .or_else(|| effect.end_time.map(|end| record.time + f64::from(end)));
            if time >= record.time && end.is_none_or(|end| time < end) {
                self.instances.push(
                    ParticleInstance::along(effect.handle, record.muzzle, way, record.time)
                        .with_seed(seed),
                );
            }
        }
        let (Some(hit), Some(arrival)) = (record.hit, record.arrival) else {
            return;
        };
        let list = match hit.kind {
            HitKind::World => "impact",
            HitKind::Character => "blood",
        };
        for (index, path) in record.hit_effects.iter().enumerate() {
            let field = || format!("ShotEffects.{list}[{index}]");
            if let Some(effect) = self.effect(record, path, &field, cache, load, issues)
                && running(arrival, effect, time)
            {
                self.instances.push(
                    ParticleInstance::on_surface(effect.handle, hit.point, hit.normal, arrival)
                        .with_seed(seed),
                );
            }
        }
    }

    /// The effect `path` of `record`, written at the field `field()` of its shooter's
    /// `ShotEffects`; `None`, with an error once per file and frame, when it does not load or
    /// never ends.
    fn effect(
        &mut self,
        record: &ShotRecord,
        path: &AssetPath,
        field: &dyn Fn() -> String,
        cache: &mut GpuCache,
        load: &mut Loading<'_>,
        issues: &mut Vec<ExtractIssue>,
    ) -> Option<EffectUse> {
        let problem = match cache.effect(path, load) {
            Ok(effect) if effect.end_time.is_some() => return Some(effect),
            Ok(_) => ExtractIssue::entity_error(
                &display_name(self.world, record.shooter),
                &field(),
                format!(
                    "the shot effect `{path}` loops: a shot effect must end (every emitter with \
                     `looping: false`); not drawn"
                ),
            ),
            Err(failure) => ExtractIssue::entity_error(
                &display_name(self.world, record.shooter),
                &field(),
                failure.message,
            )
            .with_diagnostics(failure.diagnostics),
        };
        if self.reported.insert(path.clone()) {
            issues.push(problem);
        }
        None
    }
}

/// Whether an effect started at `start` still runs at `time`.
fn running(start: f64, effect: EffectUse, time: f64) -> bool {
    let end = effect.end_time.map_or(f64::INFINITY, f64::from);
    time >= start && time <= start + end
}

/// The static decals of `world` in entity order, at their poses blended by `alpha`: a decal
/// out of range or without volume is left out with an error, and beyond [`MAX_DECALS`] the
/// first ones are kept with an error for the first one left out.
fn decals(
    world: &World,
    (poses, alpha): (&Poses, f32),
    issues: &mut Vec<ExtractIssue>,
) -> Vec<DecalDesc> {
    let found: Vec<(Entity, Decal, Transform)> = {
        let mut query = world.query::<(&Decal, &Transform)>();
        query
            .iter()
            .map(|(entity, (decal, transform))| (entity, *decal, *transform))
            .collect()
    };
    let mut kept: Vec<(Entity, DecalDesc)> = Vec::new();
    for (entity, decal, transform) in found {
        if let Some(issue) = decal.issues().into_iter().next() {
            issues.push(ExtractIssue::entity_error(
                &display_name(world, entity),
                &format!("Decal.{}", issue.field),
                format!(
                    "decal field out of range: expected {}, found {}; not drawn",
                    issue.expected, issue.found
                ),
            ));
            continue;
        }
        let desc = convert::decal(&decal, &poses.pose(entity, &transform, alpha));
        if !convert::has_volume(&desc.transform) {
            let volume = desc.transform.determinant();
            issues.push(ExtractIssue::entity_error(
                &display_name(world, entity),
                "Transform",
                format!(
                    "the decal's box has no volume (its scale times `Decal.size` gives a \
                     determinant of {volume}); not drawn"
                ),
            ));
            continue;
        }
        kept.push((entity, desc));
    }
    if let Some((first_out, _)) = kept.get(MAX_DECALS) {
        issues.push(ExtractIssue::entity_error(
            &display_name(world, *first_out),
            "Decal",
            format!(
                "over the budget of {MAX_DECALS} static decals (ADR-0153): the scene has {}; \
                 this decal and the ones after it in entity order are not drawn",
                kept.len()
            ),
        ));
        kept.truncate(MAX_DECALS);
    }
    kept.into_iter().map(|(_, desc)| desc).collect()
}

/// The particle effect files `world` uses: those of its emitters and of its shot effects, for
/// the cache of a rebuilt world.
pub(crate) fn used_effects(world: &World) -> BTreeSet<AssetPath> {
    let mut used = BTreeSet::new();
    let mut emitters = world.query::<&ParticleEmitter>();
    for (_, emitter) in emitters.iter() {
        used.insert(emitter.effect.clone());
    }
    let mut shooters = world.query::<&ShotEffects>();
    for (_, effects) in shooters.iter() {
        used.extend(
            effects
                .effect_files()
                .into_iter()
                .map(|(_, path)| path.clone()),
        );
    }
    used
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, Tick, TickRate};
    use ferro_ecs::World;

    use super::scene_time;

    #[test]
    fn the_scene_time_is_the_last_tick_plus_alpha() {
        let mut world = World::new();
        assert_eq!(scene_time(&world, 1.0), 0.0, "no clock");
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        assert_eq!(scene_time(&world, 0.25), 0.0, "before the first tick");
        world.resource_mut::<SimTime>().tick = Tick(11);
        // The state after tick 10 is at 11 / 128 s; alpha 0 shows the state after tick 9.
        assert_eq!(scene_time(&world, 1.0), 11.0 / 128.0);
        assert_eq!(scene_time(&world, 0.0), 10.0 / 128.0);
        assert_eq!(scene_time(&world, 0.5), 10.5 / 128.0);
        assert_eq!(scene_time(&world, f32::NAN), 11.0 / 128.0);
        assert_eq!(scene_time(&world, 7.0), 11.0 / 128.0, "limited to 1");
    }
}
