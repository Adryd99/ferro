//! Test components and a temporary content folder shared by the loader tests.

#![allow(dead_code, reason = "each test file uses a part of the helpers")]

use std::path::Path;

use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_ecs::{Component, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sphere {
    pub radius: f32,
    pub offset: [f32; 3],
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Cuboid {
    pub half: [f32; 3],
    pub offset: [f32; 3],
}

/// The hitboxes of the design §5 prefab.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Hitboxes {
    pub head: Sphere,
    pub body: Cuboid,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Health {
    pub max: u32,
    #[serde(default)]
    pub current: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Peek {
    Wide,
    Jiggle,
    Shoulder,
    Hold,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BotBrain {
    pub reaction_ms: u32,
    pub peek: Peek,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct SpawnPoint;

/// A world with the engine's content types and the test components registered.
pub fn world() -> World {
    let mut world = World::new();
    ferro_scene::register(&mut world).expect("engine content");
    world.register::<Hitboxes>().expect("register");
    world.register::<Health>().expect("register");
    world.register::<BotBrain>().expect("register");
    world.register::<SpawnPoint>().expect("register");
    world
}

/// A temporary content folder.
pub struct Content {
    dir: tempfile::TempDir,
}

impl Content {
    /// An empty content folder.
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("temporary folder"),
        }
    }

    /// Writes `text` at `path` (relative, `/` separators), creating folders.
    pub fn file(&self, path: &str, text: &str) -> &Self {
        let file = path
            .split('/')
            .fold(self.dir.path().to_path_buf(), |dir, segment| {
                dir.join(segment)
            });
        std::fs::create_dir_all(file.parent().expect("a file has a folder")).expect("folders");
        std::fs::write(&file, text).expect("write");
        self
    }

    /// The folder on disk.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The folder as a content root.
    pub fn root(&self) -> ContentRoot {
        ContentRoot::new(self.dir.path())
    }
}

/// An asset path.
pub fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

/// The diagnostic at `file:line:column`, with a readable failure listing all of them.
pub fn at<'a>(diagnostics: &'a [Diagnostic], file: &str, line: u32, column: u32) -> &'a Diagnostic {
    diagnostics
        .iter()
        .find(|d| {
            d.file.as_deref() == Some(file) && d.line == Some(line) && d.column == Some(column)
        })
        .unwrap_or_else(|| {
            panic!(
                "no diagnostic at {file}:{line}:{column} in:\n{}",
                listing(diagnostics)
            )
        })
}

/// One diagnostic per line, as the CLI prints them.
pub fn listing(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}
