"""Ferro import pipeline, step 3 (ADR-0032): normal map and ambient occlusion bake.

Run (Blender 5.x) on the .blend written by clean.py:
    blender -b --factory-startup -noaudio --python-exit-code 1 CLEAN.blend -P bake.py -- JOB.json RESULT.json

The job is a JSON object:
    output_glb        `ferro_low` as GLB with normals, UVs, tangents and material names
    normal_samples    Cycles samples per texel for the normal map (anti-aliasing)
    ao_samples        Cycles samples per texel for the ambient occlusion
    cage_extrusion    how far (meters) the reduced mesh is inflated to cast rays at the high one
    max_ray_distance  longest ray (meters) between the two meshes
    ao_distance       occluders farther than this (meters) do not darken
    margin            texels the baked islands are extended by
    maps              list of {material, size, ao_size, normal, ao}: the reduced mesh's material
                      name (`ferro_mat_none` for faces without a material), the square sizes of
                      the normal map and of the AO map, and where to write their raw texels

Every map is written as raw little-endian float32 RGBA, rows from the top of the image, no
header: Rust reads exact values, with no file format or color management in between. Normals
are tangent space, OpenGL convention (+X right, +Y up the image, +Z out), encoded as n * 0.5 +
0.5. The AO is in the red, green and blue channels. Alpha is always written as 1: Blender's
margin filter leaves it undefined in a few texels outside the islands. Texels outside the UV
islands and their margin keep the clear color; Rust knows the islands from the mesh.

The result is a JSON object: blender, triangles, maps (as given, plus `baked`).

Cycles runs on the CPU with a fixed seed, no adaptive sampling, no denoiser and one thread:
with several threads it adds the samples of a texel in a varying order and the last bit of a
few hundred values changes from run to run. So the same .blend and job give the same texels on
the same machine and Blender build.
"""

import json
import sys

import bpy
import numpy

NO_MATERIAL = "ferro_mat_none"


def read_job():
    """The job and result paths given after `--`, and the parsed job."""
    args = sys.argv[sys.argv.index("--") + 1:]
    if len(args) != 2:
        raise SystemExit("usage: bake.py -- JOB.json RESULT.json")
    with open(args[0], encoding="utf-8") as file:
        return json.load(file), args[1]


def configure(scene, job):
    """Deterministic Cycles CPU settings and the world AO distance."""
    scene.render.engine = "CYCLES"
    cycles = scene.cycles
    cycles.device = "CPU"
    cycles.use_adaptive_sampling = False
    cycles.use_denoising = False
    cycles.seed = 0
    cycles.use_animated_seed = False
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 1
    if scene.world is None:
        scene.world = bpy.data.worlds.new("ferro_world")
    scene.world.light_settings.distance = job["ao_distance"]


def bake_materials(low):
    """Gives every material slot of `low` its own bake material; returns the originals.

    The copies keep the original names' lookup in `by_name` (original name -> copy), so the job
    can address them; faces without a material get one named NO_MATERIAL.
    """
    originals = []
    by_name = {}
    for index, slot in enumerate(low.material_slots):
        original = slot.material
        originals.append(original)
        name = original.name if original is not None else NO_MATERIAL
        copy = original.copy() if original is not None else bpy.data.materials.new(NO_MATERIAL)
        copy.name = f"ferro_bake_{index}"
        slot.material = copy
        by_name[name] = copy
    if not low.material_slots:
        low.data.materials.append(bpy.data.materials.new(NO_MATERIAL))
        originals.append(None)
        copy = low.material_slots[0].material
        copy.name = "ferro_bake_0"
        by_name[NO_MATERIAL] = copy
    return originals, by_name


def restore_materials(low, originals):
    """Puts the original materials (or no material) back on `low` before the export."""
    for slot, original in zip(low.material_slots, originals):
        slot.material = original


