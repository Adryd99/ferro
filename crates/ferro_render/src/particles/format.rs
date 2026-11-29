//! The particle effect format (design §5 and §6, ADR-0150): `content/particles/*.ron`, one
//! `ParticleEffect(emitters: [...])` per file. Every emitter field has a default; the limits are
//! checked by [`ParticleEffect::validate`].

use ferro_core::AssetPath;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::curve::{Curve, Gradient, ValueRange};

/// A particle effect: emitters started together by one [`crate::ParticleInstance`] (a muzzle
/// flash, the sparks of an impact).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParticleEffect {
    /// The emitters; at equal distance from the camera they draw in this order (ADR-0151).
    pub emitters: Vec<ParticleEmitter>,
}

/// One emitter of an effect: when particles are born, how they move and how they look.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleEmitter {
    /// Size of the ring pool: at most this many particles live at once, a new one overwrites the
    /// oldest (1 to 16384; 1024 with `Alpha` blending, 2048 with collisions).
    pub max_particles: u32,
    /// Seed of the emitter's random numbers, combined with the instance's seed.
    pub seed: u32,
    /// Seconds of one emission cycle (> 0).
    pub duration: f32,
    /// Repeats the cycle until the instance stops; otherwise the emitter spawns one cycle.
    pub looping: bool,
    /// Particles born continuously and in bursts during a cycle.
    pub spawn: Spawn,
    /// Seconds a particle lives, drawn per particle.
    pub lifetime: ValueRange,
    /// Where particles are born and in which direction they leave, in emitter space.
    pub shape: Shape,
    /// Initial speed in m/s along the direction of emission, drawn per particle.
    pub speed: ValueRange,
    /// Constant acceleration in m/s², world space (gravity, or buoyancy upwards).
    pub gravity: [f32; 3],
    /// Linear drag in 1/s: the velocity loses `drag · v` per second.
    pub drag: f32,
    /// Diameter in meters over the life.
    pub size: Curve,
    /// Random multiplier of the size, drawn per particle.
    pub size_scale: ValueRange,
    /// Opacity over the life, 0 to 1.
    pub opacity: Curve,
    /// Linear HDR color over the life.
    pub color: Gradient,
    /// Initial angle and angular speed of the sprites.
    pub rotation: Rotation,
    /// Texture (an atlas of `atlas.columns × atlas.rows` frames) relative to `content/`; none
    /// draws a soft disc.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<AssetPath>,
    /// Frames of the texture and how they animate.
    pub atlas: Atlas,
    /// Camera-facing sprite, sprite stretched along the velocity, or a mesh.
    pub render: RenderMode,
    /// How particles combine with what is behind them.
    pub blend: Blend,
    /// Whether particles receive light.
    pub lighting: Lighting,
    /// Multiplier of the color emitted as radiance (unlit particles show only this; lit ones add
    /// it to the light they reflect).
    pub emissive: f32,
    /// Distance in meters over which particles fade where they meet the scene (0: hard edges).
    pub soft_fade: f32,
    /// Bounces off the scene's depth buffer (sparks); none passes through.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collision: Option<Collision>,
}

impl Default for ParticleEmitter {
    /// A one-second cycle of white, opaque, unlit 10 cm sprites from a point, 64 at most. It
    /// spawns nothing until `spawn` says so.
    fn default() -> Self {
        Self {
            max_particles: 64,
            seed: 0,
            duration: 1.0,
            looping: false,
            spawn: Spawn::default(),
            lifetime: ValueRange::fixed(1.0),
            shape: Shape::default(),
            speed: ValueRange::fixed(1.0),
            gravity: [0.0; 3],
            drag: 0.0,
            size: Curve::constant(0.1),
            size_scale: ValueRange::fixed(1.0),
            opacity: Curve::constant(1.0),
            color: Gradient::constant([1.0; 3]),
            rotation: Rotation::default(),
            texture: None,
            atlas: Atlas::default(),
            render: RenderMode::default(),
            blend: Blend::default(),
            lighting: Lighting::default(),
            emissive: 1.0,
            soft_fade: 0.0,
            collision: None,
        }
    }
}

/// When particles are born in a cycle: `rate` per second from the cycle start, plus `bursts`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Spawn {
    /// Particles per second (0 to 10000), the first at the cycle start.
    pub rate: f32,
    /// Groups of particles born at once.
    pub bursts: Vec<Burst>,
}

/// `count` particles born at `time` seconds into the cycle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Burst {
    /// Seconds from the cycle start, below the duration.
    pub time: f32,
    /// Particles born together (1 to the pool size).
    pub count: u32,
}

fn up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

