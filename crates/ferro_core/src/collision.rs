//! Collision files (`*.collision.ron`, ADR-0034, ADR-0130): the collision shapes of an imported
//! model, written by the import pipeline (`ferro_assets`) and read by the physics
//! (`ferro_physics`), two crates of the same layer that only share this format.
//!
//! The shapes are in the object space of the model's LOD0 (meters, +Y up, pivot at the base) and
//! add up to one compound:
//!
//! ```ron
//! CollisionAsset(
//!     shapes: [
//!         ConvexHull(points: [(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), (0.0, 0.5, 0.0), (0.0, 0.0, 0.5)]),
//!         TriMesh(vertices: [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 0.0, 1.0)], indices: [(0, 1, 2)]),
//!     ],
//! )
//! ```

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::content::to_ron;
use crate::diagnostic::Diagnostic;
use crate::ron_slice::RonSlice;

/// Suffix of collision files, after the model's name (`processed/props/crate.collision.ron`).
pub const COLLISION_SUFFIX: &str = ".collision.ron";

/// The collision of a model in object space; the shapes add up (a compound).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollisionAsset {
    /// Every shape.
    pub shapes: Vec<CollisionShape>,
}

/// One collision shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum CollisionShape {
    /// The convex hull of these points (meters, object space).
    ConvexHull {
        /// The hull's vertices.
        points: Vec<[f32; 3]>,
    },
    /// A triangle mesh for static geometry.
    TriMesh {
        /// Vertex positions (meters, object space).
        vertices: Vec<[f32; 3]>,
        /// Counter-clockwise triangles.
        indices: Vec<[u32; 3]>,
    },
}

impl CollisionShape {
    /// The variant's name as written in the file (`ConvexHull`, `TriMesh`).
    pub fn variant(&self) -> &'static str {
        match self {
            Self::ConvexHull { .. } => "ConvexHull",
            Self::TriMesh { .. } => "TriMesh",
        }
    }

    /// Number of points: the hull's vertices or the mesh's vertices.
    pub fn point_count(&self) -> usize {
        match self {
            Self::ConvexHull { points } => points.len(),
            Self::TriMesh { vertices, .. } => vertices.len(),
        }
    }
}

impl CollisionAsset {
    /// Parses the text of the collision file `file`. An error has the file, the line and
    /// column, the field path in the file (`shapes[2].points`), what was expected and found,
    /// and a "did you mean" for misspelled fields and variants (ADR-0093).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Diagnostic> {
        RonSlice::document(file, text).parse()
    }

    /// The file's text: RON with LF line endings and a final newline, the same bytes on every
    /// platform.
    pub fn to_ron(&self) -> Result<String, Diagnostic> {
        let mut text = to_ron(self)?.replace("\r\n", "\n");
        if !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
    }

    /// Number of points (hull vertices and mesh vertices) over all shapes.
    pub fn point_count(&self) -> usize {
        self.shapes.iter().map(CollisionShape::point_count).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::{COLLISION_SUFFIX, CollisionAsset, CollisionShape};

    fn sample() -> CollisionAsset {
        CollisionAsset {
            shapes: vec![
                CollisionShape::ConvexHull {
                    points: vec![
                        [0.0, 0.0, 0.0],
                        [0.5, 0.0, 0.0],
                        [0.0, 0.5, 0.0],
                        [0.0, 0.0, 0.5],
                    ],
                },
                CollisionShape::TriMesh {
                    vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                    indices: vec![[0, 1, 2]],
                },
            ],
        }
    }

    #[test]
    fn the_text_round_trips_with_lf_line_endings() {
        let asset = sample();
        let text = asset.to_ron().expect("ron");
        assert!(text.starts_with("CollisionAsset("), "{text}");
        assert!(
            text.contains("ConvexHull(") && text.contains("TriMesh("),
            "{text}"
        );
        assert!(!text.contains('\r') && text.ends_with('\n'), "{text:?}");
        assert_eq!(
            CollisionAsset::from_ron(&text, "a.collision.ron").expect("parse"),
            asset
        );
        assert_eq!(asset.point_count(), 7);
        assert_eq!(asset.shapes[1].variant(), "TriMesh");
        assert_eq!(COLLISION_SUFFIX, ".collision.ron");
    }

    #[test]
    fn the_text_is_the_one_of_adr_0034() {
        // The exact bytes the import pipeline wrote before the format moved here.
        let asset = CollisionAsset {
            shapes: vec![CollisionShape::TriMesh {
                vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                indices: vec![[0, 1, 2]],
            }],
        };
        let expected = [
            "CollisionAsset(",
            "    shapes: [",
            "        TriMesh(",
            "            vertices: [",
            "                (0.0, 0.0, 0.0),",
            "                (1.0, 0.0, 0.0),",
            "                (0.0, 0.0, 1.0),",
            "            ],",
            "            indices: [",
            "                (0, 1, 2),",
            "            ],",
            "        ),",
            "    ],",
            ")",
            "",
        ];
        assert_eq!(asset.to_ron().expect("ron"), expected.join("\n"));
        // Hand-written files: integers for floats, without the struct name.
        let hand = "(shapes: [ConvexHull(points: [(0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1)])])";
        let parsed = CollisionAsset::from_ron(hand, "hand.collision.ron").expect("parse");
        assert_eq!(parsed.point_count(), 4);
    }

    #[test]
    fn errors_name_the_file_the_position_and_the_field() {
        let text = "CollisionAsset(\n    shapes: [\n        ConvexHull(points: [(0, 0, 0)]),\n        \
                    TriMesh(vertices: [(0, 0, 0)], indice: [(0, 0, 0)]),\n    ],\n)\n";
        let error = CollisionAsset::from_ron(text, "props/crate.collision.ron").expect_err("typo");
        assert_eq!(error.file.as_deref(), Some("props/crate.collision.ron"));
        assert_eq!((error.line, error.column), (Some(4), Some(40)));
        assert_eq!(error.found.as_deref(), Some("`indice`"));
        assert!(
            error.message.ends_with("did you mean `indices`?"),
            "{}",
            error.message
        );
        assert!(
            error
                .field
                .as_deref()
                .is_some_and(|f| f.starts_with("shapes[1]")),
            "{error:?}"
        );

        let error = CollisionAsset::from_ron("(shapes: [Hull(points: [])])", "c.collision.ron")
            .expect_err("unknown variant");
        assert!(
            error
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("`ConvexHull`")),
            "{error:?}"
        );
        let error =
            CollisionAsset::from_ron("CollisionAsset(shape: [])", "c.ron").expect_err("typo");
        assert_eq!(error.found.as_deref(), Some("`shape`"));
    }

    #[test]
    fn the_schema_names_both_shapes() {
        let schema = serde_json::to_string(&schemars::schema_for!(CollisionAsset)).expect("json");
        assert!(
            schema.contains("ConvexHull") && schema.contains("TriMesh"),
            "{schema}"
        );
    }
}
