"""Background Blender process. The hub owns paths, serialization and recovery."""

import contextlib
import fnmatch
import json
import math
import os
import sys
import time
import traceback

import bpy
from mathutils import Matrix, Vector

directory = os.path.dirname(__file__)
with open(os.path.join(directory, "library.json")) as file:
    library = json.load(file)
checkpoint = os.path.join(directory, "scene.blend")


def devices():
    prefs = bpy.context.preferences.addons["cycles"].preferences
    for backend in ["OPTIX", "METAL", "HIP", "CUDA", "ONEAPI"]:
        try:
            prefs.compute_device_type = backend
            found = prefs.get_devices_for_type(backend)
            names = [d.name for d in found if d.type == backend]
            if names:
                for d in found:
                    d.use = d.type == backend
                return backend, names
        except (TypeError, RuntimeError):
            continue
    return "CPU", ["CPU"]


def shader(key):
    name = "BP " + key
    if name in bpy.data.materials:
        return bpy.data.materials[name]
    rgb, metal, rough, grain = library["materials"][key]
    color = tuple((b / 255) ** 2.2 for b in bytes.fromhex(rgb)) + (1,)
    m = bpy.data.materials.new(name)
    m.diffuse_color = color
    m.use_nodes = True
    nodes, link = m.node_tree.nodes, m.node_tree.links.new
    bs = nodes.get("Principled BSDF")

    def set_input(k, v):
        if k in bs.inputs:
            bs.inputs[k].default_value = v

    set_input("Base Color", color)
    set_input("Metallic", metal)
    set_input("Roughness", rough)
    if key.startswith(("6061_", "mask_")):
        set_input("Coat Weight", 0.19)
        set_input("Coat Roughness", rough * 0.78)
    if key in ("glass", "acrylic", "led_clear", "led_diffuse"):
        set_input("Transmission Weight", 0.42 if key == "led_diffuse" else 1)
        set_input("IOR", 1.52 if key == "glass" else 1.49)
    if key in ("steel", "shield", "brass"):
        set_input("Anisotropic IOR Level", 0.55)
    if key in ("silicone", "tpu", "pa12_black", "pa12_grey"):
        set_input("Sheen Weight", 0.12)
    if grain:
        # Object coordinates are metres after normalization. Elongate metal tooling marks.
        coord = nodes.new("ShaderNodeTexCoord")
        mapping = nodes.new("ShaderNodeVectorMath")
        mapping.operation = "MULTIPLY"
        mapping.inputs[1].default_value = (0.025 if key in ("shield", "steel", "brass") else 1, 1, 1)
        link(coord.outputs["Object"], mapping.inputs[0])
        tex = nodes.new("ShaderNodeTexWave" if key == "fdm" else "ShaderNodeTexNoise")
        if key == "fdm":
            tex.bands_direction = "Z"
        tex.inputs["Scale"].default_value = 1e6 / (grain * 5)
        link(mapping.outputs[0], tex.inputs["Vector"])
        bump = nodes.new("ShaderNodeBump")
        bump.inputs["Strength"].default_value = 0.28
        bump.inputs["Distance"].default_value = grain * 1e-6
        height = tex.outputs["Fac"]
        if key == "fr4":
            # Orthogonal glass cloth bundles under the epoxy.
            weave = nodes.new("ShaderNodeMath")
            weave.operation = "MULTIPLY"
            for index, axis in enumerate(("X", "Y")):
                threads = nodes.new("ShaderNodeTexWave")
                threads.bands_direction = axis
                threads.inputs["Scale"].default_value = 850
                link(mapping.outputs[0], threads.inputs["Vector"])
                link(threads.outputs["Fac"], weave.inputs[index])
            height = weave.outputs[0]
        link(height, bump.inputs["Height"])
        link(bump.outputs[0], bs.inputs["Normal"])
        ramp = nodes.new("ShaderNodeMapRange")
        ramp.inputs["To Min"].default_value = rough * 0.74
        ramp.inputs["To Max"].default_value = rough * 1.26
        link(tex.outputs["Fac"], ramp.inputs[0])
        link(ramp.outputs[0], bs.inputs["Roughness"])
    return m


