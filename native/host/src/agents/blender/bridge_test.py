"""Runs the bridge's own render() against a stand-in Blender. Prints one line per case."""

import ast
import os
import sys
import tempfile
import time
from types import SimpleNamespace as NS

with open(sys.argv[1]) as file:
    tree = ast.parse(file.read())
tree.body = [n for n in tree.body if isinstance(n, ast.FunctionDef)]
code = compile(tree, "bridge.py", "exec")
folder = tempfile.mkdtemp()
path = os.path.join(folder, "image.png")


def case(name, backend="OPTIX", width=1200, height=750, old=False, own=False, fails=0):
    """Each attempt is device/denoiser. The first `fails` attempts run out of memory."""
    cycles = NS(device="CPU", tile_size=2048)
    if not old:
        cycles.denoising_use_gpu = own
    render = NS(image_settings=NS(), resolution_x=0, resolution_y=0)
    scene = NS(cycles=cycles, render=render, view_settings=NS())
    tried = []

    def draw(write_still):
        denoiser = "gpu" if getattr(cycles, "denoising_use_gpu", False) else "cpu"
        tried.append(cycles.device.lower() + "/" + denoiser)
        if len(tried) <= fails:
            raise RuntimeError("System is out of GPU memory")
        with open(path, "w"):
            return {"FINISHED"}

    bpy = NS(context=NS(scene=scene), ops=NS(render=NS(render=draw)))
    scope = {"bpy": bpy, "os": os, "time": time, "backend": backend}
    exec(code, scope)  # noqa: S102 - our own source
    scope["stage"] = lambda a: None
    try:
        end = scope["render"]({"path": path, "width": width, "height": height})["device"]
    except RuntimeError:
        end = "error"
    kept = getattr(cycles, "denoising_use_gpu", None)
    print(name, *tried, end, "kept" if kept == (None if old else own) else "changed")


case("gpu")
case("cpu", backend="CPU")
case("old-blender", old=True)
case("one-tile", width=2048, height=2048)
case("tiled", width=2049)
case("denoiser-out-of-memory", fails=1)
case("gpu-out-of-memory", fails=2)
case("tiled-out-of-memory", height=4096, fails=1)
case("all-fail", fails=3)
case("persons-choice", own=True, fails=2)
os.remove(path)
os.rmdir(folder)