/// Where particles are born and which way they go, in emitter space.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum Shape {
    /// From the emitter's origin, in every direction.
    #[default]
    Point,
    /// Inside a ball of `radius` meters, moving away from its center.
    Sphere {
        /// Radius in meters.
        radius: f32,
    },
    /// Within `half_angle_degrees` of `axis`, from a disc of `radius` meters around it.
    Cone {
        /// Direction of the cone's center (+Y by default; need not be unit).
        #[serde(default = "up")]
        axis: [f32; 3],
        /// Half aperture in degrees, 0 (a ray) to 180 (every direction).
        half_angle_degrees: f32,
        /// Radius of the disc particles start from, in meters.
        #[serde(default)]
        radius: f32,
    },
    /// Inside a box, leaving within `half_angle_degrees` of `axis`.
    Box {
        /// Half sizes of the box in meters.
        half_extents: [f32; 3],
        /// Direction particles leave in (+Y by default; need not be unit).
        #[serde(default = "up")]
        axis: [f32; 3],
        /// Spread around the axis in degrees (0: all along it).
        #[serde(default)]
        half_angle_degrees: f32,
    },
}

/// Initial angle and angular speed of sprites (and of meshes, around a random axis).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Rotation {
    /// Angle at birth in degrees, drawn per particle.
    pub initial: ValueRange,
    /// Angular speed in degrees per second, drawn per particle.
    pub speed: ValueRange,
}

impl Default for Rotation {
    fn default() -> Self {
        Self {
            initial: ValueRange::fixed(0.0),
            speed: ValueRange::fixed(0.0),
        }
    }
}

/// A texture split into `columns × rows` frames, row by row from the top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Atlas {
    /// Frames across (1 to 64).
    pub columns: u32,
    /// Frames down (1 to 64).
    pub rows: u32,
    /// Which frame a particle shows.
    pub animation: AtlasAnimation,
}

impl Default for Atlas {
    /// The whole texture as one frame.
    fn default() -> Self {
        Self {
            columns: 1,
            rows: 1,
            animation: AtlasAnimation::Still,
        }
    }
}

/// Which frame of the atlas a particle shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum AtlasAnimation {
    /// Always the first frame.
    #[default]
    Still,
    /// One frame drawn per particle, kept for its life.
    Random,
    /// Every frame once over the life.
    OverLife,
    /// Frames per second, in a loop.
    Fps(f32),
}

/// How particles are drawn.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum RenderMode {
    /// A square of side `size` facing the camera, turned by the rotation.
    #[default]
    Billboard,
    /// A sprite `size` wide stretched along the velocity: the tail trails `|v| · scale` meters
    /// behind the particle, never past its birth point (sparks, tracers).
    Stretched {
        /// Seconds of motion the streak shows (0 to 10).
        scale: f32,
    },
    /// The mesh at this path (relative to `content/`) scaled by `size`, turned around a random
    /// axis.
    Mesh(AssetPath),
}

/// How particles combine with the image behind them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Blend {
    /// Covers what is behind by the opacity (smoke, dust); sorted far to near.
    #[default]
    Alpha,
    /// Adds light (flashes, sparks, tracers); order independent.
    Additive,
}

/// Whether particles receive light.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Lighting {
    /// Only the emitted color (`color × emissive`).
    #[default]
    Unlit,
    /// Also the indirect light and the shadowed sun (smoke, dust).
    Lit,
}

/// Bounces off the depth buffer of the frame (ADR-0150).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Collision {
    /// Share of the velocity into the surface that comes back out, 0 to 1.
    pub restitution: f32,
    /// Share of the velocity along the surface lost at each bounce, 0 to 1.
    pub friction: f32,
}

impl Default for Collision {
    fn default() -> Self {
        Self {
            restitution: 0.3,
            friction: 0.2,
        }
    }
}

impl ParticleEmitter {
    /// The longest a particle lives, in seconds.
    pub fn max_lifetime(&self) -> f32 {
        self.lifetime.max.max(self.lifetime.min)
    }
}

impl ParticleEffect {
    /// The texture and mesh paths the emitters name, each once, in emitter order: what the
    /// caller loads into [`crate::ParticleAssets`].
    pub fn asset_paths(&self) -> Vec<&AssetPath> {
        let mut paths: Vec<&AssetPath> = Vec::new();
        for emitter in &self.emitters {
            let mesh = match &emitter.render {
                RenderMode::Mesh(path) => Some(path),
                _ => None,
            };
            for path in emitter.texture.iter().chain(mesh) {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        paths
    }

    /// Seconds after its start at which the effect has no particle left, or `None` if one of its
    /// emitters loops (it ends only once stopped).
    pub fn end_time(&self) -> Option<f32> {
        self.emitters.iter().try_fold(0.0_f32, |end, emitter| {
            (!emitter.looping).then(|| end.max(emitter.duration + emitter.max_lifetime()))
        })
    }
}
