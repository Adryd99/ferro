//! Collision files in the physics (ADR-0130): the [`CollisionFile`] component, the checked shapes
//! of a file ([`CollisionShapes`]) and the [`CollisionFiles`] resource that reads them through the
//! content folder.
//!
//! The import pipeline writes `<model>.collision.ron` next to a processed model (ADR-0034) in the
//! format of [`ferro_core::CollisionAsset`]. A prefab uses it with
//! `"CollisionFile": (collision: "processed/props/crate.collision.ron")`: the entity's body gets
//! one collider per shape of the file, in file order, so collider `i` of the body
//! ([`crate::RayHit::collider`]) is shape `i` of the file.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferro_core::math::Vec3;
use ferro_core::{
    AssetPath, COLLISION_SUFFIX, CollisionAsset, CollisionShape, ContentRoot, Diagnostic, RonSlice,
    field_path,
};
use ferro_ecs::{Component, Resource};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::body::{Collider, default_friction};
use crate::shapes::ColliderShape;

/// A body made of the shapes of a collision file written by `ferro import` (ADR-0130):
/// `CollisionFile(collision: "processed/props/crate.collision.ron")`. With a `Transform` it makes
/// the entity a body like a [`Collider`] does (static without a `RigidBody`, in the `World` layer
/// without `CollisionLayers`), with one collider per shape in file order; the `Transform` scale
/// scales the shapes, which are in the model's object space. An entity has a `Collider` or a
/// `CollisionFile`, not both.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollisionFile {
    /// The collision file, a path in the content folder ending in `.collision.ron`.
    pub collision: AssetPath,
    /// Coulomb friction of every shape, as [`Collider::friction`] (default 0.5).
    #[serde(default = "default_friction")]
    pub friction: f32,
    /// Bounciness in [0, 1] of every shape, as [`Collider::restitution`] (default 0).
    #[serde(default)]
    pub restitution: f32,
    /// Every shape detects overlaps without pushing anything (default false).
    #[serde(default)]
    pub sensor: bool,
}

impl CollisionFile {
    /// The shapes of `collision`, solid, with the default material.
    pub fn new(collision: AssetPath) -> Self {
        Self {
            collision,
            friction: default_friction(),
            restitution: 0.0,
            sensor: false,
        }
    }

    /// One collider per shape of `shapes`, in file order, with this component's material and
    /// the points scaled by `scale` along each axis of the entity's frame (the `Transform` scale,
    /// applied before the body's translation and rotation).
    pub fn colliders(&self, shapes: &CollisionShapes, scale: Vec3) -> Vec<Collider> {
        shapes
            .shapes()
            .iter()
            .map(|shape| Collider {
                friction: self.friction,
                restitution: self.restitution,
                sensor: self.sensor,
                ..Collider::new(scaled(shape, scale))
            })
            .collect()
    }
}

/// `shape` with every point multiplied by `scale` (unchanged for a unit scale).
fn scaled(shape: &ColliderShape, scale: Vec3) -> ColliderShape {
    if scale == Vec3::ONE {
        return shape.clone();
    }
    let scale_all = |points: &[Vec3]| points.iter().map(|p| *p * scale).collect();
    match shape {
        ColliderShape::ConvexHull { points } => ColliderShape::ConvexHull {
            points: scale_all(points),
        },
        ColliderShape::TriMesh { vertices, indices } => ColliderShape::TriMesh {
            vertices: scale_all(vertices),
            indices: indices.clone(),
        },
        other => other.clone(),
    }
}

/// The shapes of a collision file, checked: each one builds a collider (a `ConvexHull` has at
/// least 4 finite points with volume, a `TriMesh` finite vertices, at least one triangle and
/// valid indices), and there is at least one. Warnings (pieces larger than
/// [`crate::body::MAX_PRECISE_SIZE`]) are kept for whoever reports them.
#[derive(Debug, Clone, PartialEq)]
pub struct CollisionShapes {
    shapes: Vec<ColliderShape>,
    warnings: Vec<Diagnostic>,
}

