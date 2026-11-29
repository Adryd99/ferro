//! Opaque handles of GPU resources owned by a [`crate::Renderer`] (ADR-0020).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

macro_rules! handle {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// Handles are indices in upload order and serialize as plain integers. A handle that
        /// does not belong to the renderer it is used with is reported as an error.
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
            JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(u32);

        impl $name {
            pub(crate) fn new(index: u32) -> Self {
                Self(index)
            }

            /// Position of the resource in upload order.
            pub fn index(self) -> u32 {
                self.0
            }

            pub(crate) fn slot(self) -> usize {
                self.0 as usize
            }
        }
    };
}

handle!(
    /// A mesh uploaded with [`crate::Renderer::add_mesh`].
    MeshHandle
);
handle!(
    /// A texture uploaded with [`crate::Renderer::add_texture`].
    TextureHandle
);
handle!(
    /// A material created with [`crate::Renderer::add_material`].
    MaterialHandle
);
handle!(
    /// An HDR environment (sky and image-based light) created with
    /// [`crate::Renderer::add_environment`] (ADR-0102).
    EnvironmentHandle
);
handle!(
    /// A light probe grid uploaded with [`crate::Renderer::add_probe_grid`] (ADR-0102).
    ProbeGridHandle
);
handle!(
    /// A color grading 3D LUT uploaded with [`crate::Renderer::add_lut`] (ADR-0104).
    LutHandle
);
handle!(
    /// A particle effect uploaded with [`crate::Renderer::add_particle_effect`] (ADR-0150).
    ParticleEffectHandle
);

#[cfg(test)]
mod tests {
    use super::{MaterialHandle, MeshHandle};

    #[test]
    fn handles_serialize_as_integers() {
        let handle = MeshHandle::new(7);
        assert_eq!(serde_json::to_string(&handle).expect("json"), "7");
        let back: MeshHandle = serde_json::from_str("7").expect("parse");
        assert_eq!(back, handle);
        assert_eq!(back.index(), 7);
        assert!(MaterialHandle::new(1) < MaterialHandle::new(2));
    }
}
