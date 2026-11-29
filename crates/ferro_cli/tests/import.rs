//! End-to-end tests of `ferro import` (ADR-0131): a procedural model through the builtin tools
//! (copied into `raw/`, re-imported with its license, byte-identical twice, read back by the
//! physics in a scene), the options and license rules, a failed import that keeps its source in
//! `raw/`, an import over budget, tileable materials and HDRIs, and the same model through
//! Blender when it is installed.

mod common;
mod procedural;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{arg, code, failure, ferro, json_stdout, stderr, stdout, success, temp_dir, write};
use ferro_assets::{AssetMeta, ImportProfile, ImportSettings};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, ContentRoot, SimTime};
use ferro_ecs::World;
use ferro_physics::ecs::{self as physics, PHYSICS_PHASE};
use ferro_physics::{CollisionFiles, PhysicsWorld, QueryFilter, Ray};
use serde_json::Value;

const LICENSE: [&str; 6] = [
    "--license",
    "CC0-1.0",
    "--author",
    "Ferro tests",
    "--source",
    "generated",
];

/// A test folder with an empty content folder and a raw prop downloaded outside of it.
fn folders(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = temp_dir("ferro_import", name);
    let content = dir.join("content");
    fs::create_dir_all(&content).expect("content folder");
    let download = dir.join("downloads").join("crate.glb");
    fs::create_dir_all(download.parent().expect("parent")).expect("downloads");
    fs::write(&download, procedural::prop_glb(24, 48, 64)).expect("write the model");
    (dir, content, download)
}

/// `ferro import <file> <options> --content <content> --out <dir>/out`.
fn import_line<'a>(
    file: &'a str,
    content: &'a Path,
    dir: &'a Path,
    options: &[&'a str],
) -> Vec<String> {
    let mut line: Vec<String> = vec!["import".to_owned(), file.to_owned()];
    line.extend(options.iter().map(|o| (*o).to_owned()));
    line.extend([
        "--content".to_owned(),
        arg(content).to_owned(),
        "--out".to_owned(),
        arg(&dir.join("out")).to_owned(),
    ]);
    line
}

fn run(line: &[String]) -> std::process::Output {
    let args: Vec<&str> = line.iter().map(String::as_str).collect();
    ferro(&args)
}

/// Runs an import with `--json`, expects exit 0 and returns `data`.
fn imported(line: &[String]) -> Value {
    let mut line = line.to_vec();
    line.push("--json".to_owned());
    let out = run(&line);
    assert_eq!(code(&out), Some(0), "{line:?}\nstderr: {}", stderr(&out));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], true, "{doc}");
    assert_eq!(doc["command"], "import");
    doc["data"].clone()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("an array")
        .iter()
        .map(|v| v.as_str().expect("a string").to_owned())
        .collect()
}

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