def models():
    return [
        o
        for o in bpy.context.scene.objects
        if o.type == "MESH" and not o.get("bp_stage") and not o.hide_render
    ]


def corners(objects):
    return [o.matrix_world @ Vector(p) for o in objects for p in o.bound_box]


def bounds(points):
    return [Vector(map(f, zip(*points))) for f in (min, max)]


def assign(o, key):
    o.data.materials.clear()
    o.data.materials.append(shader(key))
    if key.startswith("6061") and not o.modifiers.get("Edge break"):
        bevel = o.modifiers.new("Edge break", "BEVEL")
        bevel.width = 0.00016
        bevel.segments = 4
        bevel.harden_normals = True


def pcb(o, mask):
    label = o.data.name.lower().split(".")[0]
    for suffix, key in [
        ("_pcb", "fr4"),
        ("_soldermask", mask),
        ("_silkscreen", "silk"),
        ("_pad", "enig"),
        ("_via", "enig"),
        ("_copper", "copper"),
    ]:
        if label.endswith(suffix):
            assign(o, key)
            return
    for slot in o.material_slots:
        if not slot.material:
            continue
        r, g, b, _ = slot.material.diffuse_color
        if r > g * 1.2 and g > b * 1.3:
            slot.material = shader("enig" if r > 0.4 else "mlcc")
        elif max(r, g, b) < 0.045:
            slot.material = shader("ic")
        elif min(r, g, b) > 0.28 or (o.name.startswith("J") and min(r, g, b) > 0.08):
            slot.material = shader("shield" if o.name.startswith("J") else "tin")


def ingest(a):
    path = a["path"]
    before = set(bpy.data.objects)
    ext = os.path.splitext(path)[1].lower()
    if ext == ".obj":
        bpy.ops.wm.obj_import(filepath=path, forward_axis="Y", up_axis="Z")
    elif ext == ".stl":
        bpy.ops.wm.stl_import(filepath=path)
    else:
        bpy.ops.import_scene.gltf(filepath=path)
    bpy.context.view_layer.update()
    new = set(bpy.data.objects) - before
    meshes = sorted((o for o in new if o.type == "MESH"), key=lambda o: o.name)
    if not meshes:
        raise ValueError("No meshes in input")
    native = a.get("native_mm_z")
    scale = {"mm": 0.001, "m": 1, "inch": 0.0254}.get(
        a.get("units"), 0.001 if native or ext in (".obj", ".stl") else 1
    )
    basis = Matrix.Scale(scale, 4)
    if native:
        basis @= Matrix.Rotation(-math.pi / 2, 4, "X")
    transforms = [(o, basis @ o.matrix_world, o.parent.name if o.parent else "") for o in meshes]
    for o, mat, parent in transforms:
        if parent and o.name.startswith("=>"):
            o.name = parent + " " + o.data.name
        o.parent = None
        o.data = o.data.copy() if o.data.users > 1 else o.data
        o.data.transform(mat)
        o.matrix_world = Matrix.Identity(4)
        o.data.update()
    for o in new - set(meshes):
        bpy.data.objects.remove(o, do_unlink=True)
    bpy.context.view_layer.update()
    lo, hi = bounds(corners(meshes))
    offset = -(lo + hi) / 2
    offset.z = -lo.z
    hardware = any("_soldermask" in o.data.name.lower() for o in meshes)
    for o in meshes:
        o.location = offset
        if a.get("material"):
            assign(o, a["material"])
        elif hardware:
            pcb(o, a.get("mask", "mask_green"))
    bpy.context.view_layer.update()
    stage(a)
    return {"imported": len(meshes), "size_mm": list((hi - lo) * 1000), "pcb": hardware}


