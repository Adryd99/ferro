"""Ferro import pipeline, step 2 (ADR-0032): mesh cleanup and decimation to the profile budget.

Run (Blender 5.x):
    blender -b --factory-startup -noaudio --python-exit-code 1 -P clean.py -- JOB.json RESULT.json

The job is a JSON object:
    input            normalized high-poly GLB written by ferro_assets (one mesh object)
    output_blend     .blend to write, with `ferro_high` (as imported, for the bake) and
                     `ferro_low` (cleaned and decimated)
    output_glb       `ferro_low` as GLB: positions, normals, UVs and material names; no images,
                     no tangents (bake.py exports the final mesh with tangents)
    merge_distance   vertices closer than this (meters) are welded
    min_island_area  connected pieces with less than this fraction of the total area are removed
    target_triangles decimation target, or null to keep every triangle
    lock_seams       true keeps every UV-seam and border vertex out of the decimation: exact
                     seams and holes, but atlases with many charts may not reach the target
    sharp_angle      edges between faces at a larger angle (radians) get split normals

The result is a JSON object: blender, triangles_in, islands, islands_removed,
triangles_cleaned, triangles_out, ratio.

Everything here is deterministic for a given Blender build: no randomness, faces visited in
index order, the decimation ratio refined by a fixed rule.
"""

import json
import sys
from collections import deque

import bmesh
import bpy


def read_job():
    """The job and result paths given after `--`, and the parsed job."""
    args = sys.argv[sys.argv.index("--") + 1:]
    if len(args) != 2:
        raise SystemExit("usage: clean.py -- JOB.json RESULT.json")
    with open(args[0], encoding="utf-8") as file:
        return json.load(file), args[1]


def triangle_count(mesh):
    """Triangles of a mesh whose polygons may be quads or n-gons."""
    return sum(len(polygon.vertices) - 2 for polygon in mesh.polygons)


def import_high(path):
    """Imports the GLB into an empty scene and returns its only mesh object, as `ferro_high`."""
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=path, import_shading="NORMALS")
    objects = [o for o in bpy.context.scene.objects if o.type == "MESH"]
    if len(objects) != 1:
        raise RuntimeError(f"expected one mesh object in {path}, found {len(objects)}")
    high = objects[0]
    high.name = "ferro_high"
    high.data.name = "ferro_high"
    return high


def duplicate(source, name):
    """A copy of `source` with its own mesh data, linked to the scene."""
    copy = source.copy()
    copy.data = source.data.copy()
    copy.name = name
    copy.data.name = name
    bpy.context.scene.collection.objects.link(copy)
    return copy


def face_islands(bm):
    """Connected groups of face indices (sharing an edge), in order of their first face."""
    bm.faces.ensure_lookup_table()
    seen = [False] * len(bm.faces)
    islands = []
    for start in range(len(bm.faces)):
        if seen[start]:
            continue
        seen[start] = True
        island = []
        pending = deque([start])
        while pending:
            index = pending.popleft()
            island.append(index)
            for edge in bm.faces[index].edges:
                for neighbor in edge.link_faces:
                    if not seen[neighbor.index]:
                        seen[neighbor.index] = True
                        pending.append(neighbor.index)
        islands.append(island)
    return islands


def clean(obj, merge_distance, min_island_area):
    """Welds close vertices, removes degenerate faces and small floating pieces, triangulates.

    Returns (islands found, islands removed).
    """
    bm = bmesh.new()
    bm.from_mesh(obj.data)
    bmesh.ops.remove_doubles(bm, verts=bm.verts[:], dist=merge_distance)
    bmesh.ops.dissolve_degenerate(bm, dist=merge_distance, edges=bm.edges[:])
    bm.faces.index_update()
    islands = face_islands(bm)
    areas = [sum(bm.faces[i].calc_area() for i in island) for island in islands]
    total = sum(areas)
    doomed = []
    removed = 0
    for island, area in zip(islands, areas):
        if total > 0.0 and area < min_island_area * total:
            doomed.extend(bm.faces[i] for i in island)
            removed += 1
    if doomed:
        bmesh.ops.delete(bm, geom=doomed, context="FACES")
    loose_edges = [e for e in bm.edges if not e.link_faces]
    if loose_edges:
        bmesh.ops.delete(bm, geom=loose_edges, context="EDGES")
    loose_verts = [v for v in bm.verts if not v.link_faces]
    if loose_verts:
        bmesh.ops.delete(bm, geom=loose_verts, context="VERTS")
    bmesh.ops.triangulate(bm, faces=bm.faces[:], quad_method="BEAUTY", ngon_method="BEAUTY")
    bm.to_mesh(obj.data)
    bm.free()
    obj.data.update()
    return len(islands), removed