#[test]
fn a_procedural_prop_is_imported_with_the_builtin_tools() {
    let (dir, content, download) = folders("builtin");
    let mut options = vec![
        "--profile",
        "prop",
        "--no-blender",
        "--no-preview",
        "--threads",
        "2",
    ];
    options.extend(LICENSE);
    let data = imported(&import_line(arg(&download), &content, &dir, &options));

    // Copied into raw/ (the folder of its profile), then imported beside it under processed/.
    assert_eq!(data["kind"], "model");
    assert_eq!(strings(&data["staged"]), ["raw/props/crate.glb"]);
    assert_eq!(data["source"], "raw/props/crate.glb");
    assert_eq!(data["manifest"], "processed/props/crate.glb.meta.ron");
    assert_eq!(data["profile"], "prop");
    assert_eq!(data["within_budget"], true, "{data}");
    assert!(
        data["work"]
            .as_str()
            .is_some_and(|work| Path::new(work).ends_with(Path::new("import").join("crate"))),
        "{data}"
    );
    let triangles: Vec<u64> = data["lods"]
        .as_array()
        .expect("lods")
        .iter()
        .map(|lod| lod["triangles"].as_u64().expect("count"))
        .collect();
    assert_eq!(triangles.len(), 4, "LOD0 and the three LODs of a prop");
    // Below the budget nothing is decimated; the cleanup drops the degenerate triangles of
    // the two poles.
    assert_eq!(triangles[0], 24 * 48 * 2 - 2 * 48);
    assert!(triangles.windows(2).all(|w| w[1] < w[0]), "{triangles:?}");
    let roles: Vec<&str> = data["textures"]
        .as_array()
        .expect("textures")
        .iter()
        .map(|t| t["role"].as_str().expect("role"))
        .collect();
    assert_eq!(roles, ["albedo", "normal", "orm"]);
    assert_eq!(data["collision"]["kind"], "convex_hull");
    assert_eq!(
        data["collision"]["path"],
        "processed/props/crate.collision.ron"
    );
    let outputs: Vec<&str> = data["outputs"]
        .as_array()
        .expect("outputs")
        .iter()
        .map(|o| o["path"].as_str().expect("path"))
        .collect();
    assert_eq!(
        outputs,
        [
            "processed/props/crate.glb",
            "processed/props/crate_albedo.ktx2",
            "processed/props/crate_normal.ktx2",
            "processed/props/crate_orm.ktx2",
            "processed/props/crate.collision.ron"
        ]
    );
    assert!(
        data["warnings"]
            .as_array()
            .expect("warnings")
            .iter()
            .any(|w| w.as_str().is_some_and(|w| w.starts_with("builtin tools"))),
        "{data}"
    );
    let root = ContentRoot::new(&content);
    for file in outputs
        .iter()
        .chain(["processed/props/crate.glb.meta.ron", "raw/props/crate.glb"].iter())
    {
        assert!(root.exists(&asset(file)), "{file}");
    }
    let manifest = fs::read(content.join("processed/props/crate.glb.meta.ron")).expect("manifest");

    // A re-import from the content folder keeps the license and writes the same bytes.
    let out = run(&import_line(
        "raw/props/crate.glb",
        &content,
        &dir,
        &["--profile", "prop", "--no-blender", "--no-preview"],
    ));
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    for expected in [
        "imported raw/props/crate.glb (model, profile prop)",
        "tools: ferro builtin cleanup (meshoptimizer, no bake)",
        "cleanup: 2304 triangles in, 1 island (removed 0), 2208 after cleanup, 2208 in LOD0",
        "levels of detail:\n  lod0  2208 triangles  1223 vertices\n  lod1  1104 triangles",
        "textures:\n  processed/props/crate_albedo.ktx2  albedo  material 0  64 px  \
         Bc7RgbaUnormSrgb  7 mips",
        "collision: convex_hull, 1 shape, ",
        "budget of profile prop: within budget\n  ok  lod0 triangles",
        "outputs:\n  processed/props/crate.glb ",
        "manifest: processed/props/crate.glb.meta.ron",
        "warnings:\n  - ",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert!(!text.contains("copied into raw/"), "{text}");
    let again = fs::read(content.join("processed/props/crate.glb.meta.ron")).expect("manifest");
    assert_eq!(again, manifest, "same source and settings, same bytes");
    let manifest = String::from_utf8(again).expect("text");
    assert!(
        manifest.contains("author: \"Ferro tests\""),
        "the license is kept: {manifest}"
    );

    // The content validates and lists its license.
    let validated = success("validate", &["--content", arg(&content)]);
    assert_eq!(validated["errors"], 0, "{validated}");
    let formats: Vec<(String, Value)> = validated["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| {
            (
                f["file"].as_str().expect("file").to_owned(),
                f["format"].clone(),
            )
        })
        .collect();
    assert!(formats.contains(&(
        "processed/props/crate.glb.meta.ron".to_owned(),
        "asset_meta".into()
    )));
    assert!(formats.contains(&(
        "processed/props/crate.collision.ron".to_owned(),
        "collision".into()
    )));
    let out = ferro(&["assets", "licenses", "--content", arg(&content), "--json"]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let doc = json_stdout(&out);
    assert_eq!(doc["command"], "assets licenses");
    let licenses = &doc["data"];
    assert_eq!(licenses["count"], 1);
    assert_eq!(licenses["entries"][0]["license"]["author"], "Ferro tests");
}

/// A world with the scene and physics types, the collision files of `content`, and `scene`
/// spawned and synced by one physics tick.
fn physics_scene(content: &Path, scene: &str) -> World {
    let root = ContentRoot::new(content);
    let mut world = World::new();
    world
        .register_resource::<SimTime>()
        .expect("register SimTime");
    world.insert_resource(SimTime::default());
    ferro_scene::register(&mut world).expect("scene types");
    physics::register(&mut world).expect("physics types");
    world.insert_resource(CollisionFiles::new(root.clone()));
    let scene = ferro_scene::load_scene(&root, world.registry(), &asset(scene))
        .unwrap_or_else(|error| panic!("the scene loads: {error}"));
    scene.spawn(&mut world).expect("spawn");
    for system in physics::SYSTEMS.iter().filter(|s| s.phase == PHYSICS_PHASE) {
        (system.run)(&mut world);
    }
    world
}

#[test]
fn an_imported_prop_collides_in_a_scene() {
    let (dir, content, download) = folders("scene");
    let mut options = vec![
        "--profile",
        "prop",
        "--no-blender",
        "--no-preview",
        "--threads",
        "2",
    ];
    options.extend(LICENSE);
    imported(&import_line(arg(&download), &content, &dir, &options));
    write(
        &content,
        "materials/crate.ron",
        r#"Material(
    model: StandardPbr,
    albedo: "processed/props/crate_albedo.ktx2",
    normal: "processed/props/crate_normal.ktx2",
    orm: "processed/props/crate_orm.ktx2",
)
"#,
    );
    write(
        &content,
        "prefabs/crate.ron",
        r#"Prefab(
    components: {
        "MeshRenderer": (mesh: "processed/props/crate.glb#mesh0", material: "materials/crate.ron"),
        "CollisionFile": (collision: "processed/props/crate.collision.ron"),
    },
)
"#,
    );
    write(
        &content,
        "scenes/props.ron",
        r#"Scene(
    entities: [
        (name: "crate", prefab: "prefabs/crate.ron", transform: (pos: (2, 0, 0))),
    ],
)
"#,
    );
    let world = physics_scene(&content, "scenes/props.ron");
    assert!(world.resource::<PhysicsWorld>().issues().is_empty());
    let crate_entity = world.find_by_name("crate").expect("the crate");
    // The prop is 1 m tall with its pivot at the base: a ray at half its height hits its hull.
    let (hit, ray) = physics::raycast(
        &world,
        Ray::new(Vec3::new(-5.0, 0.5, 0.0), Vec3::X),
        100.0,
        &QueryFilter::default(),
    )
    .expect("the ray hits the crate");
    assert_eq!((hit, ray.collider), (crate_entity, 0));
    assert!((ray.point.x - 1.5).abs() < 0.04, "{ray:?}");
    assert!(
        physics::raycast(
            &world,
            Ray::new(Vec3::new(-5.0, 1.2, 0.0), Vec3::X),
            100.0,
            &QueryFilter::default(),
        )
        .is_none(),
        "above the crate"
    );

    // The CLI runs the scene in the game's app with the collision files of its content folder:
    // a ball dropped from 3 m lands on the crate (there is no floor) instead of falling through.
    write(
        &content,
        "scenes/drop.ron",
        r#"Scene(
    entities: [
        (name: "crate", prefab: "prefabs/crate.ron"),
        (name: "ball", transform: (pos: (0, 3, 0)),
         components: {
             "Collider": (shape: Sphere(radius: 0.2)),
             "RigidBody": (kind: Dynamic),
         }),
    ],
)
"#,
    );
    let out = ferro(&[
        "inspect",
        "scenes/drop.ron",
        "--tick",
        "128",
        "--entity",
        "ball",
        "--content",
        arg(&content),
        "--json",
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let ball = json_stdout(&out)["data"].clone();
    let height = ball["entity"]["components"]["Transform"]["translation"][1]
        .as_f64()
        .unwrap_or_else(|| panic!("the ball's height: {ball}"));
    // Falling freely it would be 1.9 m below the origin after one second.
    assert!(height > 0.5, "the ball fell through the crate: {height}");
    // The physics had the content folder from the start: no problem was logged on the way.
    assert!(!stderr(&out).contains("physics_sync"), "{}", stderr(&out));
    let out = ferro(&[
        "sim",
        "scenes/drop.ron",
        "--ticks",
        "4",
        "--content",
        arg(&content),
        "--out",
        arg(&dir.join("sim")),
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    assert!(!stderr(&out).contains("WARN"), "{}", stderr(&out));
}

#[test]
fn licenses_and_options_are_checked_before_anything_is_written() {
    let (dir, content, download) = folders("checks");
    let file = arg(&download);
    // A new asset needs its license, and nothing is copied into raw/ without it.
    let error = failure(
        1,
        &args(&import_line(
            file,
            &content,
            &dir,
            &["--profile", "prop", "--no-blender", "--license", "CC0-1.0"],
        )),
    );
    assert_eq!(error["kind"], "usage");
    let message = error["message"].as_str().expect("message");
    assert!(message.contains("--author, --source"), "{message}");
    assert!(!content.join("raw").exists(), "nothing staged");

    for (options, expected) in [
        (vec!["--no-blender"], "a model import needs --profile"),
        (vec!["--profile", "props"], "unknown profile `props`"),
        (vec!["--profile", "prop", "--height=-2"], "not a height"),
    ] {
        let mut options = options;
        options.extend(LICENSE);
        let error = failure(1, &args(&import_line(file, &content, &dir, &options)));
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|m| m.contains(expected)),
            "{options:?}: {error}"
        );
    }
    // Outputs and license values the pipeline would refuse are `usage` errors that name the
    // option, found before the copy into raw/ (ADR-0131).
    let set = dir.join("downloads").join("rock");
    procedural::material_set(&set, 16);
    let albedo = set.join("rock_Color.png");
    let sky = dir.join("downloads").join("sky.hdr");
    fs::write(&sky, procedural::hdri(16)).expect("write");
    let model: &[&str] = &["--profile", "prop", "--no-blender"];
    let line = |parts: &[&[&'static str]]| parts.concat();
    let refused: [(&Path, Vec<&str>, &str); 6] = [
        (
            &download,
            line(&[model, &["--output", "processed/props/crate.ktx2"], &LICENSE]),
            "--output `processed/props/crate.ktx2`: the output of a model is a whole `name.glb` \
             file under `processed/`",
        ),
        (
            &download,
            line(&[model, &["--output", "raw/props/big.glb"], &LICENSE]),
            "--output `raw/props/big.glb`: the output of a model",
        ),
        (
            &albedo,
            line(&[&["--output", "raw/materials/granite"], &LICENSE]),
            "--output `raw/materials/granite`: the output of a material is the prefix of its \
             textures under `processed/`",
        ),
        (
            &sky,
            line(&[&["--output", "processed/hdri/sky.hdr"], &LICENSE]),
            "--output `processed/hdri/sky.hdr`: the output of an HDRI is a whole `name.ktx2` \
             file under `processed/`",
        ),
        (
            &download,
            line(&[
                model,
                &[
                    "--license",
                    "",
                    "--author",
                    "Ferro tests",
                    "--source",
                    "generated",
                ],
            ]),
            "--license: license field is empty (expected an SPDX identifier such as `CC0-1.0`, \
             or the license name; found an empty string)",
        ),
        (
            &download,
            line(&[
                model,
                &[
                    "--license",
                    "CC0-1.0",
                    "--author",
                    " ",
                    "--source",
                    "generated",
                ],
                &["--url", "ftp://example.org/crate"],
            ]),
            "--author: license field is empty (expected the author or rights holder; found an \
             empty string); --url: license URL is not a web address (expected an http(s) URL; \
             found `ftp://example.org/crate`)",
        ),
    ];
    for (source, options, expected) in refused {
        let error = failure(
            1,
            &args(&import_line(arg(source), &content, &dir, &options)),
        );
        assert_eq!(error["kind"], "usage", "{options:?}: {error}");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|m| m.contains(expected)),
            "{options:?}: {error}"
        );
        assert!(!content.join("raw").exists(), "{options:?}: nothing staged");
    }
    let mut options = vec!["--profile", "prop", "--stylize"];
    options.extend(LICENSE);
    let error = failure(1, &args(&import_line(arg(&sky), &content, &dir, &options)));
    assert_eq!(
        error["message"],
        "--profile, --stylize do not apply to hdri imports (`".to_owned() + arg(&sky) + "`)"
    );
    let model = dir.join("downloads").join("crate.fbx");
    fs::write(&model, b"fbx").expect("write");
    let error = failure(
        1,
        &args(&import_line(arg(&model), &content, &dir, &LICENSE)),
    );
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("cannot import")),
        "{error}"
    );
    let error = failure(
        1,
        &args(&import_line(
            "raw/props/crat.glb",
            &content,
            &dir,
            &["--profile", "prop"],
        )),
    );
    assert_eq!(error["kind"], "not_found");
    // A content file outside raw/ is not copied: the pipeline asks to move it.
    write(&content, "models/crate.glb", procedural::prop_glb(4, 8, 4));
    let mut options = vec!["--profile", "prop", "--no-blender"];
    options.extend(LICENSE);
    let error = failure(
        1,
        &args(&import_line("models/crate.glb", &content, &dir, &options)),
    );
    assert_eq!(error["kind"], "validation");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("under `raw/`")),
        "{error}"
    );
    assert!(!content.join("raw").exists());
}