def stage(a):
    scene = bpy.context.scene
    style = scene["stage"] = a.get("stage", scene.get("stage", "studio"))
    view = scene["view"] = a.get("view", scene.get("view", "hero_iso"))
    for o in list(scene.objects):
        if o.get("bp_stage"):
            bpy.data.objects.remove(o, do_unlink=True)
    points = corners(models())
    if not points:
        raise ValueError("Import hardware first")
    low, high = bounds(points)
    span = (high - low).length
    if span < 1e-7:
        raise ValueError("Empty bounds")
    center = (low + high) * 0.5
    dark = style in ("dark", "rim")
    scene["angle"] = a.get("angle", scene.get("angle", 0.0))
    direction = {
        "top": (0, 0, 1),
        "bottom": (0, 0, -1),
        "front": (0, -1, 0),
        "macro": (0.58, -1, 0.48),
        "hero_iso": (0.48, -1, 0.93),
        "turntable": (math.sin(scene["angle"]), -math.cos(scene["angle"]), 0.61),
    }[view]

    def rig(name, data, xyz):
        o = bpy.data.objects.new(name, data)
        scene.collection.objects.link(o)
        o["bp_stage"] = True
        data["bp_stage"] = True
        o.location = center + Vector(xyz) * span
        o.rotation_euler = (-Vector(xyz)).to_track_quat("-Z", "Y").to_euler()
        return o

    cam = scene.camera = rig(
        "Product", bpy.data.cameras.new("Product"), Vector(direction).normalized() * 3
    )
    if view in ("top", "bottom"):
        cam.rotation_euler = (math.pi if view == "bottom" else 0, 0, 0)
    cam.data.type = "ORTHO"
    cam.data.clip_start, cam.data.clip_end = span * 0.001, span * 100
    bpy.context.view_layer.update()
    frame = [cam.matrix_world.inverted() @ p for p in points]
    lo, hi = bounds(frame)
    cam.location += cam.rotation_euler.to_matrix() @ Vector(((hi.x + lo.x) / 2, (hi.y + lo.y) / 2, 0))
    ratio = scene.render.resolution_x / scene.render.resolution_y
    cam.data.ortho_scale = max((hi.x - lo.x) * max(1, 1 / ratio), (hi.y - lo.y) * max(ratio, 1)) * 1.15
    if view == "turntable":
        diagonal = (high - low).xy.length
        vertical = (0.61 * diagonal + high.z - low.z) / math.hypot(1, 0.61)
        cam.data.ortho_scale = max(diagonal * max(1, 1 / ratio), vertical * max(1, ratio)) * 1.13
    scene.world = scene.world or bpy.data.worlds.new("Studio")
    scene.world.use_nodes = True
    scene.world.color = (0.075, 0.09, 0.14) if dark else (0.38, 0.4, 0.44)
    background = scene.world.node_tree.nodes.get("Background")
    if background:
        background.inputs["Color"].default_value = (*scene.world.color, 1)
    flip = -1 if view == "bottom" else 1
    power = 0.7 if dark else 1
    for name, pos, w, h, energy, color in [
        ("Silk key", (-0.72, -0.55, 1.24), 1.1, 0.72, 47, (1, 0.93, 0.83)),
        (
            "Strip",
            (0.42, 0.96, 0.75),
            1.42,
            0.19,
            65 if dark else 38,
            (0.52, 0.74, 1) if dark else (0.78, 0.9, 1),
        ),
        ("Fill", (1, -0.52, 0.49), 0.52, 0.97, 13, (0.78, 0.86, 1)),
        ("Kicker", (-1, 0.2, 0.23), 0.24, 0.62, 22 if style == "rim" else 8, (1, 0.76, 0.52)),
    ]:
        lamp = bpy.data.lights.new(name, "AREA")
        lamp.shape = "RECTANGLE"
        lamp.size, lamp.size_y = w * span, h * span
        lamp.energy = energy * span**2 * power * (1.5 if style == "macro" and name == "Silk key" else 1)
        if name == "Strip" and (high.z - low.z) < span * 0.15:
            # Keep the silkscreen legible on long, reflective boards.
            lamp.energy *= 0.52
            lamp.size_y *= 1.6
        if name == "Strip" and view == "turntable":
            lamp.energy *= 0.35
        lamp.color = color
        rig(name, lamp, (*pos[:2], pos[2] * flip))
    if view == "front":
        if background:
            background.inputs["Color"].default_value = (
                (0.015, 0.024, 0.04, 1) if dark else (0.81, 0.84, 0.9, 1)
            )
    else:
        profile = (
            [(-10, 0)]
            + [(1 + math.sin(i * math.pi / 48), 1 - math.cos(i * math.pi / 48)) for i in range(25)]
            + [(2, 10)]
        )
        mesh = bpy.data.meshes.new("Cove")
        mesh.from_pydata(
            [(x * span, y * span, z * span) for y, z in profile for x in [-10, 10]],
            [],
            [(i, i + 1, i + 3, i + 2) for i in range(0, len(profile) * 2 - 2, 2)],
        )
        floor = rig("Sweep", mesh, (0, 0, -1))
        floor.location.z = low.z - span * 0.0001 if flip > 0 else high.z + span * 0.0001
        floor.rotation_euler = (
            math.pi if flip < 0 else 0,
            0,
            math.atan2(direction[0], -direction[1]) if view not in ("top", "bottom") else 0,
        )
        m = bpy.data.materials.new("Sweep")
        m["bp_stage"] = True
        m.use_nodes = True
        bs = m.node_tree.nodes.get("Principled BSDF")
        bs.inputs["Base Color"].default_value = (
            (0.009, 0.014, 0.024, 1) if dark else (0.68, 0.69, 0.71, 1)
        )
        bs.inputs["Roughness"].default_value = 0.35 if dark else 0.68
        if style == "grid":
            brick = m.node_tree.nodes.new("ShaderNodeTexBrick")
            brick.offset = 0
            for k, v in {
                "Color1": (0.12, 0.19, 0.24, 1),
                "Color2": (0.12, 0.19, 0.24, 1),
                "Mortar": (0.38, 0.5, 0.55, 1),
                "Scale": 100,
                "Brick Width": 0.5,
                "Row Height": 0.5,
                "Mortar Size": 0.006,
            }.items():
                brick.inputs[k].default_value = v
            coord = m.node_tree.nodes.new("ShaderNodeTexCoord")
            m.node_tree.links.new(coord.outputs["Object"], brick.inputs[0])
            m.node_tree.links.new(brick.outputs[0], bs.inputs[0])
        mesh.materials.append(m)
    # Clean only discarded stage data, never assets the user parked for later use.
    for store in (bpy.data.lights, bpy.data.cameras, bpy.data.meshes, bpy.data.materials):
        for item in list(store):
            if not item.users and item.get("bp_stage"):
                store.remove(item)
    return {"stage": style, "view": view, "camera": cam.name}


