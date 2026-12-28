"""KiCad board metadata, exporter discovery and embeddable viewer sessions."""

from __future__ import annotations

import math
import os
import shutil
from pathlib import Path
from typing import Any

from .. import board, cli_tools, pcb, safety, sexpr


def find_kicad_cli() -> str:
    """Prefer an explicit fork, then the user's KiCad, then a bundled exporter."""
    override = os.environ.get("BACKPLANE_KICAD_CLI")
    if override:
        path = shutil.which(os.path.expanduser(override))
        if not path:
            raise FileNotFoundError(f"BACKPLANE_KICAD_CLI is not executable: {override}")
        return path
    standard = cli_tools.kicad_cli_path()
    if standard and shutil.which(standard):
        return standard
    root = Path.home() / ".local/share/backplane"
    current = root / "CURRENT"
    roots = [root]
    if current.is_file():
        tag = current.read_text().strip()
        if tag and tag == Path(tag).name and tag != "..":
            roots.insert(0, root / "builds" / tag)
    for base in roots:
        for folder in ("", "bin", "kicad/bin", "kicad"):
            path = base / folder / "kicad-cli"
            if path.is_file() and os.access(path, os.X_OK):
                return str(path)
    raise FileNotFoundError("kicad-cli not found (install KiCad or set BACKPLANE_KICAD_CLI)")


def extract_layers_metadata(ast: list[Any]) -> list[str]:
    """Use physical order, never numeric IDs (B.Cu has ID 2 in KiCad 9)."""
    stack = sexpr.first(sexpr.first(ast, "setup") or [], "stackup") or []
    copper = [
        str(layer[1])
        for layer in sexpr.find(stack, "layer")
        if len(layer) > 1 and str(layer[1]).endswith(".Cu")
    ]
    return copper or board.copper_layers(ast)


def _bbox(fp, pads, x, y, angle):
    # Back-side coordinates on disk are already mirrored. Pad angles are absolute.
    points = []
    c, s = math.cos(math.radians(angle)), math.sin(math.radians(angle))

    def world(u, v):
        return x + u * c + v * s, y - u * s + v * c

    def bounds(cx, cy, dx, dy):
        points.extend(((cx - dx, cy - dy), (cx + dx, cy + dy)))

    for item in fp[2:]:
        if not isinstance(item, list) or not item or sexpr.scalar(item, "layer") not in ("F.CrtYd", "B.CrtYd"):
            continue
        kind = item[0]
        if kind in ("fp_line", "fp_arc"):
            points.extend(world(*p) for p in board.track_path(item)[0])
        elif kind == "fp_rect":
            a, b = board.xy(item, "start"), board.xy(item, "end")
            points.extend(world(u, v) for u in (a[0], b[0]) for v in (a[1], b[1]))
        elif kind == "fp_circle":
            center = board.xy(item, "center")
            radius = math.dist(center, board.xy(item, "end"))
            bounds(*world(*center), radius, radius)
        elif kind in ("fp_poly", "fp_curve"):
            for pt in sexpr.find(sexpr.first(item, "pts") or [], "xy"):
                points.append(world(float(pt[1]), float(pt[2])))
    for pad in pads:
        at = sexpr.first(pad, "at") or []
        if not sexpr.first(pad, "size"):
            continue
        w, h = board.xy(pad, "size")
        rot = math.radians(float(at[3]) if len(at) > 3 else angle)
        a, b = abs(math.cos(rot)), abs(math.sin(rot))
        if len(pad) > 3 and pad[3] == "circle":
            a, b = 1, 0
        bounds(*pcb._pad_world_pos(fp, pad), (a * w + b * h) / 2, (b * w + a * h) / 2)
    xs, ys = zip(*(points or [(x, y)]))
    return [round(v, 6) for v in (min(xs), min(ys), max(xs), max(ys))]