fn args(line: &[String]) -> Vec<&str> {
    line.iter().map(String::as_str).collect()
}

#[test]
fn a_failed_import_keeps_its_source_in_raw() {
    let dir = temp_dir("ferro_import", "flat");
    let content = dir.join("content");
    fs::create_dir_all(&content).expect("content folder");
    let download = dir.join("downloads").join("poster.glb");
    fs::create_dir_all(download.parent().expect("parent")).expect("downloads");
    fs::write(&download, procedural::poster_glb()).expect("write the model");
    let mut options = vec!["--profile", "prop", "--no-blender", "--no-preview"];
    options.extend(LICENSE);

    // A flat poster has no volume for the convex hull of a prop: the import fails after the
    // copy into raw/, which stays (a raw source is never deleted); the second attempt reuses it.
    for attempt in 0..2 {
        let error = failure(
            1,
            &args(&import_line(arg(&download), &content, &dir, &options)),
        );
        assert_eq!(error["kind"], "validation", "attempt {attempt}: {error}");
        let lines = common::diagnostic_lines(&error["diagnostics"]);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("raw/props/poster.glb")
                    && line.contains("the mesh is flat")
                    && line.contains("profiles.prop.collision")),
            "attempt {attempt}: {lines:?}"
        );
        assert_eq!(
            fs::read(content.join("raw/props/poster.glb")).expect("staged"),
            procedural::poster_glb(),
            "attempt {attempt}"
        );
        assert!(!content.join("processed").exists(), "nothing imported");
    }

    // With a trimesh collision for props, the staged source imports from raw/ directly.
    write(
        &content,
        "import.ron",
        "ImportConfig(profiles: (prop: (collision: tri_mesh)))\n",
    );
    let data = imported(&import_line(
        "raw/props/poster.glb",
        &content,
        &dir,
        &options,
    ));
    assert_eq!(data["collision"]["kind"], "tri_mesh", "{data}");
    assert!(strings(&data["staged"]).is_empty(), "{data}");
    assert_eq!(
        success("validate", &["--content", arg(&content)])["errors"],
        0
    );
}

