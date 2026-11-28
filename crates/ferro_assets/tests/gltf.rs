//! glTF/GLB loading and writing (ADR-0030): round trips, generated attributes, external and
//! embedded resources, primitive modes and actionable errors. All inputs are built here.

mod common;

use common::{base64, edit_glb, join_glb, no_external, png, quad, sample_model, split_glb};
use ferro_assets::{
    ColorSpace, GltfError, Mips, Model, TextureFormat, TextureSlot, load_gltf, load_gltf_file,
    write_glb,
};
use ferro_core::math::{Mat4, Quat, Vec3};
use serde_json::{Value, json};

fn load(glb: &[u8]) -> Result<Model, GltfError> {
    load_gltf(glb, &mut no_external)
}

fn single_quad_glb() -> Vec<u8> {
    let mut model = sample_model();
    model.meshes.truncate(1);
    model.meshes[0].primitives.truncate(1);
    let mut data = quad(0.0);
    data.generate_tangents().expect("tangents");
    model.meshes[0].primitives[0].data = data;
    model.meshes[0].primitives[0].material = None;
    model.materials.clear();
    model.images.clear();
    model.nodes = vec![ferro_assets::Node {
        mesh: Some(0),
        ..ferro_assets::Node::default()
    }];
    model.scene = vec![0];
    write_glb(&model).expect("write")
}

#[test]
fn written_models_load_back_identically() {
    let model = sample_model();
    let glb = write_glb(&model).expect("write");
    assert_eq!(&glb[..4], b"glTF");
    assert_eq!(
        write_glb(&model).expect("write again"),
        glb,
        "deterministic"
    );
    let loaded = load(&glb).expect("load");
    assert_eq!(loaded, model);
}

#[test]
fn instances_carry_world_transforms() {
    let model = load(&write_glb(&sample_model()).expect("write")).expect("load");
    let instances = model.instances();
    assert_eq!(instances.len(), 2);
    assert_eq!((instances[0].node, instances[0].mesh), (1, 0));
    let expected = Mat4::from_translation(Vec3::Y) * Mat4::from_quat(Quat::from_rotation_y(0.5));
    assert!(instances[0].world.abs_diff_eq(expected, 1e-6));
    assert_eq!(
        instances[1].world,
        Mat4::from_translation(Vec3::Y) * Mat4::from_scale(Vec3::splat(2.0))
    );
    // Mesh data stays in mesh space: node transforms are exposed, not applied.
    assert_eq!(
        model.meshes[0].primitives[0].data.positions[0],
        [0.0, 1.0, 0.0]
    );
}

#[test]
fn materials_and_images_are_plain_data() {
    let model = load(&write_glb(&sample_model()).expect("write")).expect("load");
    let paint = &model.materials[0];
    assert_eq!(paint.name.as_deref(), Some("Paint"));
    assert_eq!(paint.normal_scale, 0.5);
    assert_eq!(paint.emissive_strength, 2.0);
    let albedo = paint.texture(TextureSlot::BaseColor).expect("albedo");
    let image = &model.images[albedo.image];
    assert_eq!(image.name.as_deref(), Some("albedo"));
    let texture = image
        .image
        .to_texture(TextureSlot::BaseColor.color_space(), Mips::Full);
    assert_eq!(texture.format, TextureFormat::Rgba8UnormSrgb);
    assert_eq!(texture.mips.len(), 4);
    let normal = &model.images[paint.texture(TextureSlot::Normal).expect("normal").image];
    let texture = normal.image.to_texture(ColorSpace::Linear, Mips::None);
    assert_eq!(texture.format, TextureFormat::Rgba8Unorm);
    assert!(model.materials[1].unlit && model.materials[1].double_sided);
}

#[test]
fn missing_normals_and_tangents_are_generated() {
    let glb = single_quad_glb();
    let without = |names: &[&str]| {
        edit_glb(&glb, |json| {
            let attributes = json["meshes"][0]["primitives"][0]["attributes"]
                .as_object_mut()
                .expect("attributes");
            for name in names {
                attributes.remove(*name);
            }
        })
    };
    // No tangents in the file: MikkTSpace, +X with the bitangent up the image, no split.
    let model = load(&without(&["TANGENT"])).expect("load");
    let data = &model.meshes[0].primitives[0].data;
    assert_eq!(data.tangents, vec![[1.0, 0.0, 0.0, 1.0]; 4]);
    assert_eq!(data.indices, [0, 1, 2, 0, 2, 3]);

    // No normals: smooth normals, and the file's tangents are ignored (glTF rule).
    let model = load(&without(&["NORMAL"])).expect("load");
    let data = &model.meshes[0].primitives[0].data;
    assert_eq!(
        data.normals,
        vec![[0.0, 0.0, 1.0]; 4],
        "smooth normals from the winding"
    );
    assert_eq!(data.tangents.len(), 4);

    let without_uvs = without(&["TEXCOORD_0", "TANGENT"]);
    let model = load(&without_uvs).expect("load");
    let data = &model.meshes[0].primitives[0].data;
    assert_eq!(data.uvs, vec![[0.0, 0.0]; 4]);
    for tangent in &data.tangents {
        let dot = tangent[2]; // Normal is +Z: the tangent must lie in the XY plane.
        assert!(dot.abs() < 1e-6, "{tangent:?}");
    }
    assert_eq!(data.validate(), Ok(()));
}

