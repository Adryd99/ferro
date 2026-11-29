//! Reading and checking particle effect files (ADR-0150): RON with full diagnostics, then every
//! limit, each problem with the field path and its position in the file.

use ferro_core::{Diagnostic, RonSlice};

use super::curve::{Curve, Gradient, MAX_CURVE_KEYS, ValueRange};
use super::format::{
    AtlasAnimation, Blend, ParticleEffect, ParticleEmitter, RenderMode, Rotation, Shape,
};

/// Most emitters in one effect.
pub const MAX_EMITTERS: usize = 8;
/// Largest pool of an emitter.
pub const MAX_PARTICLES: u32 = 16384;
/// Largest pool of an `Alpha` emitter: its particles are sorted in one GPU workgroup
/// (ADR-0151, WGSL `SORT_SIZE`).
pub const MAX_SORTED_PARTICLES: u32 = 1024;
/// Largest pool of an emitter with collisions: each particle replays its life in fixed steps.
pub const MAX_COLLIDING_PARTICLES: u32 = 2048;
/// Longest life of a particle, in seconds.
pub const MAX_LIFETIME: f32 = 60.0;
/// Longest life of a colliding particle (512 steps of 1/128 s).
pub const MAX_COLLIDING_LIFETIME: f32 = 4.0;
/// Most bursts of one emitter.
pub const MAX_BURSTS: usize = 16;
/// Longest cycle, in seconds.
const MAX_DURATION: f32 = 600.0;
/// Highest spawn rate, in particles per second.
const MAX_RATE: f32 = 10_000.0;
/// Highest speed, in m/s.
const MAX_SPEED: f32 = 1000.0;
/// Strongest gravity, in m/s².
const MAX_GRAVITY: f32 = 1000.0;
/// Strongest drag, in 1/s.
const MAX_DRAG: f32 = 100.0;
/// Largest size, size multiplier and soft-fade distance, in meters.
const MAX_SIZE: f32 = 100.0;
/// Brightest color and emission multiplier.
const MAX_RADIANCE: f32 = 10_000.0;
/// Fastest spin, in degrees per second.
const MAX_SPIN: f32 = 36_000.0;
/// Most atlas columns and rows.
const MAX_ATLAS_SIDE: u32 = 64;
/// Fastest atlas animation, in frames per second.
const MAX_FPS: f32 = 240.0;
/// Longest streak, in seconds of motion.
const MAX_STRETCH: f32 = 10.0;
/// Largest emission shape, in meters.
const MAX_EXTENT: f32 = 1000.0;
/// Largest absolute initial angle, in degrees.
const MAX_ANGLE: f32 = 36_000.0;

impl ParticleEffect {
    /// Parses and validates the text of a particle file; `file` (its path relative to the
    /// content folder) names it in the diagnostics. Syntax errors, unknown fields and variants
    /// (with a "did you mean"), wrong types and every out-of-range value report file, line,
    /// column and the field path (`emitters[1].spawn.bursts[0].time`).
    pub fn parse(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let document = RonSlice::document(file, text);
        let effect: Self = document.parse().map_err(|diagnostic| vec![diagnostic])?;
        let problems = effect.validate();
        if problems.is_empty() {
            return Ok(effect);
        }
        Err(problems
            .into_iter()
            .map(|problem| {
                let field = problem.field.clone().unwrap_or_default();
                document.place(problem, &field)
            })
            .collect())
    }

    /// Every rule of ADR-0150; the problems name their field (`emitters[0].lifetime`) but no
    /// file.
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut problems = Problems::default();
        if self.emitters.is_empty() || self.emitters.len() > MAX_EMITTERS {
            problems.push(
                "emitters",
                format!("1 to {MAX_EMITTERS} emitters"),
                format!("{} emitters", self.emitters.len()),
            );
        }
        for (index, emitter) in self.emitters.iter().enumerate() {
            check_emitter(emitter, &format!("emitters[{index}]"), &mut problems);
        }
        problems.0
    }
}

/// The problems found so far.
#[derive(Default)]
struct Problems(Vec<Diagnostic>);