#[test]
fn an_import_over_budget_writes_its_files_and_fails() {
    let (dir, content, download) = folders("over_budget");
    // Without decimation (`bake: false`) the model keeps its 1104 triangles (1152 less the
    // degenerate ones of the poles, which the cleanup drops).
    write(
        &content,
        "import.ron",
        "ImportConfig(profiles: (prop: (bake: false, triangles: (min: 10, max: 1000))))\n",
    );
    fs::write(&download, procedural::prop_glb(24, 24, 16)).expect("write");
    let mut options = vec!["--profile", "prop", "--no-blender", "--no-preview"];
    options.extend(LICENSE);
    let mut line = import_line(arg(&download), &content, &dir, &options);
    line.push("--json".to_owned());
    let out = run(&line);
    assert_eq!(code(&out), Some(1), "{}", stderr(&out));
    let doc = json_stdout(&out);
    assert_eq!(doc["error"]["kind"], "validation");
    assert_eq!(doc["data"]["within_budget"], false);
    let diagnostic = &doc["error"]["diagnostics"][0];
    assert_eq!(diagnostic["file"], "processed/props/crate.glb");
    assert_eq!(diagnostic["found"], "1104");
    assert_eq!(diagnostic["expected"], "<= 1000");
    assert!(
        content.join("processed/props/crate.glb").is_file(),
        "written"
    );

    // ferro validate reports it too, in the manifest, with the numbers.
    let error = failure(1, &["validate", "--content", arg(&content)]);
    let lines = common::diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines.iter().any(|line| line.starts_with("processed/props/crate.glb.meta.ron:")
            && line.contains("error: `processed/props/crate.glb` is over the budget of profile `prop`: 1104 triangles in LOD0, at most 1000")),
        "{lines:?}"
    );
    // Human output: the report on stdout, the failure on stderr.
    let out = run(&import_line(arg(&download), &content, &dir, &options));
    assert_eq!(code(&out), Some(1));
    assert!(
        stdout(&out).contains("budget of profile prop: OVER BUDGET"),
        "{}",
        stdout(&out)
    );
    assert!(
        stderr(&out).contains(
            "error: `processed/props/crate.glb` was imported over the budget of profile `prop`"
        ),
        "{}",
        stderr(&out)
    );
}

