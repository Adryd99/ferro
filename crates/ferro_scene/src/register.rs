//! Registration of the engine's content types (ADR-0096, ADR-0110, ADR-0113, ADR-0154,
//! ADR-0155).

use ferro_core::Transform;
use ferro_ecs::{EcsError, World};

use crate::camera::Camera;
use crate::decal::Decal;
use crate::environment::{Environment, Style};
use crate::hierarchy::Attachment;
use crate::highlight::Highlight;
use crate::light::{PointLight, SpotLight};
use crate::mesh::MeshRenderer;
use crate::particle::ParticleEmitter;
use crate::shot::ShotEffects;

/// Components that scene and prefab files never write: they come from an entity's `name`,
/// `transform` and `children` (ADR-0094).
pub const RESERVED_COMPONENTS: [&str; 3] = ["Attachment", "Name", "Transform"];

/// Registers the engine's content types for reflection, snapshots and the state hash: the
/// components `Transform`, `Attachment`, `MeshRenderer`, `Camera`, `PointLight`, `SpotLight`,
/// `Highlight`, `ParticleEmitter`, `Decal` and `ShotEffects` and the resources `Environment`
/// and `Style`. Registering twice does nothing.
pub fn register(world: &mut World) -> Result<(), EcsError> {
    world.register::<Transform>()?;
    world.register::<Attachment>()?;
    world.register::<MeshRenderer>()?;
    world.register::<Camera>()?;
    world.register::<PointLight>()?;
    world.register::<SpotLight>()?;
    world.register::<Highlight>()?;
    world.register::<ParticleEmitter>()?;
    world.register::<Decal>()?;
    world.register::<ShotEffects>()?;
    world.register_resource::<Environment>()?;
    world.register_resource::<Style>()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use ferro_ecs::World;

    use super::{RESERVED_COMPONENTS, register};

    #[test]
    fn registers_the_content_types() {
        let mut world = World::new();
        register(&mut world).expect("register");
        register(&mut world).expect("twice is fine");
        assert_eq!(
            world.registry().names(),
            [
                "Attachment",
                "Camera",
                "Decal",
                "Highlight",
                "MeshRenderer",
                "Name",
                "ParticleEmitter",
                "PointLight",
                "ShotEffects",
                "SpotLight",
                "Transform"
            ]
        );
        assert_eq!(world.registry().resource_names(), ["Environment", "Style"]);
        for reserved in RESERVED_COMPONENTS {
            assert!(world.registry().contains(reserved), "{reserved}");
        }
    }
}