impl Problems {
    fn push(
        &mut self,
        field: impl Into<String>,
        expected: impl Into<String>,
        found: impl Into<String>,
    ) {
        self.0.push(
            Diagnostic::error("invalid particle effect value")
                .field(field)
                .expected(expected)
                .found(found),
        );
    }

    /// Fails unless `value` is finite and in `min..=max`.
    fn number(&mut self, field: &str, value: f32, (min, max): (f32, f32)) {
        if !(value.is_finite() && (min..=max).contains(&value)) {
            self.push(
                field,
                format!("a number from {min} to {max}"),
                value.to_string(),
            );
        }
    }

    /// Fails unless `value` is finite, above `min` and at most `max`.
    fn positive(&mut self, field: &str, value: f32, max: f32) {
        if !(value.is_finite() && value > 0.0 && value <= max) {
            self.push(
                field,
                format!("a number above 0 and at most {max}"),
                value.to_string(),
            );
        }
    }

    /// Fails unless `range` is `(min, max)` with `low <= min <= max <= high`, both finite.
    fn range(&mut self, field: &str, range: ValueRange, (low, high): (f32, f32)) {
        let ok = range.min.is_finite()
            && range.max.is_finite()
            && low <= range.min
            && range.min <= range.max
            && range.max <= high;
        if !ok {
            self.push(
                field,
                format!("(min, max) with {low} <= min <= max <= {high}"),
                format!("({}, {})", range.min, range.max),
            );
        }
    }

    /// Fails unless every component of `vector` is finite with a length up to `max` (and above
    /// zero when `nonzero`).
    fn vector(&mut self, field: &str, vector: [f32; 3], max: f32, nonzero: bool) {
        let length = vector.iter().map(|c| c * c).sum::<f32>().sqrt();
        let ok =
            vector.iter().all(|c| c.is_finite()) && length <= max && (!nonzero || length > 1e-6);
        if !ok {
            let expected = if nonzero {
                format!("a non-zero vector up to {max} long")
            } else {
                format!("a finite vector up to {max} long")
            };
            self.push(field, expected, format!("{vector:?}"));
        }
    }

    /// Fails unless the keys of a curve are 1 to [`MAX_CURVE_KEYS`], ordered in `0..=1`, with
    /// values checked by `value`.
    fn keys<T: Copy>(
        &mut self,
        field: &str,
        keys: &[(f32, T)],
        mut value: impl FnMut(&mut Self, &str, T),
    ) {
        if keys.is_empty() || keys.len() > MAX_CURVE_KEYS {
            self.push(
                field,
                format!("1 to {MAX_CURVE_KEYS} keys (t, value)"),
                format!("{} keys", keys.len()),
            );
            return;
        }
        let mut previous = 0.0_f32;
        for (index, &(t, v)) in keys.iter().enumerate() {
            let key = format!("{field}[{index}]");
            if !(t.is_finite() && (previous..=1.0).contains(&t)) {
                self.push(
                    format!("{key}[0]"),
                    format!("a time from {previous} to 1 (keys ordered by time in 0..=1)"),
                    t.to_string(),
                );
            } else {
                previous = t;
            }
            value(self, &format!("{key}[1]"), v);
        }
    }

    fn curve(&mut self, field: &str, curve: &Curve, limits: (f32, f32)) {
        self.keys(field, &curve.0, |problems, field, v: f32| {
            problems.number(field, v, limits);
        });
    }

    fn gradient(&mut self, field: &str, gradient: &Gradient) {
        self.keys(field, &gradient.0, |problems, field, color: [f32; 3]| {
            for (channel, &c) in color.iter().enumerate() {
                problems.number(&format!("{field}[{channel}]"), c, (0.0, MAX_RADIANCE));
            }
        });
    }
}