def drop_custom_normals(mesh):
    """Removes imported custom normals: the reduced mesh gets its own smooth normals."""
    attribute = mesh.attributes.get("custom_normal")
    if attribute is not None:
        mesh.attributes.remove(attribute)


def protected_vertices(mesh):
    """Indices of vertices on a border or on a UV seam (loops with different UVs)."""
    bm = bmesh.new()
    bm.from_mesh(mesh)
    layer = bm.loops.layers.uv.active
    keep = []
    for vert in bm.verts:
        if vert.is_boundary:
            keep.append(vert.index)
            continue
        if layer is None or not vert.link_loops:
            continue
        uvs = [loop[layer].uv for loop in vert.link_loops]
        if any((uv - uvs[0]).length > 1e-6 for uv in uvs[1:]):
            keep.append(vert.index)
    bm.free()
    return keep


def decimated_mesh(obj, ratio):
    """A new mesh: `obj` through a Collapse decimation with `ratio`. Vertices of the
    `ferro_keep` group, if any, are never collapsed."""
    modifier = obj.modifiers.new("ferro_decimate", "DECIMATE")
    modifier.decimate_type = "COLLAPSE"
    modifier.ratio = ratio
    modifier.use_collapse_triangulate = True
    if "ferro_keep" in obj.vertex_groups:
        # Collapse skips edges with a vertex of weight 0; the group lists the kept vertices,
        # so it is inverted (kept 0, every other vertex 1).
        modifier.vertex_group = "ferro_keep"
        modifier.invert_vertex_group = True
    depsgraph = bpy.context.evaluated_depsgraph_get()
    mesh = bpy.data.meshes.new_from_object(
        obj.evaluated_get(depsgraph), preserve_all_data_layers=True, depsgraph=depsgraph
    )
    obj.modifiers.remove(modifier)
    return mesh


def decimate(obj, target, lock_seams):
    """Decimates `obj` to at most `target` triangles; returns the ratio used."""
    count = triangle_count(obj.data)
    if target is None or count <= target:
        return 1.0
    if lock_seams:
        keep = protected_vertices(obj.data)
        if keep:
            obj.vertex_groups.new(name="ferro_keep").add(keep, 1.0, "REPLACE")
    ratio = target / count
    for _ in range(8):
        mesh = decimated_mesh(obj, ratio)
        reached = triangle_count(mesh)
        if reached <= target:
            old = obj.data
            obj.data = mesh
            bpy.data.meshes.remove(old)
            mesh.name = obj.name
            for group in list(obj.vertex_groups):
                obj.vertex_groups.remove(group)
            return ratio
        bpy.data.meshes.remove(mesh)
        if ratio < 1e-6:
            break
        ratio *= 0.995 * target / reached
    hint = " with locked seams; set cleanup.lock_seams to false" if lock_seams else ""
    raise RuntimeError(f"decimation could not reach {target} triangles{hint} (got {reached})")


def export_glb(obj, path, tangents):
    """Exports one object as GLB with the settings every Ferro step uses."""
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
        export_tangents=tangents,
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
    high = import_high(job["input"])
    triangles_in = triangle_count(high.data)

    low = duplicate(high, "ferro_low")
    islands, removed = clean(low, job["merge_distance"], job["min_island_area"])
    triangles_cleaned = triangle_count(low.data)
    drop_custom_normals(low.data)
    ratio = decimate(low, job["target_triangles"], job["lock_seams"])
    low.data.shade_smooth()
    low.data.set_sharp_from_angle(angle=job["sharp_angle"])

    bpy.ops.wm.save_as_mainfile(filepath=job["output_blend"], check_existing=False, compress=False)
    export_glb(low, job["output_glb"], tangents=False)

    result = {
        "blender": bpy.app.version_string,
        "triangles_in": triangles_in,
        "islands": islands,
        "islands_removed": removed,
        "triangles_cleaned": triangles_cleaned,
        "triangles_out": triangle_count(low.data),
        "ratio": ratio,
    }
    with open(result_path, "w", encoding="utf-8", newline="\n") as file:
        json.dump(result, file, indent=2, sort_keys=True)


main()