def extract_components_metadata(ast: list[Any]) -> list[dict[str, Any]]:
    """Return every footprint including DNPs, even if omitted from the GLB."""
    components = []
    for fp in sexpr.find(ast, "footprint"):
        x, y, angle, layer = pcb._fp_pose(fp)
        attrs = set((sexpr.first(fp, "attr") or [])[1:])
        pads = sexpr.find(fp, "pad")
        kinds = {p[2] for p in pads if len(p) > 2}
        if attrs & {"board_only", "exclude_from_bom", "virtual"}:
            mount = "virtual"
        elif "through_hole" in attrs:
            mount = "tht"
        elif "smd" in attrs:
            mount = "smd"
        elif "thru_hole" in kinds:
            mount = "tht"
        else:
            mount = "smd" if "smd" in kinds else "virtual"
        legacy = {p[1]: str(p[2]) for p in sexpr.find(fp, "fp_text") if len(p) > 2}
        components.append(
            {
                "ref": sexpr.get_property(fp, "Reference", legacy.get("reference", "")),
                "value": sexpr.get_property(fp, "Value", legacy.get("value", "")),
                "footprint": str(fp[1]),
                "layer": layer,
                "mount": mount,
                "dnp": "dnp" in attrs or sexpr.scalar(fp, "dnp") == "yes",
                "pos_mm": [x, y],
                "rot_deg": angle,
                "bbox_mm": _bbox(fp, pads, x, y, angle),
            }
        )
    return components


class SexcrandrSession:
    """Own one board and its viewer. Use as a context manager or call close()."""

    def __init__(self, pcb_file: str | Path, **prepare_options):
        self.pcb_file = Path(pcb_file).expanduser().resolve()
        if self.pcb_file.suffix != ".kicad_pcb" or not self.pcb_file.is_file():
            raise FileNotFoundError(f"Expected a KiCad board: {self.pcb_file}")
        self._options = prepare_options
        self._manifest = None
        self._server = self._live = self._native = None
        self._closed = False

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def prepare(self, force=False):
        from .prepare import prepare_scene

        if self._closed:
            raise RuntimeError("Session is closed")
        if self._live:
            if force:
                self._live.reload()
            return self._live.manifest
        self._manifest = prepare_scene(
            safety.ProjectCache(), pcb=str(self.pcb_file), force=force, **self._options
        )
        return self._manifest

    @property
    def manifest(self):
        if self._closed:
            raise RuntimeError("Session is closed")
        return self._live.manifest if self._live else self._manifest or self.prepare()

    @property
    def components(self):
        return self.manifest["components"]

    def component(self, ref: str):
        return next((part for part in self.components if part["ref"] == ref), None)

    def reload(self):
        """Call after a save or IPC notification. Reads the saved board on disk."""
        return self.prepare(force=True)

    def render_still(self, out_png: str | Path, **options):
        from .runtime import render_still

        return render_still(self.manifest["scene_json"], out_png, **options)

    def start_web(self, *, watch=True, open_browser=False, **options):
        from .web import serve_scene

        if self._live:
            raise RuntimeError("Viewer already running")
        self._server = serve_scene(
            self.manifest["scene_json"], background=True, watch=watch, open_browser=open_browser, **options
        )
        self._live = self._server.scene
        return self._server

    def start_native(
        self, *, watch=True, shot="hero", studio="dark", width=1440, height=960, ortho=False, bg=None
    ):
        """Reopen the native window on each successful export."""
        import subprocess

        from .runtime import _view_args, find_sexcrandr_bin
        from .web import _LiveScene

        if self._live:
            raise RuntimeError("Viewer already running")
        binary = find_sexcrandr_bin()

        def launch(manifest):
            args = _view_args(manifest["scene_json"], shot, studio, width, height, ortho, bg)
            proc = subprocess.Popen([str(binary), *args], start_new_session=True)
            self._stop_native()
            self._native = proc

        self._live = _LiveScene(Path(self.manifest["scene_json"]), on_reload=launch)
        try:
            launch(self.manifest)
            if watch:
                self._live.watch()
        except BaseException:
            self.close()
            raise
        return {"ok": True, "pid": self._native.pid, "backend": "filament"}

    def _stop_native(self):
        import subprocess

        if self._native and self._native.poll() is None:
            self._native.terminate()
            try:
                self._native.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self._native.kill()
                self._native.wait()
        self._native = None

    def close(self):
        if self._closed:
            return
        self._closed = True
        if self._server:
            self._server.stop()
        elif self._live:
            self._live.close()
        self._stop_native()