#[test]
fn strips_and_fans_become_triangle_lists() {
    let glb = single_quad_glb();
    let strip = edit_glb(&glb, |json| {
        json["meshes"][0]["primitives"][0]["mode"] = json!(5)
    });
    let model = load(&strip).expect("strip");
    // Indices 0 1 2 0 2 3 read as a strip: odd triangles swap their last two vertices.
    assert_eq!(
        model.meshes[0].primitives[0].data.indices,
        [0, 1, 2, 1, 0, 2, 2, 0, 2, 0, 3, 2]
    );
    let fan = edit_glb(&glb, |json| {
        json["meshes"][0]["primitives"][0]["mode"] = json!(6)
    });
    let model = load(&fan).expect("fan");
    assert_eq!(
        model.meshes[0].primitives[0].data.indices,
        [1, 2, 0, 2, 0, 0, 0, 2, 0, 2, 3, 0]
    );
    let points = edit_glb(&glb, |json| {
        json["meshes"][0]["primitives"][0]["mode"] = json!(0)
    });
    let error = load(&points).expect_err("points");
    assert!(
        matches!(&error, GltfError::Primitive { mesh: 0, primitive: 0, reason } if reason.contains("Points")),
        "{error}"
    );
}

#[test]
fn small_index_types_normalized_uvs_and_sparse_positions_load() {
    // A triangle whose positions are all-zero except for sparse substitutions, with u8
    // indices and normalized u8 texture coordinates.
    let mut bin = Vec::new();
    bin.extend([0u8, 1, 2, 0]); // indices (padded)
    bin.extend([0u8, 0, 255, 0, 0, 255]); // uvs
    bin.extend([0u8, 0]); // padding
    let sparse_indices_offset = bin.len();
    bin.extend([1u8, 2, 0, 0]);
    let sparse_values_offset = bin.len();
    for v in [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend(v.to_le_bytes());
    }
    let document = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 3},
            {"buffer": 0, "byteOffset": 4, "byteLength": 6},
            {"buffer": 0, "byteOffset": sparse_indices_offset, "byteLength": 2},
            {"buffer": 0, "byteOffset": sparse_values_offset, "byteLength": 24}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5121, "count": 3, "type": "SCALAR"},
            {"bufferView": 1, "componentType": 5121, "normalized": true, "count": 3, "type": "VEC2"},
            {"componentType": 5126, "count": 3, "type": "VEC3",
             "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0],
             "sparse": {"count": 2,
                        "indices": {"bufferView": 2, "componentType": 5121},
                        "values": {"bufferView": 3}}}
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 2, "TEXCOORD_0": 1}, "indices": 0}]}]
    });
    let model = load(&join_glb(&document, &bin)).expect("load");
    let data = &model.meshes[0].primitives[0].data;
    assert_eq!(
        data.positions,
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
    );
    assert_eq!(data.uvs, [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
    assert_eq!(data.indices, [0, 1, 2]);
    assert_eq!(data.normals, vec![[0.0, 0.0, 1.0]; 3]);
    assert_eq!(model.scene, Vec::<usize>::new(), "no nodes, no scene");
}

#[test]
fn external_and_data_uri_resources_load() {
    let glb = write_glb(&sample_model()).expect("write");
    let (mut json, bin) = split_glb(&glb);
    // Buffer in an external file whose name needs percent-encoding; image 0 as an external
    // PNG in a sub-folder; image 1 as a data URI.
    json["buffers"][0]["uri"] = json!("mesh%20data.bin");
    let albedo = png(&sample_model().images[0].image);
    let flat = png(&sample_model().images[1].image);
    json["images"][0] = json!({"uri": "textures/albedo.png", "name": "albedo"});
    json["images"][1] = json!({"uri": format!("data:image/png;base64,{}", base64(&flat))});

    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(dir.path().join("textures")).expect("mkdir");
    std::fs::write(dir.path().join("mesh data.bin"), &bin).expect("write bin");
    std::fs::write(dir.path().join("textures").join("albedo.png"), &albedo).expect("write png");
    let gltf_path = dir.path().join("model.gltf");
    std::fs::write(&gltf_path, serde_json::to_vec_pretty(&json).expect("json")).expect("write");

    let loaded = load_gltf_file(&gltf_path).expect("load");
    assert_eq!(loaded, sample_model());

    // The whole buffer as a data URI works too.
    json["buffers"][0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        base64(&bin)
    ));
    let mut requested = Vec::new();
    let loaded = load_gltf(&serde_json::to_vec(&json).expect("json"), &mut |uri| {
        requested.push(uri.to_owned());
        Ok(albedo.clone())
    })
    .expect("load");
    assert_eq!(loaded, sample_model());
    assert_eq!(requested, ["textures/albedo.png"]);
}