def inspect():
    s = bpy.context.scene
    return {
        "version": bpy.app.version_string,
        "backend": backend,
        "devices": gpus,
        "pid": os.getpid(),
        "objects": [
            {
                "name": o.name,
                "bbox_mm": [list(p * 1000) for p in bounds(corners([o]))],
                "materials": [slot.name for slot in o.material_slots],
            }
            for o in models()
        ],
        "lights": [o.name for o in s.objects if o.type == "LIGHT"],
        "camera": s.camera.name if s.camera else None,
        "stage": s.get("stage"),
        "view": s.get("view"),
        "engine": s.render.engine,
        "samples": s.cycles.samples,
        "resolution": [s.render.resolution_x, s.render.resolution_y],
    }


def turntable(s, frames):
    """Orbit the camera and sweep together, with the softboxes fixed in world space."""
    low, high = bounds(corners(models()))
    center = (low + high) / 2
    orbit = [
        (o, o.matrix_world.copy())
        for o in s.objects
        if o.get("bp_stage") and o.type in ("CAMERA", "MESH")
    ]
    original = (s.frame_start, s.frame_end, s.frame_current, s.render.fps)
    s.frame_start, s.frame_end, s.render.fps = 1, frames, 24
    if hasattr(s.render.image_settings, "media_type"):
        s.render.image_settings.media_type = "VIDEO"
    s.render.image_settings.file_format = "FFMPEG"
    s.render.ffmpeg.format = "MPEG4"
    s.render.ffmpeg.codec = "H264"

    def step(scene, *_):
        angle = math.tau * (scene.frame_current - 1) / frames
        rotate = (
            Matrix.Translation(center) @ Matrix.Rotation(angle, 4, "Z") @ Matrix.Translation(-center)
        )
        for obj, matrix in orbit:
            obj.matrix_world = rotate @ matrix

    bpy.app.handlers.frame_change_pre.append(step)
    try:
        return bpy.ops.render.render(animation=True)
    finally:
        bpy.app.handlers.frame_change_pre.remove(step)
        for obj, matrix in orbit:
            obj.matrix_world = matrix
        s.frame_start, s.frame_end, frame, s.render.fps = original
        s.frame_set(frame)
        if hasattr(s.render.image_settings, "media_type"):
            s.render.image_settings.media_type = "IMAGE"
        s.render.image_settings.file_format = "PNG"