#[test]
fn tileable_materials_and_hdris_are_imported() {
    let dir = temp_dir("ferro_import", "material");
    let content = dir.join("content");
    fs::create_dir_all(&content).expect("content");
    let set = dir.join("downloads").join("rock");
    procedural::material_set(&set, 32);
    let mut options = vec![
        "--stylize",
        "--url",
        "https://ambientcg.com/view?id=Rock030",
    ];
    options.extend([
        "--license",
        "CC0-1.0",
        "--author",
        "ambientCG",
        "--source",
        "ambientCG",
    ]);
    let data = imported(&import_line(
        arg(&set.join("rock_Color.png")),
        &content,
        &dir,
        &options,
    ));
    assert_eq!(data["kind"], "material");
    assert_eq!(
        strings(&data["staged"]),
        [
            "raw/materials/rock_Color.png",
            "raw/materials/rock_NormalGL.png",
            "raw/materials/rock_Roughness.png"
        ],
        "the whole set is copied"
    );
    let textures: Vec<&str> = data["textures"]
        .as_array()
        .expect("textures")
        .iter()
        .map(|t| t["path"].as_str().expect("path"))
        .collect();
    assert_eq!(
        textures,
        [
            "processed/materials/rock_albedo.ktx2",
            "processed/materials/rock_normal.ktx2",
            "processed/materials/rock_orm.ktx2"
        ]
    );
    assert_eq!(
        data["manifest"],
        "processed/materials/rock_albedo.ktx2.meta.ron"
    );

    let sky = dir.join("downloads").join("sky.hdr");
    fs::write(&sky, procedural::hdri(32)).expect("write");
    let options = [
        "--license",
        "CC0-1.0",
        "--author",
        "Poly Haven",
        "--source",
        "Poly Haven",
    ];
    let data = imported(&import_line(arg(&sky), &content, &dir, &options));
    assert_eq!(data["kind"], "hdri");
    assert_eq!(strings(&data["staged"]), ["raw/hdri/sky.hdr"]);
    assert_eq!(data["outputs"][0]["path"], "processed/hdri/sky.ktx2");
    assert_eq!(data["textures"][0]["role"], "environment");

    // Both validate, and the credits group them by license.
    assert_eq!(
        success("validate", &["--content", arg(&content)])["errors"],
        0
    );
    let out = ferro(&["assets", "licenses", "--content", arg(&content)]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.starts_with("asset "), "{text}");
    assert!(text.contains("raw/hdri/sky.hdr"), "{text}");
    assert!(
        text.contains("credits:\n  CC0-1.0\n    raw/hdri/sky.hdr: Poly Haven (Poly Haven)\n    raw/materials/rock_Color.png: ambientCG (ambientCG), https://ambientcg.com/view?id=Rock030"),
        "{text}"
    );
    let summary = format!("2 imported assets under 1 license in {}", arg(&content));
    assert!(text.trim_end().ends_with(&summary), "{text}");
}