impl CollisionShapes {
    /// Parses and checks the text of the collision file `file`: every problem (errors and the
    /// warnings found with them) has the file, the line and column and the field in the file
    /// (`shapes[2].points`), what was expected and what was found (`ferro validate` runs the same
    /// checks).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let asset = CollisionAsset::from_ron(text, file).map_err(|error| vec![error])?;
        let document = RonSlice::document(file, text);
        let place = |diagnostic: Diagnostic| match diagnostic.field.clone() {
            Some(field) if diagnostic.line.is_none() => document.place(diagnostic, &field),
            _ => diagnostic,
        };
        match Self::from_asset(&asset, file) {
            Ok(mut shapes) => {
                shapes.warnings = shapes.warnings.into_iter().map(place).collect();
                Ok(shapes)
            }
            Err(problems) => Err(problems.into_iter().map(place).collect()),
        }
    }

    /// Checks the shapes of `asset` (built in code, or parsed); `file` names it in the
    /// diagnostics, which have the field in the file but no position.
    pub fn from_asset(asset: &CollisionAsset, file: &str) -> Result<Self, Vec<Diagnostic>> {
        if asset.shapes.is_empty() {
            return Err(vec![
                Diagnostic::error("the collision file has no shapes")
                    .in_file(file)
                    .field("shapes")
                    .expected("at least one shape")
                    .found("an empty list"),
            ]);
        }
        let mut shapes = Vec::with_capacity(asset.shapes.len());
        let mut problems = Vec::new();
        let mut warnings = Vec::new();
        for (index, written) in asset.shapes.iter().enumerate() {
            let shape = collider_shape(written);
            let at = field_path::join_index("shapes", index);
            if let Err(problem) = shape.to_shared() {
                problems.push(
                    Diagnostic::error(format!(
                        "shape {index} (`{}`) cannot be a collider",
                        written.variant()
                    ))
                    .in_file(file)
                    .field(field_path::join(&at, &problem.field))
                    .expected(problem.expected)
                    .found(problem.found),
                );
                continue;
            }
            let found = Collider::new(shape.clone()).validate();
            for warning in found.into_iter().filter(|found| !found.is_error()) {
                let inner = warning
                    .field
                    .as_deref()
                    .and_then(|field| field.strip_prefix("shape."))
                    .map(|field| field_path::join(&at, field))
                    .unwrap_or_else(|| at.clone());
                warnings.push(Diagnostic {
                    message: format!("shape {index}: {}", warning.message),
                    field: Some(inner),
                    file: Some(file.to_owned()),
                    ..warning
                });
            }
            shapes.push(shape);
        }
        if problems.is_empty() {
            Ok(Self { shapes, warnings })
        } else {
            Err(problems)
        }
    }

    /// Reads, parses and checks the collision file `path` of `root` (letter case exact,
    /// ADR-0093); a path that is not a whole `*.collision.ron` file is a problem too.
    pub fn load(root: &ContentRoot, path: &AssetPath) -> Result<Self, Vec<Diagnostic>> {
        if path.label().is_some() || !path.path().ends_with(COLLISION_SUFFIX) {
            return Err(vec![
                Diagnostic::error(format!("`{path}` is not a collision file"))
                    .in_file(path.path())
                    .expected(format!(
                        "a whole `*{COLLISION_SUFFIX}` file written by `ferro import`"
                    ))
                    .found(format!("`{path}`")),
            ]);
        }
        let text = root
            .read_to_string(path)
            .map_err(|error| vec![error.to_diagnostic()])?;
        Self::from_ron(&text, path.path())
    }

    /// The shapes, in file order.
    pub fn shapes(&self) -> &[ColliderShape] {
        &self.shapes
    }

    /// Number of shapes (at least one).
    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    /// Always false: a checked file has at least one shape.
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// The warnings found by the checks.
    pub fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }
}

/// The physics shape of a shape of the file.
fn collider_shape(shape: &CollisionShape) -> ColliderShape {
    let points = |list: &[[f32; 3]]| list.iter().copied().map(Vec3::from_array).collect();
    match shape {
        CollisionShape::ConvexHull { points: hull } => ColliderShape::ConvexHull {
            points: points(hull),
        },
        CollisionShape::TriMesh { vertices, indices } => ColliderShape::TriMesh {
            vertices: points(vertices),
            indices: indices.clone(),
        },
    }
}

/// What reading a collision file gave: its shapes or its problems.
pub type LoadedCollision = Result<Arc<CollisionShapes>, Arc<[Diagnostic]>>;

/// The collision files of a world (ADR-0130), read through the content folder the app gives
/// ([`CollisionFiles::new`]) the first time the `physics_sync` system meets them. The result of
/// each read, shapes or problems, is kept for the life of the world, so every tick and every body
/// see the same version of a file. Derived from content: a resource that is never registered, so
/// in no snapshot and no state hash, and kept by `World::restore`.
#[derive(Resource, Debug, Default)]
pub struct CollisionFiles {
    root: Option<ContentRoot>,
    files: BTreeMap<AssetPath, LoadedCollision>,
}

impl CollisionFiles {
    /// The collision files of the content folder `root`.
    pub fn new(root: ContentRoot) -> Self {
        Self {
            root: Some(root),
            files: BTreeMap::new(),
        }
    }

    /// The content folder files are read from; `None` for a world that only has the files
    /// given with [`CollisionFiles::insert`].
    pub fn root(&self) -> Option<&ContentRoot> {
        self.root.as_ref()
    }