def render(a):
    s = bpy.context.scene
    final = a.get("quality") == "final"
    s.render.engine = "CYCLES"
    s.cycles.samples = a.get("samples", 64 if final else 5)
    s.cycles.use_denoising = True
    s.cycles.device = "GPU" if backend != "CPU" else "CPU"
    s.render.resolution_percentage = 100
    s.render.resolution_x = a.get("width", 1920 if final else 800)
    s.render.resolution_y = a.get("height", 1200 if final else 500)
    s.render.image_settings.file_format = "PNG" if a["path"].lower().endswith(".png") else "JPEG"
    s.render.filepath = a["path"]
    s.render.use_file_extension = False
    s.view_settings.look = "AgX - Medium High Contrast"
    movie = a["path"].lower().endswith(".mp4")
    if movie:
        if a.get("keep_camera") or s.render.resolution_x % 2 or s.render.resolution_y % 2:
            raise ValueError("MP4 needs even dimensions and an automatic camera")
        a["view"] = "turntable"
    if not a.get("keep_camera"):
        stage(a)

    def draw():
        if movie:
            return turntable(s, a.get("frames", 96))
        return bpy.ops.render.render(write_still=True)

    start = time.monotonic()
    try:
        outcome = draw()
    except RuntimeError:
        if s.cycles.device == "CPU":
            raise
        s.cycles.device = "CPU"
        outcome = draw()
    if "FINISHED" not in outcome or not os.path.isfile(a["path"]):
        raise RuntimeError("Blender did not finish writing the image or movie")
    s.render.filepath = "//product"
    return {
        "seconds": time.monotonic() - start,
        "samples": s.cycles.samples,
        "device": backend if s.cycles.device == "GPU" else "CPU",
        "path": a["path"],
    }


def respond(a):
    op = a["op"]
    if op == "inspect":
        return inspect()
    if op == "import":
        return ingest(a)
    if op == "stage":
        return stage(a)
    if op == "material":
        targets = [o for o in models() if fnmatch.fnmatchcase(o.name, a["target"])]
        if not targets:
            raise ValueError("No matching meshes. Inspect object names.")
        for o in targets:
            assign(o, a["material"])
        return {"changed": len(targets)}
    if op == "exec":
        scope = {"bpy": bpy}
        with contextlib.redirect_stdout(sys.stderr):
            exec(compile(a["code"], "<blender_exec>", "exec"), scope)  # noqa: S102 - explicit shell-authorized tool
        return {"result": scope.get("result")}
    if op == "render":
        return render(a)
    raise ValueError(op)


def save():
    bpy.context.preferences.filepaths.save_version = 0
    path = checkpoint + ".next.blend"
    if "FINISHED" not in bpy.ops.wm.save_as_mainfile(filepath=path, copy=True, relative_remap=False):
        raise RuntimeError("Checkpoint failed")


if os.path.exists(checkpoint):
    bpy.ops.wm.open_mainfile(filepath=checkpoint, use_scripts=False)
else:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    save()
    os.replace(checkpoint + ".next.blend", checkpoint)
backend, gpus = devices()
for line in sys.stdin:
    try:
        args = json.loads(line)
        response = json.dumps({"ok": respond(args)}, allow_nan=False)
        if args["op"] != "inspect":
            save()
    except (Exception, SystemExit, KeyboardInterrupt):  # noqa: BLE001 - final protocol boundary
        response = json.dumps({"error": traceback.format_exc()})
        # Exit even on a Python error. Never retain a failed script's handlers.
        print("BP_RESULT " + response, flush=True)
        break
    print("BP_RESULT " + response, flush=True)
