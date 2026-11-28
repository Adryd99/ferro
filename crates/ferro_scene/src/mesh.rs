//! What an entity looks like (design §5, ADR-0096): a mesh from a model file or a built-in
//! primitive, drawn with a material.

use ferro_core::AssetPath;
use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Built-in shapes of unit size, scaled by the entity's `Transform`: the blockout of the
/// trainer's maps and placeholders for models that do not exist yet.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum Primitive {
    /// A cube with 1 m edges, centered on the origin.
    Cube,
    /// A 1 × 1 m square in the XZ plane at y = 0, facing +Y.
    Plane,
    /// A sphere of 1 m diameter, centered on the origin.
    Sphere,
}

/// Draws a mesh with a material: `"MeshRenderer": (mesh: "models/bot.glb#mesh0", material:
/// "materials/bot_red.ron")` or `(primitive: Cube, material: ...)`. Exactly one of `mesh` and
/// `primitive` is set; the loader checks it where the value is written.
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeshRenderer {
    /// A mesh of a model file (`models/bot.glb#mesh0`).
    #[serde(default)]
    pub mesh: Option<AssetPath>,
    /// A built-in shape, instead of `mesh`.
    #[serde(default)]
    pub primitive: Option<Primitive>,
    /// The material file (`materials/bot_red.ron`).
    pub material: AssetPath,
}

impl MeshRenderer {
    /// What is wrong with the mesh source, if anything: both or neither of `mesh` and
    /// `primitive`.
    pub fn source_problem(&self) -> Option<&'static str> {
        match (&self.mesh, &self.primitive) {
            (Some(_), Some(_)) => Some(
                "`MeshRenderer` has both `mesh` and `primitive`; keep one (write `mesh: None` to \
                 use the primitive)",
            ),
            (None, None) => Some("`MeshRenderer` needs a `mesh` or a `primitive`"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::{MeshRenderer, Primitive};

    #[test]
    fn the_design_line_parses_unchanged() {
        let renderer: MeshRenderer = RonSlice::document(
            "prefabs/bot.ron",
            r#"(mesh: "models/bot.glb#mesh0", material: "materials/bot_red.ron")"#,
        )
        .parse()
        .expect("valid");
        assert_eq!(
            renderer.mesh.as_ref().map(ToString::to_string).as_deref(),
            Some("models/bot.glb#mesh0")
        );
        assert_eq!(renderer.primitive, None);
        assert_eq!(renderer.source_problem(), None);
    }

    #[test]
    fn exactly_one_mesh_source() {
        let cube: MeshRenderer =
            RonSlice::document("p.ron", r#"(primitive: Cube, material: "materials/a.ron")"#)
                .parse()
                .expect("valid");
        assert_eq!(cube.primitive, Some(Primitive::Cube));
        assert_eq!(cube.source_problem(), None);
        let both = MeshRenderer {
            mesh: cube.material.clone().into(),
            ..cube.clone()
        };
        assert!(both.source_problem().is_some_and(|p| p.contains("both")));
        let neither = MeshRenderer {
            primitive: None,
            ..cube
        };
        assert!(
            neither
                .source_problem()
                .is_some_and(|p| p.contains("needs"))
        );
        assert_eq!(
            serde_json::to_value(Primitive::Sphere).expect("json"),
            serde_json::json!("Sphere")
        );
    }
}