fn check_emitter(emitter: &ParticleEmitter, at: &str, problems: &mut Problems) {
    let field = |name: &str| format!("{at}.{name}");
    let pool_limit = match (emitter.blend, emitter.collision.is_some()) {
        (Blend::Alpha, true) => MAX_SORTED_PARTICLES.min(MAX_COLLIDING_PARTICLES),
        (Blend::Alpha, false) => MAX_SORTED_PARTICLES,
        (Blend::Additive, true) => MAX_COLLIDING_PARTICLES,
        (Blend::Additive, false) => MAX_PARTICLES,
    };
    if !(1..=pool_limit).contains(&emitter.max_particles) {
        let why = match (emitter.blend, emitter.collision.is_some()) {
            (Blend::Alpha, _) => " (alpha-blended particles are sorted on the GPU)",
            (Blend::Additive, true) => " (colliding particles replay their life every frame)",
            (Blend::Additive, false) => "",
        };
        problems.push(
            field("max_particles"),
            format!("a pool of 1 to {pool_limit} particles{why}"),
            emitter.max_particles.to_string(),
        );
    }
    problems.positive(&field("duration"), emitter.duration, MAX_DURATION);
    check_spawn(emitter, at, problems);
    check_lifetime(emitter, &field("lifetime"), problems);
    check_shape(&emitter.shape, &field("shape"), problems);
    problems.range(&field("speed"), emitter.speed, (0.0, MAX_SPEED));
    problems.vector(&field("gravity"), emitter.gravity, MAX_GRAVITY, false);
    problems.number(&field("drag"), emitter.drag, (0.0, MAX_DRAG));
    problems.curve(&field("size"), &emitter.size, (0.0, MAX_SIZE));
    problems.range(&field("size_scale"), emitter.size_scale, (0.0, MAX_SIZE));
    problems.curve(&field("opacity"), &emitter.opacity, (0.0, 1.0));
    problems.gradient(&field("color"), &emitter.color);
    check_rotation(&emitter.rotation, &field("rotation"), problems);
    let atlas = &emitter.atlas;
    problems.number(
        &field("atlas.columns"),
        atlas.columns as f32,
        (1.0, MAX_ATLAS_SIDE as f32),
    );
    problems.number(
        &field("atlas.rows"),
        atlas.rows as f32,
        (1.0, MAX_ATLAS_SIDE as f32),
    );
    if let AtlasAnimation::Fps(fps) = atlas.animation {
        problems.positive(&field("atlas.animation"), fps, MAX_FPS);
    }
    if let RenderMode::Stretched { scale } = emitter.render {
        problems.number(&field("render.scale"), scale, (0.0, MAX_STRETCH));
    }
    problems.number(&field("emissive"), emitter.emissive, (0.0, MAX_RADIANCE));
    problems.number(&field("soft_fade"), emitter.soft_fade, (0.0, MAX_SIZE));
    if let Some(collision) = &emitter.collision {
        problems.number(
            &field("collision.restitution"),
            collision.restitution,
            (0.0, 1.0),
        );
        problems.number(&field("collision.friction"), collision.friction, (0.0, 1.0));
    }
}

fn check_spawn(emitter: &ParticleEmitter, at: &str, problems: &mut Problems) {
    let spawn = &emitter.spawn;
    problems.number(&format!("{at}.spawn.rate"), spawn.rate, (0.0, MAX_RATE));
    if spawn.bursts.len() > MAX_BURSTS {
        problems.push(
            format!("{at}.spawn.bursts"),
            format!("at most {MAX_BURSTS} bursts"),
            format!("{} bursts", spawn.bursts.len()),
        );
    }
    if spawn.rate == 0.0 && spawn.bursts.is_empty() {
        problems.push(
            format!("{at}.spawn"),
            "a rate above 0 or at least one burst",
            "an emitter that never spawns",
        );
    }
    let duration = emitter.duration;
    for (index, burst) in spawn.bursts.iter().enumerate() {
        let burst_at = format!("{at}.spawn.bursts[{index}]");
        if !(burst.time.is_finite() && burst.time >= 0.0 && burst.time < duration) {
            problems.push(
                format!("{burst_at}.time"),
                format!("seconds from 0 to below the duration ({duration})"),
                burst.time.to_string(),
            );
        }
        if !(1..=emitter.max_particles.max(1)).contains(&burst.count) {
            problems.push(
                format!("{burst_at}.count"),
                format!("1 to max_particles ({}) particles", emitter.max_particles),
                burst.count.to_string(),
            );
        }
    }
}