#[test]
fn errors_say_what_is_wrong() {
    let glb = single_quad_glb();

    let draco = edit_glb(&glb, |json| {
        json["extensionsUsed"] = json!(["KHR_draco_mesh_compression"]);
        json["extensionsRequired"] = json!(["KHR_draco_mesh_compression"]);
    });
    let error = load(&draco).expect_err("draco");
    assert!(
        matches!(error, GltfError::UnsupportedExtension(_)),
        "{error}"
    );
    assert!(
        error.to_string().contains("`KHR_draco_mesh_compression`"),
        "{error}"
    );

    let transform = edit_glb(&glb, |json| {
        json["extensionsUsed"] = json!(["KHR_texture_transform"]);
        json["extensionsRequired"] = json!(["KHR_texture_transform"]);
    });
    assert!(matches!(
        load(&transform),
        Err(GltfError::UnsupportedExtension(_))
    ));

    let quantized = edit_glb(&glb, |json| {
        let accessor = json["meshes"][0]["primitives"][0]["attributes"]["POSITION"].clone();
        let index = accessor.as_u64().expect("index") as usize;
        json["accessors"][index]["componentType"] = json!(5123);
    });
    let error = load(&quantized).expect_err("quantized");
    assert!(
        error
            .to_string()
            .contains("POSITION as UNSIGNED_SHORT VEC3, expected FLOAT VEC3"),
        "{error}"
    );

    let out_of_range = edit_glb(&glb, |json| {
        let index = json["meshes"][0]["primitives"][0]["attributes"]["NORMAL"]
            .as_u64()
            .expect("index") as usize;
        json["accessors"][index]["count"] = json!(3);
    });
    let error = load(&out_of_range).expect_err("count mismatch");
    assert!(
        error
            .to_string()
            .contains("NORMAL has 3 values but POSITION has 4"),
        "{error}"
    );

    let missing = edit_glb(&glb, |json| json["buffers"][0]["uri"] = json!("gone.bin"));
    let error = load(&missing).expect_err("missing resource");
    assert!(
        matches!(&error, GltfError::Resource { uri, .. } if uri == "gone.bin"),
        "{error}"
    );

    let remote = edit_glb(&glb, |json| {
        json["buffers"][0]["uri"] = json!("https://example.com/model.bin");
    });
    assert!(matches!(load(&remote), Err(GltfError::BadUri { .. })));

    let error =
        load(b"{\"asset\": {\"version\": \"2.0\"}, \"meshes\": [{}]}").expect_err("invalid");
    assert!(matches!(error, GltfError::Parse(_)), "{error}");
    assert!(matches!(load(b"glTF garbage"), Err(GltfError::Parse(_))));
}

#[test]
fn skipped_features_are_counted() {
    let glb = single_quad_glb();
    assert!(load(&glb).expect("load").ignored.is_empty());
    let rigged = edit_glb(&common::with_rig(&glb), |json| {
        let primitive = &mut json["meshes"][0]["primitives"][0];
        let position = primitive["attributes"]["POSITION"].clone();
        let normal = primitive["attributes"]["NORMAL"].clone();
        primitive["targets"] = json!([{ "POSITION": position }]);
        primitive["attributes"]["COLOR_0"] = normal;
        json["extensionsUsed"] = json!(["KHR_texture_transform"]);
    });
    let model = load(&rigged).expect("load");
    assert_eq!(
        model.ignored.describe(),
        [
            "1 skin",
            "1 animation",
            "morph targets on 1 primitive",
            "vertex colors on 1 primitive",
            "texture transforms (`KHR_texture_transform`)"
        ]
    );
    // Everything else loads as usual.
    assert_eq!(model.meshes[0].primitives[0].data.triangle_count(), 2);
}

#[test]
fn writer_rejects_dangling_references() {
    let mut model = sample_model();
    model.nodes[1].mesh = Some(9);
    assert!(matches!(write_glb(&model), Err(GltfError::Write(_))));
    let mut model = sample_model();
    model.materials[0].base_color_texture = Some(ferro_assets::TextureRef {
        image: 5,
        tex_coord: 0,
    });
    assert!(matches!(write_glb(&model), Err(GltfError::Write(_))));
    let mut model = sample_model();
    model.meshes[0].primitives[0].data.positions[0][0] = f32::NAN;
    assert!(matches!(write_glb(&model), Err(GltfError::Write(_))));
}

#[test]
fn json_chunk_is_sorted_and_minimal() {
    let (json, _) = split_glb(&write_glb(&Model::default()).expect("empty model"));
    assert_eq!(
        json,
        json!({"asset": {"generator": "ferro_assets", "version": "2.0"}})
    );
    let (json, _) = split_glb(&write_glb(&sample_model()).expect("write"));
    let keys: Vec<&String> = json.as_object().expect("object").keys().collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert_eq!(
        json["extensionsUsed"],
        json!(["KHR_materials_emissive_strength", "KHR_materials_unlit"])
    );
    assert_eq!(json["images"][0]["mimeType"], Value::from("image/png"));
}