    /// Gives the shapes of `path` without reading it (content built in code: tests, builtin
    /// scenes); replaces what was read before, and the bodies made from `path` get the new
    /// shapes at the next `physics_sync`.
    pub fn insert(&mut self, path: AssetPath, shapes: CollisionShapes) {
        self.files.insert(path, Ok(Arc::new(shapes)));
    }

    /// The shapes of `path`, read and checked the first time and kept, or the problems of that
    /// read (also kept). The warnings of a file are logged when it is read.
    pub fn get(&mut self, path: &AssetPath) -> LoadedCollision {
        if let Some(loaded) = self.files.get(path) {
            return loaded.clone();
        }
        let loaded = match &self.root {
            Some(root) => CollisionShapes::load(root, path),
            None => Err(vec![
                Diagnostic::error(format!(
                    "no content folder to read `{path}` from: the app inserts the resource \
                     `CollisionFiles::new(content_root)`"
                ))
                .in_file(path.path()),
            ]),
        };
        let loaded = match loaded {
            Ok(shapes) => {
                for warning in shapes.warnings() {
                    tracing::warn!("{warning}");
                }
                Ok(Arc::new(shapes))
            }
            Err(problems) => Err(Arc::from(problems)),
        };
        self.files.insert(path.clone(), loaded.clone());
        loaded
    }

    /// The paths read or given so far, in order.
    pub fn paths(&self) -> impl Iterator<Item = &AssetPath> + '_ {
        self.files.keys()
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{AssetPath, CollisionAsset, CollisionShape, ContentRoot};