def target_images(by_name, maps, kind, size_key):
    """A float image per map (`size_key` texels square), set as the active image node of its
    bake material."""
    images = []
    for spec in maps:
        material = by_name.get(spec["material"])
        if material is None:
            images.append(None)
            continue
        image = bpy.data.images.new(
            f"ferro_{kind}_{spec['material']}",
            spec[size_key],
            spec[size_key],
            alpha=True,
            float_buffer=True,
            is_data=True,
        )
        image.generated_color = (0.0, 0.0, 0.0, 0.0)
        nodes = material.node_tree.nodes
        node = nodes.get("ferro_target")
        if node is None:
            node = nodes.new("ShaderNodeTexImage")
            node.name = "ferro_target"
        node.image = image
        nodes.active = node
        images.append(image)
    return images


def bake(kind, samples, high, low, job):
    """Bakes `kind` (`NORMAL` or `AO`) from `high` onto the active `low`."""
    scene = bpy.context.scene
    scene.cycles.samples = samples
    for obj in scene.objects:
        obj.select_set(False)
    high.select_set(True)
    low.select_set(True)
    bpy.context.view_layer.objects.active = low
    bpy.ops.object.bake(
        type=kind,
        use_selected_to_active=True,
        cage_extrusion=job["cage_extrusion"],
        max_ray_distance=job["max_ray_distance"],
        normal_space="TANGENT",
        normal_r="POS_X",
        normal_g="POS_Y",
        normal_b="POS_Z",
        margin=job["margin"],
        margin_type="EXTEND",
        target="IMAGE_TEXTURES",
        save_mode="INTERNAL",
        use_clear=True,
    )


def write_raw(image, path):
    """Writes the image's float RGBA texels, rows from the top, little-endian, alpha 1."""
    width, height = image.size
    texels = numpy.empty(width * height * 4, dtype=numpy.float32)
    image.pixels.foreach_get(texels)
    texels = texels.reshape(height, width, 4)[::-1].copy()
    texels[:, :, 3] = 1.0
    texels.astype("<f4").tofile(path)


def export_glb(obj, path):
    """Exports the reduced mesh with the tangents the bake used."""
    for other in bpy.context.scene.objects:
        other.select_set(False)
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    bpy.ops.export_scene.gltf(
        filepath=path,
        check_existing=False,
        export_format="GLB",
        use_selection=True,
        export_apply=False,
        export_yup=True,
        export_texcoords=True,
        export_normals=True,
        export_tangents=True,
        export_materials="EXPORT",
        export_image_format="NONE",
        export_vertex_color="NONE",
        export_all_vertex_colors=False,
        export_active_vertex_color_when_no_material=False,
        export_attributes=False,
        export_extras=False,
        export_cameras=False,
        export_lights=False,
        export_animations=False,
        export_skins=False,
        export_morph=False,
    )


def main():
    job, result_path = read_job()
    scene = bpy.context.scene
    high = bpy.data.objects["ferro_high"]
    low = bpy.data.objects["ferro_low"]
    configure(scene, job)
    originals, by_name = bake_materials(low)
    maps = job["maps"]

    normals = target_images(by_name, maps, "normal", "size")
    if any(image is not None for image in normals):
        bake("NORMAL", job["normal_samples"], high, low, job)
    for spec, image in zip(maps, normals):
        if image is not None:
            write_raw(image, spec["normal"])

    # The reduced mesh must not occlude the surface it is baked from.
    low.visible_shadow = False
    low.visible_diffuse = False
    low.visible_glossy = False
    low.visible_transmission = False
    occlusion = target_images(by_name, maps, "ao", "ao_size")
    if any(image is not None for image in occlusion):
        bake("AO", job["ao_samples"], high, low, job)
    for spec, image in zip(maps, occlusion):
        if image is not None:
            write_raw(image, spec["ao"])
    low.visible_shadow = True
    low.visible_diffuse = True
    low.visible_glossy = True
    low.visible_transmission = True

    restore_materials(low, originals)
    export_glb(low, job["output_glb"])

    result = {
        "blender": bpy.app.version_string,
        "triangles": sum(len(p.vertices) - 2 for p in low.data.polygons),
        "maps": [dict(spec, baked=image is not None) for spec, image in zip(maps, normals)],
    }
    with open(result_path, "w", encoding="utf-8", newline="\n") as file:
        json.dump(result, file, indent=2, sort_keys=True)


main()