#[test]
fn a_material_set_is_imported_by_its_bare_name_inside_its_folder() {
    let dir = temp_dir("ferro_import", "bare_name");
    let content = dir.join("content");
    fs::create_dir_all(&content).expect("content");
    let set = dir.join("downloads").join("rock");
    procedural::material_set(&set, 16);
    // `cd downloads/rock && ferro import rock_Color.png --output processed/materials/granite`.
    let out = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .current_dir(&set)
        .args([
            "import",
            "rock_Color.png",
            "--output",
            "processed/materials/granite",
        ])
        .args(LICENSE)
        .args([
            "--content",
            arg(&content),
            "--out",
            arg(&dir.join("out")),
            "--json",
        ])
        .output()
        .expect("the ferro binary should start");
    assert_eq!(code(&out), Some(0), "{}", stdout(&out));
    let data = json_stdout(&out)["data"].clone();
    assert_eq!(
        strings(&data["staged"]),
        [
            "raw/materials/rock_Color.png",
            "raw/materials/rock_NormalGL.png",
            "raw/materials/rock_Roughness.png"
        ],
        "the whole set, found next to the albedo"
    );
    // `--output` is the prefix of the textures.
    let textures: Vec<&str> = data["textures"]
        .as_array()
        .expect("textures")
        .iter()
        .map(|t| t["path"].as_str().expect("path"))
        .collect();
    assert_eq!(
        textures,
        [
            "processed/materials/granite_albedo.ktx2",
            "processed/materials/granite_normal.ktx2",
            "processed/materials/granite_orm.ktx2"
        ]
    );
    assert_eq!(
        data["manifest"],
        "processed/materials/granite_albedo.ktx2.meta.ron"
    );
}