    use super::{CollisionFile, CollisionFiles, CollisionShapes};
    use crate::shapes::ColliderShape;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid asset path")
    }

    fn cube(half: f32) -> CollisionShape {
        let mut points = Vec::new();
        for x in [-half, half] {
            for y in [0.0, 2.0 * half] {
                for z in [-half, half] {
                    points.push([x, y, z]);
                }
            }
        }
        CollisionShape::ConvexHull { points }
    }

    fn floor() -> CollisionShape {
        CollisionShape::TriMesh {
            vertices: vec![
                [-2.0, 0.0, -2.0],
                [2.0, 0.0, -2.0],
                [2.0, 0.0, 2.0],
                [-2.0, 0.0, 2.0],
            ],
            indices: vec![[0, 2, 1], [0, 3, 2]],
        }
    }

    #[test]
    fn shapes_become_colliders_in_file_order() {
        let file = CollisionAsset {
            shapes: vec![cube(0.5), floor()],
        };
        let shapes = CollisionShapes::from_asset(&file, "crate.collision.ron").expect("valid");
        assert_eq!(shapes.len(), 2);
        assert!(shapes.warnings().is_empty());
        let component = CollisionFile {
            friction: 0.8,
            sensor: true,
            ..CollisionFile::new(asset("processed/props/crate.collision.ron"))
        };
        let colliders = component.colliders(&shapes, Vec3::ONE);
        assert_eq!(colliders.len(), 2);
        assert!(matches!(
            colliders[0].shape,
            ColliderShape::ConvexHull { .. }
        ));
        assert!(matches!(colliders[1].shape, ColliderShape::TriMesh { .. }));
        assert!(colliders.iter().all(|c| c.friction == 0.8 && c.sensor));
        // The scale multiplies every point along its axis.
        let scaled = component.colliders(&shapes, Vec3::new(2.0, 1.0, 3.0));
        let ColliderShape::ConvexHull { points } = &scaled[0].shape else {
            panic!("a hull");
        };
        assert!(points.contains(&Vec3::new(1.0, 1.0, 1.5)), "{points:?}");
        let ColliderShape::TriMesh { vertices, indices } = &scaled[1].shape else {
            panic!("a mesh");
        };
        assert_eq!(vertices[2], Vec3::new(4.0, 0.0, 6.0));
        assert_eq!(indices, &[[0, 2, 1], [0, 3, 2]]);
    }

    #[test]
    fn problems_name_the_file_the_shape_and_its_position() {
        let text = "CollisionAsset(\n    shapes: [\n        ConvexHull(points: [(0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0)]),\n        TriMesh(vertices: [(0, 0, 0), (1, 0, 0), (0, 0, 1)], indices: [(0, 1, 2), (0, 1, 3)]),\n        ConvexHull(points: [(0, 0, 0)]),\n    ],\n)\n";
        let problems =
            CollisionShapes::from_ron(text, "props/crate.collision.ron").expect_err("invalid");
        let summary: Vec<(Option<u32>, Option<&str>)> = problems
            .iter()
            .map(|d| (d.line, d.field.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (Some(3), Some("shapes[0].points")),
                (Some(4), Some("shapes[1].indices[1]")),
                (Some(5), Some("shapes[2].points")),
            ]
        );
        let flat = &problems[0];
        assert_eq!(flat.file.as_deref(), Some("props/crate.collision.ron"));
        assert_eq!(flat.column, Some(20), "at the key `points`: {flat}");
        assert!(flat.message.starts_with("shape 0 (`ConvexHull`)"), "{flat}");
        assert_eq!(
            flat.found.as_deref(),
            Some("4 points without volume"),
            "a flat hull"
        );
        assert_eq!(problems[1].found.as_deref(), Some("3"));
        // A parse error is the only problem, with its position.
        let typo = CollisionShapes::from_ron("(shapes: [Hul(points: [])])", "c.collision.ron")
            .expect_err("unknown variant");
        assert_eq!(typo.len(), 1);
        assert!(typo[0].message.contains("ConvexHull"), "{}", typo[0]);
        let empty = CollisionShapes::from_ron("CollisionAsset(shapes: [])", "c.collision.ron")
            .expect_err("no shapes");
        assert_eq!(empty[0].field.as_deref(), Some("shapes"));
        assert_eq!(empty[0].line, Some(1));
    }

    #[test]
    fn large_pieces_are_warnings_with_their_shape() {
        let text = "CollisionAsset(shapes: [TriMesh(vertices: [(0, 0, 0), (300, 0, 0), (0, 0, 1)], indices: [(0, 1, 2)])])";
        let shapes = CollisionShapes::from_ron(text, "level.collision.ron").expect("a warning");
        let [warning] = shapes.warnings() else {
            panic!("one warning: {:?}", shapes.warnings());
        };
        assert!(!warning.is_error());
        assert_eq!(warning.field.as_deref(), Some("shapes[0].indices[0]"));
        assert_eq!(warning.line, Some(1));
        assert!(warning.message.starts_with("shape 0: "), "{warning}");
    }

    #[test]
    fn files_are_read_once_through_the_content_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let path = asset("processed/props/crate.collision.ron");
        let file = dir.path().join("processed").join("props");
        std::fs::create_dir_all(&file).expect("folders");
        let text = CollisionAsset {
            shapes: vec![cube(0.5)],
        }
        .to_ron()
        .expect("ron");
        std::fs::write(file.join("crate.collision.ron"), &text).expect("write");

        let mut files = CollisionFiles::new(root);
        let first = files.get(&path).expect("read");
        // Later changes on disk do not reach this world: it keeps what it read.
        std::fs::write(file.join("crate.collision.ron"), "broken").expect("write");
        let again = files.get(&path).expect("kept");
        assert!(std::sync::Arc::ptr_eq(&first, &again));

        // Missing files, other letter cases and other files are problems that are kept too.
        let missing = files
            .get(&asset("processed/props/Crate.collision.ron"))
            .expect_err("letter case");
        assert!(missing[0].message.contains("letter case"), "{}", missing[0]);
        let model = files
            .get(&asset("processed/props/crate.glb"))
            .expect_err("not a collision file");
        assert!(model[0].message.contains("not a collision file"));
        assert_eq!(files.paths().count(), 3);

        // Without a content folder only the files given in code exist.
        let mut code = CollisionFiles::default();
        assert!(code.root().is_none());
        let problem = code.get(&path).expect_err("no folder");
        assert!(
            problem[0].message.contains("CollisionFiles::new"),
            "{}",
            problem[0]
        );
        let shapes = CollisionShapes::from_asset(
            &CollisionAsset {
                shapes: vec![cube(1.0)],
            },
            path.path(),
        )
        .expect("valid");
        code.insert(path.clone(), shapes);
        assert!(code.get(&path).is_ok(), "given in code");
    }

    #[test]
    fn the_component_reads_from_ron_with_defaults() {
        let component: CollisionFile = ferro_core::from_ron(
            "(collision: \"processed/props/crate.collision.ron\")",
            "prefab.ron",
        )
        .expect("component");
        assert_eq!(
            component,
            CollisionFile::new(asset("processed/props/crate.collision.ron"))
        );
        assert_eq!(component.friction, 0.5);
        let typo =
            ferro_core::from_ron::<CollisionFile>("(colision: \"a.collision.ron\")", "p.ron")
                .expect_err("typo");
        assert!(
            typo.expected
                .as_deref()
                .is_some_and(|e| e.contains("`collision`")),
            "{typo:?}"
        );
        // The file is an asset path for the reference checks of the scene loader (ADR-0093).
        let mut world = ferro_ecs::World::new();
        world.register::<CollisionFile>().expect("register");
        let value = serde_json::to_value(&component).expect("json");
        let paths = world
            .registry()
            .asset_paths("CollisionFile", &value)
            .expect("asset paths");
        assert_eq!(
            paths,
            [(
                "collision".to_owned(),
                asset("processed/props/crate.collision.ron")
            )]
        );
    }
}
