//! The asset database (ADR-0030): resolution in the content folder, caching by path,
//! selection syntax, texture color spaces and dependency-aware invalidation.

mod common;

use std::sync::Arc;

use common::{pattern, png, sample_model, split_glb};
use ferro_assets::{
    AssetDb, AssetError, ColorSpace, ContentRoot, HdrFormat, LinearImage, Mips, Rgba8Image,
    SelectError, TextureFormat, write_content, write_glb, write_ktx2,
};
use ferro_core::{AssetPath, ContentError};
use image::ImageEncoder as _;
use serde_json::json;

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

/// A content folder with a GLB, a `.gltf` with external buffer and image, textures in every
/// supported format.
fn content() -> (tempfile::TempDir, AssetDb) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path());
    let glb = write_glb(&sample_model()).expect("write glb");
    write_content(&root, &asset("models/bot.glb"), &glb).expect("write");

    let (mut json, bin) = split_glb(&glb);
    json["buffers"][0]["uri"] = json!("crate.bin");
    json["images"][0] = json!({"uri": "../textures/albedo.png", "name": "albedo"});
    write_content(
        &root,
        &asset("models/crate.gltf"),
        &serde_json::to_vec(&json).expect("json"),
    )
    .expect("write");
    write_content(&root, &asset("models/crate.bin"), &bin).expect("write");
    write_content(
        &root,
        &asset("textures/albedo.png"),
        &png(&sample_model().images[0].image),
    )
    .expect("write");

    let checker = pattern(16, 8);
    write_content(&root, &asset("textures/checker.png"), &png(&checker)).expect("write");
    let ktx2 = write_ktx2(&checker.to_texture(ColorSpace::Srgb, Mips::Full)).expect("ktx2");
    write_content(&root, &asset("textures/checker.ktx2"), &ktx2).expect("write");

    let mut hdr = Vec::new();
    image::codecs::hdr::HdrEncoder::new(&mut hdr)
        .encode(&[image::Rgb([4.0f32, 2.0, 1.0]); 8], 4, 2)
        .expect("hdr");
    write_content(&root, &asset("hdri/sky.hdr"), &hdr).expect("write");

    let mut exr = std::io::Cursor::new(Vec::new());
    let rgba: Vec<u8> = [0.5f32, 1.0, 2.0, 1.0]
        .repeat(4)
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    image::codecs::openexr::OpenExrEncoder::new(&mut exr)
        .write_image(&rgba, 2, 2, image::ExtendedColorType::Rgba32F)
        .expect("exr");
    write_content(&root, &asset("hdri/sky.exr"), exr.get_ref()).expect("write");
    (dir, AssetDb::new(root))
}

#[test]
fn meshes_are_selected_by_index_or_name_and_cached() {
    let (_dir, mut db) = content();
    let body = db.mesh(&asset("models/bot.glb#mesh0")).expect("mesh0");
    assert_eq!(body.mesh().name.as_deref(), Some("Body"));
    assert_eq!(body.mesh().primitives.len(), 2);
    let visor = db.mesh(&asset("models/bot.glb#Visor")).expect("by name");
    assert_eq!(visor.index(), 1);
    assert!(Arc::ptr_eq(body.model(), visor.model()), "one cached model");
    let model = db.model(&asset("models/bot.glb")).expect("model");
    assert!(Arc::ptr_eq(&model, body.model()));
    assert_eq!(db.cached(), [asset("models/bot.glb")]);

    let error = db.mesh(&asset("models/bot.glb")).expect_err("two meshes");
    assert!(matches!(
        error,
        AssetError::Select {
            error: SelectError::NeedsLabel { count: 2, .. },
            ..
        }
    ));
    assert!(error.to_string().contains("`#mesh1` (`Visor`)"), "{error}");
    assert!(matches!(
        db.model(&asset("models/bot.glb#mesh0")),
        Err(AssetError::UnexpectedLabel { .. })
    ));
    assert!(matches!(
        db.mesh(&asset("models/bot.obj#mesh0")),
        Err(AssetError::UnsupportedType { .. })
    ));
}

#[test]
fn gltf_with_external_files_resolves_inside_the_content_folder() {
    let (_dir, mut db) = content();
    let crate_model = db.model(&asset("models/crate.gltf")).expect("load");
    assert_eq!(crate_model.as_ref(), &sample_model());

    let root = db.root().clone();
    let mut json: serde_json::Value =
        serde_json::from_slice(&root.read(&asset("models/crate.gltf")).expect("read"))
            .expect("json");
    json["images"][0]["uri"] = json!("../../outside.png");
    write_content(
        &root,
        &asset("models/escape.gltf"),
        &serde_json::to_vec(&json).expect("json"),
    )
    .expect("write");
    let error = db.model(&asset("models/escape.gltf")).expect_err("escapes");
    assert!(
        error.to_string().contains("outside the content folder"),
        "{error}"
    );
}