#[test]
fn a_model_follows_its_output_height_and_stylize_options() {
    let (dir, content, download) = folders("model_options");
    fs::write(&download, procedural::prop_glb(8, 16, 16)).expect("write");
    let mut options = vec![
        "--profile",
        "prop",
        "--no-blender",
        "--no-preview",
        "--height",
        "2.5",
        "--stylize",
        "--output",
        "processed/props/big_crate.glb",
    ];
    options.extend(LICENSE);
    let data = imported(&import_line(arg(&download), &content, &dir, &options));
    let outputs: Vec<&str> = data["outputs"]
        .as_array()
        .expect("outputs")
        .iter()
        .map(|o| o["path"].as_str().expect("path"))
        .collect();
    assert_eq!(
        outputs,
        [
            "processed/props/big_crate.glb",
            "processed/props/big_crate_albedo.ktx2",
            "processed/props/big_crate_normal.ktx2",
            "processed/props/big_crate_orm.ktx2",
            "processed/props/big_crate.collision.ron"
        ]
    );
    assert_eq!(data["manifest"], "processed/props/big_crate.glb.meta.ron");
    assert!(
        data["work"]
            .as_str()
            .is_some_and(|work| Path::new(work).ends_with(Path::new("import").join("big_crate"))),
        "{data}"
    );
    // LOD0 is 2.5 m tall (the 1 m source scaled up), its pivot at the center of its base.
    let model = ferro_assets::load_gltf_file(&content.join("processed/props/big_crate.glb"))
        .expect("the processed model");
    let (min, max) = model.meshes[0].bounds().expect("bounds");
    assert!(min[1].abs() < 1e-5, "{min:?}");
    assert!((max[1] - 2.5).abs() < 1e-3, "{max:?}");
    assert!(
        (min[0] + max[0]).abs() < 1e-3 && (min[2] + max[2]).abs() < 1e-3,
        "{min:?} {max:?}"
    );
    // The manifest records the settings, so a re-import repeats them.
    let manifest = AssetMeta::load(
        &ContentRoot::new(&content),
        &asset("processed/props/big_crate.glb.meta.ron"),
    )
    .expect("the manifest");
    assert_eq!(
        manifest.settings,
        ImportSettings {
            profile: Some(ImportProfile::Prop),
            height: Some(2.5),
            stylize: true,
        }
    );
    assert_eq!(manifest.source, asset("raw/props/crate.glb"));
}