/// One problem at most for the lifetime range: `0 < min <= max <= limit` seconds.
fn check_lifetime(emitter: &ParticleEmitter, at: &str, problems: &mut Problems) {
    let (limit, why) = if emitter.collision.is_some() {
        (
            MAX_COLLIDING_LIFETIME,
            " (colliding particles replay their life every frame)",
        )
    } else {
        (MAX_LIFETIME, "")
    };
    let ValueRange { min, max } = emitter.lifetime;
    let ok = min.is_finite() && max.is_finite() && 0.0 < min && min <= max && max <= limit;
    if !ok {
        problems.push(
            at,
            format!("(min, max) seconds with 0 < min <= max <= {limit}{why}"),
            format!("({min}, {max})"),
        );
    }
}

fn check_shape(shape: &Shape, at: &str, problems: &mut Problems) {
    match *shape {
        Shape::Point => {}
        Shape::Sphere { radius } => {
            problems.number(&format!("{at}.radius"), radius, (0.0, MAX_EXTENT))
        }
        Shape::Cone {
            axis,
            half_angle_degrees,
            radius,
        } => {
            problems.vector(&format!("{at}.axis"), axis, f32::MAX, true);
            problems.number(
                &format!("{at}.half_angle_degrees"),
                half_angle_degrees,
                (0.0, 180.0),
            );
            problems.number(&format!("{at}.radius"), radius, (0.0, MAX_EXTENT));
        }
        Shape::Box {
            half_extents,
            axis,
            half_angle_degrees,
        } => {
            for (component, &half) in half_extents.iter().enumerate() {
                problems.number(
                    &format!("{at}.half_extents[{component}]"),
                    half,
                    (0.0, MAX_EXTENT),
                );
            }
            problems.vector(&format!("{at}.axis"), axis, f32::MAX, true);
            problems.number(
                &format!("{at}.half_angle_degrees"),
                half_angle_degrees,
                (0.0, 180.0),
            );
        }
    }
}

fn check_rotation(rotation: &Rotation, at: &str, problems: &mut Problems) {
    problems.range(
        &format!("{at}.initial"),
        rotation.initial,
        (-MAX_ANGLE, MAX_ANGLE),
    );
    problems.range(
        &format!("{at}.speed"),
        rotation.speed,
        (-MAX_SPIN, MAX_SPIN),
    );
}

#[cfg(test)]
mod tests {
    use super::{MAX_SORTED_PARTICLES, ParticleEffect};
    use crate::particles::format::{Blend, RenderMode, Shape};

    const SPARKS: &str = r#"// particles/impact_sparks.ron
ParticleEffect(
    emitters: [
        (
            max_particles: 32,
            duration: 0.05,
            spawn: (bursts: [(time: 0.0, count: 24)]),
            lifetime: (0.25, 0.5),
            shape: Cone(half_angle_degrees: 60.0),
            speed: (3.0, 8.0),
            gravity: (0.0, -9.81, 0.0),
            drag: 1.5,
            size: [(0.0, 0.02), (1.0, 0.01)],
            opacity: [(0.0, 1.0), (1.0, 0.0)],
            color: [(0.0, (10.0, 6.0, 2.5)), (1.0, (3.0, 0.8, 0.2))],
            render: Stretched(scale: 0.025),
            blend: Additive,
            collision: (restitution: 0.35, friction: 0.3),
        ),
    ],
)
"#;

