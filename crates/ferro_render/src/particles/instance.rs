//! Particle effects placed in a frame (ADR-0150): [`ParticleInstance`] in
//! [`crate::RenderScene::particles`], plain data rebuilt by the extract every frame, and the
//! textures and meshes an effect is uploaded with ([`ParticleAssets`]).

use std::collections::BTreeMap;

use ferro_core::AssetPath;
use ferro_core::math::Mat4;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::RenderError;
use crate::handle::{MeshHandle, ParticleEffectHandle, TextureHandle};

/// One running copy of a particle effect: where it is, when it started and when it stops.
///
/// Its particles are a function of [`crate::RenderScene::time`] alone: restarting the effect is
/// [`ParticleInstance::restart`], stopping its births is [`ParticleInstance::stop`], and
/// destroying it is removing it from the scene (its particles vanish at once).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParticleInstance {
    /// The effect, from [`crate::Renderer::add_particle_effect`].
    pub effect: ParticleEffectHandle,
    /// Emitter-to-world matrix, 16 values column by column: position and orientation of the
    /// emitters; its scale scales only the emission shapes.
    #[schemars(with = "[f32; 16]")]
    pub transform: Mat4,
    /// Scene time in seconds at which the effect started (age 0).
    pub start_time: f64,
    /// Scene time in seconds from which no particle is born; those alive live out their life.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_time: Option<f64>,
    /// Seed of this copy, combined with the seeds of the emitters (ADR-0150).
    #[serde(default)]
    pub seed: u32,
}

impl ParticleInstance {
    /// `effect` at `transform`, started at scene time `start_time`, seed 0, never stopped.
    pub fn new(effect: ParticleEffectHandle, transform: Mat4, start_time: f64) -> Self {
        Self {
            effect,
            transform,
            start_time,
            stop_time: None,
            seed: 0,
        }
    }

    /// The same instance with seed `seed`.
    pub fn with_seed(mut self, seed: u32) -> Self {
        self.seed = seed;
        self
    }

    /// Starts the effect again from age 0 at scene time `time`, clearing any stop.
    pub fn restart(&mut self, time: f64) {
        self.start_time = time;
        self.stop_time = None;
    }

    /// Stops the births at scene time `time`: the particles already alive finish their life.
    pub fn stop(&mut self, time: f64) {
        self.stop_time = Some(time);
    }

    /// Age of the effect at scene time `time`, in seconds (negative before its start).
    pub fn age(&self, time: f64) -> f64 {
        time - self.start_time
    }

    /// Fails with the offending field of instance `index` (`particles[2].start_time`).
    pub(crate) fn validate(&self, index: usize) -> Result<(), RenderError> {
        let field = |name: &str| format!("particles[{index}].{name}");
        if !self.transform.is_finite() {
            return Err(invalid(
                field("transform"),
                "a finite matrix",
                format!("{:?}", self.transform.to_cols_array()),
            ));
        }
        if !self.start_time.is_finite() {
            return Err(invalid(
                field("start_time"),
                "a finite time in seconds",
                self.start_time.to_string(),
            ));
        }
        if let Some(stop) = self.stop_time
            && !(stop.is_finite() && stop >= self.start_time)
        {
            return Err(invalid(
                field("stop_time"),
                format!("a finite time at or after the start ({})", self.start_time),
                stop.to_string(),
            ));
        }
        Ok(())
    }
}

fn invalid(field: String, expected: impl Into<String>, found: String) -> RenderError {
    RenderError::InvalidScene {
        field,
        expected: expected.into(),
        found,
    }
}

/// The GPU resources a particle effect names by path, uploaded by the caller (the renderer does
/// not read `content/`, ADR-0005): textures with [`crate::Renderer::add_texture`], meshes with
/// [`crate::Renderer::add_mesh`]. [`crate::ParticleEffect::asset_paths`] lists the paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParticleAssets {
    /// Handles of the texture paths of the emitters.
    pub textures: BTreeMap<AssetPath, TextureHandle>,
    /// Handles of the mesh paths of `Mesh` emitters.
    pub meshes: BTreeMap<AssetPath, MeshHandle>,
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Vec3};

    use super::ParticleInstance;
    use crate::error::RenderError;
    use crate::handle::ParticleEffectHandle;

    fn field(instance: &ParticleInstance) -> String {
        match instance.validate(3) {
            Err(RenderError::InvalidScene { field, .. }) => field,
            other => panic!("expected an invalid scene, got {other:?}"),
        }
    }

    #[test]
    fn restart_and_stop_are_explicit_and_validated() {
        let mut instance = ParticleInstance::new(
            ParticleEffectHandle::new(0),
            Mat4::from_translation(Vec3::X),
            2.0,
        )
        .with_seed(5);
        assert!(instance.validate(0).is_ok());
        assert_eq!(instance.age(2.5), 0.5);
        instance.stop(3.0);
        assert_eq!(instance.stop_time, Some(3.0));
        instance.restart(10.0);
        assert_eq!((instance.start_time, instance.stop_time), (10.0, None));
        assert_eq!(instance.age(9.0), -1.0);
        instance.stop(9.0);
        assert_eq!(field(&instance), "particles[3].stop_time");
        instance.restart(f64::NAN);
        assert_eq!(field(&instance), "particles[3].start_time");
        instance.restart(0.0);
        instance.transform = Mat4::from_scale(Vec3::splat(f32::INFINITY));
        assert_eq!(field(&instance), "particles[3].transform");
    }

    #[test]
    fn instances_round_trip_through_json() {
        let instance = ParticleInstance::new(ParticleEffectHandle::new(2), Mat4::IDENTITY, 1.5);
        let json = serde_json::to_string(&instance).expect("json");
        assert!(
            !json.contains("stop_time"),
            "absent stops are omitted: {json}"
        );
        let back: ParticleInstance = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, instance);
    }
}