#[test]
fn a_gltf_from_outside_is_copied_into_raw_with_its_buffer() {
    let dir = temp_dir("ferro_import", "gltf");
    let content = dir.join("content");
    fs::create_dir_all(&content).expect("content");
    let downloads = dir.join("downloads");
    fs::create_dir_all(&downloads).expect("downloads");
    let (gltf, bin) = procedural::gltf_with_buffer(&procedural::prop_glb(8, 16, 16), "crate.bin");
    fs::write(downloads.join("crate.gltf"), gltf).expect("write");
    fs::write(downloads.join("crate.bin"), bin).expect("write");
    let mut options = vec!["--profile", "prop", "--no-blender", "--no-preview"];
    options.extend(LICENSE);
    let data = imported(&import_line(
        arg(&downloads.join("crate.gltf")),
        &content,
        &dir,
        &options,
    ));
    assert_eq!(
        strings(&data["staged"]),
        ["raw/props/crate.gltf", "raw/props/crate.bin"]
    );
    assert_eq!(data["source"], "raw/props/crate.gltf");
    assert_eq!(data["outputs"][0]["path"], "processed/props/crate.glb");
    // The buffer is an input of the import: changing it asks for another one.
    let manifest = AssetMeta::load(
        &ContentRoot::new(&content),
        &asset("processed/props/crate.glb.meta.ron"),
    )
    .expect("the manifest");
    let inputs: Vec<String> = manifest
        .inputs
        .iter()
        .map(|input| input.path.to_string())
        .collect();
    assert_eq!(inputs, ["raw/props/crate.bin"]);
    assert_eq!(
        success("validate", &["--content", arg(&content)])["errors"],
        0
    );
}

#[test]
fn a_broken_manifest_is_named_when_the_license_needs_it() {
    let (dir, content, download) = folders("broken_manifest");
    fs::write(&download, procedural::prop_glb(8, 16, 16)).expect("write");
    let mut options = vec!["--profile", "prop", "--no-blender", "--no-preview"];
    options.extend(LICENSE);
    imported(&import_line(arg(&download), &content, &dir, &options));
    let manifest = content.join("processed/props/crate.glb.meta.ron");
    let text = fs::read_to_string(&manifest).expect("manifest");
    fs::write(&manifest, text.replacen("source_hash:", "source_hsh:", 1)).expect("write");

    // The license is recorded, but in a manifest that does not parse: that is the reason given.
    let reimport = ["--profile", "prop", "--no-blender", "--no-preview"];
    let error = failure(
        1,
        &args(&import_line(
            "raw/props/crate.glb",
            &content,
            &dir,
            &reimport,
        )),
    );
    assert_eq!(error["kind"], "validation", "{error}");
    assert_eq!(
        error["message"],
        "the manifest `processed/props/crate.glb.meta.ron` cannot be read, so the license of \
         `raw/props/crate.glb` is unknown: fix the manifest, or give --license, --author, --source"
    );
    let lines = common::diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines[0].starts_with("processed/props/crate.glb.meta.ron:")
            && lines[0].contains("source_hash"),
        "{lines:?}"
    );
    // With the license given again, the import rewrites the manifest.
    let mut options = reimport.to_vec();
    options.extend(LICENSE);
    imported(&import_line(
        "raw/props/crate.glb",
        &content,
        &dir,
        &options,
    ));
    assert_eq!(
        success("validate", &["--content", arg(&content)])["errors"],
        0
    );
}

#[test]
fn a_prop_goes_through_blender_when_it_is_installed() {
    let blender = match ferro_assets::pipeline::Blender::locate() {
        Ok(blender) => blender,
        Err(error) => {
            eprintln!("skipped a_prop_goes_through_blender_when_it_is_installed: {error}");
            return;
        }
    };
    let (dir, content, download) = folders("blender");
    fs::write(&download, procedural::prop_glb(48, 96, 64)).expect("write");
    // A small budget and few samples keep the bake short.
    write(
        &content,
        "import.ron",
        "ImportConfig(\n    profiles: (prop: (triangles: (min: 100, max: 2000))),\n    bake: (normal_samples: 4, ao_samples: 16),\n)\n",
    );
    let mut options = vec!["--profile", "prop", "--threads", "4"];
    options.extend(LICENSE);
    let data = imported(&import_line(arg(&download), &content, &dir, &options));
    assert_eq!(data["tools"][0], blender.version());
    assert_eq!(data["within_budget"], true, "{data}");
    let lod0 = data["lods"][0]["triangles"].as_u64().expect("count");
    assert!(
        lod0 <= 2000 && lod0 > 1500,
        "decimated to the budget: {lod0}"
    );
    let inputs =
        fs::read_to_string(content.join("processed/props/crate.glb.meta.ron")).expect("manifest");
    assert!(
        inputs.contains("path: \"import.ron\""),
        "the configuration is an input: {inputs}"
    );
    assert_eq!(
        success("validate", &["--content", arg(&content)])["errors"],
        0
    );
}