    fn parse(text: &str) -> ParticleEffect {
        ParticleEffect::parse(text, "particles/test.ron").unwrap_or_else(|problems| {
            panic!(
                "{}",
                problems
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        })
    }

    fn problems(text: &str) -> Vec<ferro_core::Diagnostic> {
        ParticleEffect::parse(text, "particles/test.ron").expect_err("invalid")
    }

    #[test]
    fn a_complete_emitter_parses_with_defaults_for_the_rest() {
        let effect = parse(SPARKS);
        let sparks = &effect.emitters[0];
        assert_eq!(sparks.max_particles, 32);
        assert_eq!(sparks.blend, Blend::Additive);
        assert_eq!(sparks.render, RenderMode::Stretched { scale: 0.025 });
        assert!(matches!(
            sparks.shape,
            Shape::Cone { axis: [0.0, 1.0, 0.0], half_angle_degrees, radius }
                if half_angle_degrees == 60.0 && radius == 0.0
        ));
        assert_eq!(sparks.collision.map(|c| c.restitution), Some(0.35));
        assert_eq!(sparks.emissive, 1.0, "default");
        assert!(!sparks.looping);
        assert_eq!(effect.end_time(), Some(0.55));
        assert!(effect.asset_paths().is_empty());
    }

    #[test]
    fn syntax_names_and_variants_report_line_field_and_suggestion() {
        let typo = SPARKS.replace("blend: Additive", "blend: Additiv");
        let err = problems(&typo);
        assert_eq!(err.len(), 1);
        let err = &err[0];
        assert_eq!(err.file.as_deref(), Some("particles/test.ron"));
        assert_eq!(err.line, Some(17));
        assert_eq!(err.field.as_deref(), Some("emitters[0].blend"));
        assert!(err.message.ends_with("did you mean `Additive`?"), "{err}");

        let unknown = SPARKS.replace("drag: 1.5", "darg: 1.5");
        let err = &problems(&unknown)[0];
        assert_eq!(err.line, Some(12));
        assert_eq!(err.field.as_deref(), Some("emitters[0].darg"));
        assert!(err.message.ends_with("did you mean `drag`?"), "{err}");

        let shape = SPARKS.replace("Cone(half_angle_degrees", "Cone(half_angle_degree");
        let err = &problems(&shape)[0];
        assert_eq!(err.line, Some(9));
        assert!(
            err.message.contains("did you mean `half_angle_degrees`?"),
            "{err}"
        );

        let wrong_type = SPARKS.replace("max_particles: 32", "max_particles: \"many\"");
        let err = &problems(&wrong_type)[0];
        assert_eq!(
            (err.line, err.field.as_deref()),
            (Some(5), Some("emitters[0].max_particles"))
        );
    }

    #[test]
    fn every_out_of_range_value_is_reported_at_its_line() {
        let text = SPARKS
            .replace("max_particles: 32", "max_particles: 20000")
            .replace("lifetime: (0.25, 0.5)", "lifetime: (0.5, 0.25)")
            .replace("(time: 0.0, count: 24)", "(time: 0.2, count: 24)")
            .replace(
                "size: [(0.0, 0.02), (1.0, 0.01)]",
                "size: [(0.5, 0.02), (0.2, 0.01)]",
            )
            .replace("restitution: 0.35", "restitution: 1.5");
        let found = problems(&text);
        let fields: Vec<(Option<&str>, Option<u32>)> =
            found.iter().map(|d| (d.field.as_deref(), d.line)).collect();
        assert_eq!(
            fields,
            [
                (Some("emitters[0].max_particles"), Some(5)),
                (Some("emitters[0].spawn.bursts[0].time"), Some(7)),
                (Some("emitters[0].lifetime"), Some(8)),
                (Some("emitters[0].size[1][0]"), Some(13)),
                (Some("emitters[0].collision.restitution"), Some(18)),
            ],
            "{found:#?}"
        );
        assert_eq!(
            found[0].expected.as_deref(),
            Some(
                "a pool of 1 to 2048 particles (colliding particles replay their life every \
                 frame)"
            )
        );
        assert_eq!(
            found[3].expected.as_deref(),
            Some("a time from 0.5 to 1 (keys ordered by time in 0..=1)")
        );
        assert_eq!(found[2].found.as_deref(), Some("(0.5, 0.25)"));
        assert!(
            found
                .iter()
                .all(|d| d.file.as_deref() == Some("particles/test.ron"))
        );
    }

    #[test]
    fn pools_spawns_and_curves_have_limits() {
        let none = problems("ParticleEffect(emitters: [])");
        assert_eq!(none[0].field.as_deref(), Some("emitters"));
        let silent = problems("ParticleEffect(emitters: [()])");
        assert_eq!(silent[0].field.as_deref(), Some("emitters[0].spawn"));
        assert_eq!(
            silent[0].found.as_deref(),
            Some("an emitter that never spawns")
        );
        let big_alpha = format!(
            "ParticleEffect(emitters: [(max_particles: {}, spawn: (rate: 10.0))])",
            MAX_SORTED_PARTICLES + 1
        );
        let err = &problems(&big_alpha)[0];
        assert_eq!(err.field.as_deref(), Some("emitters[0].max_particles"));
        assert!(
            err.expected
                .as_deref()
                .is_some_and(|e| e.contains("sorted")),
            "{err}"
        );
        let big_additive = "ParticleEffect(emitters: [(max_particles: 4096, blend: Additive, \
                            spawn: (rate: 10.0))])";
        assert!(ParticleEffect::parse(big_additive, "a.ron").is_ok());
        let long_bounce = "ParticleEffect(emitters: [(spawn: (rate: 1.0), lifetime: (1.0, 5.0), \
                           collision: ())])";
        assert_eq!(
            problems(long_bounce)[0].field.as_deref(),
            Some("emitters[0].lifetime")
        );
        let keys = "ParticleEffect(emitters: [(spawn: (rate: 1.0), opacity: [(0.0, 1.5)], \
                    color: [(0.0, (1.0, -1.0, 0.0))], size: [])])";
        let fields: Vec<_> = problems(keys)
            .into_iter()
            .map(|d| d.field.unwrap_or_default())
            .collect();
        assert_eq!(
            fields,
            [
                "emitters[0].size",
                "emitters[0].opacity[0][1]",
                "emitters[0].color[0][1][1]"
            ]
        );
        let shape = "ParticleEffect(emitters: [(spawn: (rate: 1.0), shape: Cone(axis: (0, 0, 0), \
                     half_angle_degrees: 200.0))])";
        let fields: Vec<_> = problems(shape)
            .into_iter()
            .map(|d| d.field.unwrap_or_default())
            .collect();
        assert_eq!(
            fields,
            [
                "emitters[0].shape.axis",
                "emitters[0].shape.half_angle_degrees"
            ]
        );
    }

    #[test]
    fn a_bad_lifetime_is_one_problem() {
        for (lifetime, extra) in [
            ("(-1.0, 2.0)", ""),
            ("(0.0, 1.0)", ""),
            ("(2.0, 1.0)", ""),
            ("(1.0, 61.0)", ""),
            ("(1.0, 5.0)", "collision: ()"),
        ] {
            let text = format!(
                "ParticleEffect(emitters: [(spawn: (rate: 1.0), lifetime: {lifetime}, {extra})])"
            );
            let found = problems(&text);
            assert_eq!(found.len(), 1, "{lifetime}: {found:#?}");
            assert_eq!(found[0].field.as_deref(), Some("emitters[0].lifetime"));
            assert_eq!(
                found[0].found.as_deref(),
                Some(&lifetime.replace(".0", "")[..])
            );
        }
        let colliding = problems(
            "ParticleEffect(emitters: [(spawn: (rate: 1.0), lifetime: (1.0, 5.0), collision: ())])",
        );
        assert_eq!(
            colliding[0].expected.as_deref(),
            Some(
                "(min, max) seconds with 0 < min <= max <= 4 (colliding particles replay their \
                 life every frame)"
            )
        );
    }

    #[test]
    fn the_schema_and_ron_round_trip_cover_the_format() {
        let effect = parse(SPARKS);
        let text = ferro_core::to_ron(&effect).expect("ron");
        assert!(text.starts_with("ParticleEffect("), "{text}");
        assert_eq!(parse(&text), effect);
        let schema = serde_json::to_string(&schemars::schema_for!(ParticleEffect)).expect("schema");
        for name in [
            "max_particles",
            "bursts",
            "half_angle_degrees",
            "Stretched",
            "Additive",
            "OverLife",
            "restitution",
            "soft_fade",
            "ferro-asset-path",
        ] {
            assert!(schema.contains(name), "{name}");
        }
    }
}