#[test]
fn invalidation_drops_dependents_and_reloads_new_content() {
    let (_dir, mut db) = content();
    let before = db.model(&asset("models/crate.gltf")).expect("load");
    db.model(&asset("models/bot.glb")).expect("load");
    let albedo = asset("textures/albedo.png");
    db.texture(&albedo, ColorSpace::Srgb).expect("srgb");
    db.texture(&albedo, ColorSpace::Linear).expect("linear");

    // The PNG is both a texture and an external image of crate.gltf.
    let dropped = db.invalidate(&albedo);
    assert_eq!(dropped, [asset("models/crate.gltf"), albedo.clone()]);
    assert_eq!(db.cached(), [asset("models/bot.glb")]);
    assert!(db.invalidate(&asset("textures/unknown.png")).is_empty());

    let red = Rgba8Image::filled(8, 4, [255, 0, 0, 255]).expect("valid");
    write_content(db.root(), &albedo, &png(&red)).expect("rewrite");
    let after = db.model(&asset("models/crate.gltf")).expect("reload");
    assert_ne!(after.images[0], before.images[0]);
    assert_eq!(after.images[0].image, red);
    assert_eq!(
        before.images[0].image,
        sample_model().images[0].image,
        "old Arc stays valid"
    );

    db.clear();
    assert!(db.cached().is_empty());
}

#[test]
fn textures_load_in_the_requested_color_space() {
    let (_dir, mut db) = content();
    let checker = asset("textures/checker.png");
    let srgb = db.texture(&checker, ColorSpace::Srgb).expect("srgb");
    let linear = db.texture(&checker, ColorSpace::Linear).expect("linear");
    assert_eq!(srgb.format, TextureFormat::Rgba8UnormSrgb);
    assert_eq!(linear.format, TextureFormat::Rgba8Unorm);
    assert_eq!(srgb.mips[0], linear.mips[0], "level 0 is the file's bytes");
    assert_ne!(
        srgb.mips[1], linear.mips[1],
        "mips are filtered in linear light"
    );
    assert_eq!(srgb.mips.len(), 5);
    assert!(Arc::ptr_eq(
        &srgb,
        &db.texture(&checker, ColorSpace::Srgb).expect("cached")
    ));

    let ktx2 = db
        .texture(&asset("textures/checker.ktx2"), ColorSpace::Linear)
        .expect("ktx2");
    assert_eq!(
        *ktx2, *srgb,
        "KTX2 keeps its stored format whatever the request"
    );

    let hdr = db
        .texture(&asset("hdri/sky.hdr"), ColorSpace::Srgb)
        .expect("hdr");
    assert_eq!(hdr.format, TextureFormat::Rgba16Float);
    assert_eq!((hdr.width, hdr.height, hdr.mips.len()), (4, 2, 3));
    assert_eq!(hdr.validate(), Ok(()));
    let first = half_value(&hdr.mips[0], 0);
    assert_eq!(first, 4.0);

    let exr = db
        .texture(&asset("hdri/sky.exr"), ColorSpace::Srgb)
        .expect("exr");
    assert_eq!(exr.format, TextureFormat::Rgba16Float);
    assert_eq!(half_value(&exr.mips[1], 2), 2.0, "1x1 mip of a flat image");
}

fn half_value(bytes: &[u8], index: usize) -> f32 {
    half::f16::from_le_bytes([bytes[2 * index], bytes[2 * index + 1]]).to_f32()
}

#[test]
fn texture_errors_are_actionable() {
    let (_dir, mut db) = content();
    let error = db
        .texture(&asset("textures/checker.tga"), ColorSpace::Srgb)
        .expect_err("tga");
    assert!(error.to_string().contains("`ktx2`, `png`"), "{error}");
    assert!(matches!(
        db.texture(&asset("textures/checker.png#mip1"), ColorSpace::Srgb),
        Err(AssetError::UnexpectedLabel { .. })
    ));
    let error = db
        .texture(&asset("textures/missing.png"), ColorSpace::Srgb)
        .expect_err("missing");
    let diagnostic = error.to_diagnostic();
    assert_eq!(diagnostic.file.as_deref(), Some("textures/missing.png"));
    let typo = db
        .texture(&asset("textures/chekcer.png"), ColorSpace::Srgb)
        .expect_err("typo");
    assert_eq!(
        typo.to_string(),
        "`textures/chekcer.png` does not exist in the content folder; did you mean \
         `textures/checker.png`?",
        "relative to the content folder, with the close name"
    );

    write_content(
        db.root(),
        &asset("textures/broken.ktx2"),
        b"definitely not ktx2",
    )
    .expect("write");
    assert!(matches!(
        db.texture(&asset("textures/broken.ktx2"), ColorSpace::Srgb),
        Err(AssetError::Ktx2 { .. })
    ));
    write_content(db.root(), &asset("textures/broken.png"), b"nope").expect("write");
    assert!(matches!(
        db.texture(&asset("textures/broken.png"), ColorSpace::Srgb),
        Err(AssetError::Image { .. })
    ));
    // The same error on Windows and Linux (ADR-0093): the folders are read, not asked to the
    // file system.
    let case = db.texture(&asset("Textures/Checker.png"), ColorSpace::Srgb);
    assert!(
        matches!(
            &case,
            Err(AssetError::Content(ContentError::WrongCase { actual, .. }))
                if actual == "textures/checker.png"
        ),
        "{case:?}"
    );
}

#[test]
fn float_images_can_be_built_in_full_precision() {
    let image = LinearImage::new(2, 2, vec![[0.1, 0.2, 0.3, 1.0]; 4]).expect("valid");
    let texture = image.to_texture(HdrFormat::Rgba32Float, Mips::Full);
    assert_eq!(texture.format, TextureFormat::Rgba32Float);
    let ktx2 = write_ktx2(&texture).expect("ktx2");
    assert_eq!(ferro_assets::read_ktx2(&ktx2).expect("read"), texture);
}
