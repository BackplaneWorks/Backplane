"""High-DPI KiCad layer rasterization and PBR texture synthesis for sexcrandr.

Exports F.Cu, F.Mask, F.SilkS, B.Cu, B.Mask, B.SilkS in one 1:1 multipage PDF
via kicad-cli and rasterizes directly with PyMuPDF (zero external SVG tools).
Synthesizes per-face sRGB basecolor, linear packed surface (R=roughness,
G=metallic, B=clearcoat, A=coatRoughness), and linear tangent-space normal
maps with copper-under-soldermask micro-relief. Linear layers RGBA stores
copper, mask openings, ink coverage and ambient visibility (white = unoccluded).
"""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import math
import subprocess
import sys
from pathlib import Path
from typing import Any

import numpy as np
import pymupdf
from PIL import Image, ImageDraw, ImageFilter

from .. import sexpr
from .materials import LIBRARY, detail_maps

MM_TO_PT = 72.0 / 25.4

# Linear RGB presets for common PCB soldermask colors:
# Mask over bare laminate (fr4) and over copper (cu), linear RGB. The two differ on a real
# board: darker over laminate, and yellow turns olive. Colours match ui_schema.json finishes.
SOLDERMASK_PRESETS: dict[str, dict[str, Any]] = {
    "red": {
        "fr4": (0.04092, 0.00152, 0.00518),  # #390510
        "cu": (0.17465, 0.00402, 0.01161),  # #740d1c
        "rough_fr4": 0.235,
        "rough_cu": 0.19,
        "coat_fr4": 0.59,
        "coat_cu": 0.68,
    },
    "green": {
        "fr4": (0.00121, 0.02416, 0.01444),  # #042b20
        "cu": (0.00518, 0.0999, 0.03955),  # #105938
        "rough_fr4": 0.225,
        "rough_cu": 0.18,
        "coat_fr4": 0.62,
        "coat_cu": 0.70,
    },
    "black": {
        "fr4": (0.005, 0.006, 0.009),
        "cu": (0.017, 0.019, 0.023),
        "rough_fr4": 0.28,
        "rough_cu": 0.23,
        "coat_fr4": 0.49,
        "coat_cu": 0.58,
    },
    "matte_black": {
        "fr4": (0.007, 0.008, 0.011),
        "cu": (0.017, 0.019, 0.023),
        "rough_fr4": 0.52,
        "rough_cu": 0.43,
        "coat_fr4": 0.08,
        "coat_cu": 0.14,
    },
    "blue": {
        "fr4": (0.00273, 0.016, 0.05127),  # #092240
        "cu": (0.008, 0.0782, 0.2542),  # #164f8a
        "rough_fr4": 0.22,
        "rough_cu": 0.18,
        "coat_fr4": 0.61,
        "coat_cu": 0.70,
    },
    "navy": {
        "fr4": (0.004, 0.012, 0.040),
        "cu": (0.011, 0.031, 0.091),
        "rough_fr4": 0.23,
        "rough_cu": 0.19,
        "coat_fr4": 0.61,
        "coat_cu": 0.70,
    },
    "white": {
        "fr4": (0.6445, 0.6445, 0.5841),  # #d2d2c9
        "cu": (0.8148, 0.8148, 0.7758),  # #e9e9e4
        "rough_fr4": 0.19,
        "rough_cu": 0.17,
        "coat_fr4": 0.65,
        "coat_cu": 0.70,
    },
    "purple": {
        "fr4": (0.01444, 0.00402, 0.0382),  # #200d37
        "cu": (0.0782, 0.0152, 0.1779),  # #4f2175
        "rough_fr4": 0.225,
        "rough_cu": 0.18,
        "coat_fr4": 0.60,
        "coat_cu": 0.68,
    },
    "yellow": {
        "fr4": (0.13287, 0.05613, 0.00368),  # #66430c
        "cu": (0.7454, 0.2016, 0.0),  # #e07c00
        "rough_fr4": 0.23,
        "rough_cu": 0.19,
        "coat_fr4": 0.60,
        "coat_cu": 0.68,
    },
}

FINISH_PRESETS: dict[str, tuple[tuple[float, float, float], float]] = {
    "enig": (LIBRARY["enig"].color, LIBRARY["enig"].rough),
    "hasl": ((0.84, 0.85, 0.87), 0.22),
    "osp": ((0.88, 0.44, 0.24), 0.20),
}

SILK_PRESETS: dict[str, tuple[float, float, float]] = {
    "white": LIBRARY["white_ink"].color,
    "black": (0.02, 0.02, 0.025),
    "yellow": (0.86, 0.70, 0.12),
}

EXPOSED_FR4_LIN = (0.145, 0.112, 0.036)


def _linear_to_srgb(lin: np.ndarray) -> np.ndarray:
    lin = np.clip(lin, 0.0, 1.0)
    return np.where(
        lin <= 0.0031308,
        lin * 12.92,
        1.055 * np.power(np.maximum(lin, 1e-12), 1.0 / 2.4) - 0.055,
    )


def _gaussian_blur_1d(arr: np.ndarray, sigma: float, axis: int) -> np.ndarray:
    if sigma < 0.25:
        return arr
    radius = max(1, math.ceil(3.0 * sigma))
    x = np.arange(-radius, radius + 1, dtype=np.float32)
    kernel = np.exp(-0.5 * (x / sigma) ** 2)
    kernel /= kernel.sum()
    pad = [(0, 0), (0, 0)]
    pad[axis] = (radius, radius)
    padded = np.pad(arr, pad, mode="edge")
    out = np.zeros_like(arr, dtype=np.float32)
    if axis == 0:
        for i, w in enumerate(kernel):
            out += w * padded[i : i + arr.shape[0], :]
    else:
        for i, w in enumerate(kernel):
            out += w * padded[:, i : i + arr.shape[1]]
    return out


def _gaussian_blur_2d(arr: np.ndarray, sigma_px: float) -> np.ndarray:
    if sigma_px < 0.25:
        return arr.astype(np.float32, copy=False)
    tmp = _gaussian_blur_1d(arr.astype(np.float32, copy=False), sigma_px, axis=0)
    return _gaussian_blur_1d(tmp, sigma_px, axis=1)


def detect_board_style(
    pcb_ast: list[Any], *, fab: dict[str, str] | None = None, overrides: dict[str, Any] | None = None
) -> dict[str, str]:
    """Resolve each material independently, with explicit Studio choices first."""
    soldermask = "green"
    silkscreen: str | None = None
    finish = "enig"
    for node in pcb_ast[1:]:
        if not isinstance(node, list) or not node or node[0] != "setup":
            continue
        for sub in node[1:]:
            if not isinstance(sub, list) or not sub or sub[0] != "stackup":
                continue
            for item in sub[1:]:
                if not isinstance(item, list) or not item:
                    continue
                if item[0] == "copper_finish" and len(item) >= 2:
                    fin_s = str(item[1]).lower()
                    if "hasl" in fin_s or fin_s.startswith("hal "):
                        finish = "hasl"
                    elif "osp" in fin_s:
                        finish = "osp"
                    else:
                        finish = "enig"
                elif item[0] == "layer" and len(item) >= 2:
                    lname = str(item[1])
                    col = ""
                    for prop in item[2:]:
                        if isinstance(prop, list) and len(prop) >= 2 and prop[0] == "color":
                            col = str(prop[1]).lower().replace(" ", "_")
                    if lname == "F.Mask" and col:
                        if col in SOLDERMASK_PRESETS:
                            soldermask = col
                        elif "red" in col:
                            soldermask = "red"
                        elif "black" in col:
                            soldermask = "matte_black" if "matte" in col else "black"
                        elif "blue" in col:
                            soldermask = "blue"
                        elif "white" in col:
                            soldermask = "white"
                        elif "purple" in col:
                            soldermask = "purple"
                        elif "yellow" in col:
                            soldermask = "yellow"
                        elif "green" in col:
                            soldermask = "green"
                    elif lname == "F.SilkS" and col:
                        if "black" in col:
                            silkscreen = "black"
                        elif "yellow" in col:
                            silkscreen = "yellow"
                        else:
                            silkscreen = "white"
    fab = fab or {}
    overrides = overrides or {}
    soldermask = overrides.get("soldermask") or fab.get("soldermask") or soldermask
    finish = overrides.get("finish") or fab.get("finish") or finish
    silkscreen = overrides.get("silkscreen") or silkscreen
    if silkscreen is None:
        silkscreen = "black" if soldermask in ("white", "yellow") else "white"
    return {"soldermask": soldermask, "silkscreen": silkscreen, "finish": finish}


def _laminate_layers(stackup: list[Any]) -> tuple[np.ndarray, np.ndarray]:
    """Routed edge from top to bottom, using the design's relative ply thicknesses."""
    colors = {
        "prepreg": (173, 129, 66),
        "core": (138, 98, 44),
        "copper": (121, 66, 39),
    }
    layers = []
    for layer in sexpr.find(stackup, "layer"):
        kind = sexpr.scalar(layer, "type")
        thickness = sexpr.as_float(sexpr.scalar(layer, "thickness"))
        if kind in colors and thickness > 0:
            layers.append((kind, thickness))
    if not layers:
        layers = [("copper", 0.035), ("core", 1.53), ("copper", 0.035)]
    ends = np.cumsum([d for _, d in layers])
    y = (np.arange(256)[:, None] + 0.5) / 256
    band = np.searchsorted(ends, y * ends[-1])
    base = np.array([colors[k] for k, _ in layers])[band]
    copper = np.array([kind == "copper" for kind, _ in layers])[band]
    return base, copper


def laminate_map(stackup: list[Any]) -> np.ndarray:
    base, copper = _laminate_layers(stackup)
    y = (np.arange(256)[:, None] + 0.5) / 256
    rng = np.random.default_rng(816)
    fibers = 4 * np.cos(2 * np.pi * 22 * y) + rng.normal(0, 3, (256, 1))
    tool = rng.normal(0, 4, (1, 512)) + rng.normal(0, 6, (256, 512))
    x = np.arange(512)[None, :] * math.tau / 512
    bundles = 5 * np.sin(26 * x) * np.cos(32 * math.tau * y + np.sin(13 * x))
    grain = tool + (fibers + bundles) * ~copper
    return np.clip(base + grain[..., None], 0, 255).astype(np.uint8)


def laminate_surface(stackup: list[Any]) -> np.ndarray:
    """glTF roughness/metallic channels for resin and exposed foil bands."""
    _, copper = _laminate_layers(stackup)
    return np.where(copper[..., None], [255, 105, 185], [255, 173, 0]).astype(np.uint8)


def contact_coverage(triangles: np.ndarray, bbox_mm, surface_mm, top, size):
    """Project actual component silhouettes. Near faces block more sky than distant overhangs."""
    w, h = size
    x0, z0, x1, z1 = bbox_mm
    scale = min(1.0, 3072 / max(w, h))
    width, height = max(1, round(w * scale)), max(1, round(h * scale))
    density = width / (x1 - x0)
    mask = Image.new("L", (width, height))
    draw = ImageDraw.Draw(mask)
    # Only count parts that protrude through this face, including through-hole leads.
    distances = (triangles[:, :, 1] * 1000 - surface_mm) * (1 if top else -1)
    visible = distances.max(axis=1) > 0.01
    gap = distances[visible].min(axis=1)
    xy = triangles[visible][:, :, [0, 2]] * 1000
    points = (xy - [x0, z0]) * [density, height / (z1 - z0)]
    shadow = np.zeros((height, width), np.float32)
    # Build cumulative silhouettes, drawing each triangle once. A raised
    # connector shell casts a wide penumbra, its feet also get tight contact.
    low = -np.inf
    for high, radius, weight in (
        (0.12, 0.035, 0.25),
        (0.32, 0.085, 0.21),
        (0.75, 0.17, 0.23),
        (2.0, 0.52, 0.19),
        (np.inf, 1.55, 0.12),
    ):
        for triangle in points[(gap >= low) & (gap < high)].reshape(-1, 6):
            draw.polygon(triangle.tolist(), fill=255)
        blurred = mask.filter(ImageFilter.GaussianBlur(max(0.5, radius * density)))
        shadow += np.asarray(blurred) * np.float32(weight / 255)
        low = high
    return np.asarray(Image.fromarray(shadow).resize(size, Image.Resampling.BILINEAR))


def _via_dimples(ast, prefix, openings, bbox_mm):
    """Return pixel-space drill centres and radii for this face only.

    A PDF drill knockout can be white even on an exposed via. Test the
    surrounding annulus as well as the centre before spanning it with resin.
    """
    h, w = openings.shape
    x0, y0, x1, y1 = bbox_mm
    scale = w / (x1 - x0)
    for via in sexpr.find(ast, "via"):
        layers = sexpr.first(via, "layers")
        if layers and f"{prefix}.Cu" not in layers:
            continue
        at = sexpr.first(via, "at")
        radius = 0.5 * sexpr.as_float(sexpr.scalar(via, "drill")) * scale
        if not at or len(at) < 3 or radius < 0.5:
            continue
        x = (float(at[1]) - x0) * scale
        y = (float(at[2]) - y0) * h / (y1 - y0)
        if not (0 <= x < w and 0 <= y < h):
            continue
        r = radius + 0.025 * scale
        samples = ((x, y), (x - r, y), (x + r, y), (x, y - r), (x, y + r))
        if not any(openings[int(v), int(u)] for u, v in samples if 0 <= u < w and 0 <= v < h):
            yield x, y, radius


def _meniscus(vias, start, shape, mm_per_px, support=None):
    """Smooth concave bowl and a narrow rolled lip, evaluated in strip coordinates."""
    h, w = shape
    depth = np.zeros(shape, np.float32)
    for x, y, radius in vias:
        y -= start
        extent = 1.35 * radius
        if y + extent < 0 or y - extent >= h:
            continue
        x0, x1 = max(0, int(x - extent)), min(w, math.ceil(x + extent))
        y0, y1 = max(0, int(y - extent)), min(h, math.ceil(y + extent))
        v, u = np.ogrid[y0:y1, x0:x1]
        r = np.hypot(u + 0.5 - x, v + 0.5 - y) / radius
        if support is not None:
            # The copper plot cuts out the drill. Span that hole with resin
            # before carving the bowl, otherwise it gets two concentric lips.
            patch = support[y0:y1, x0:x1]
            np.maximum(patch, np.clip((1 - r) * radius + 0.5, 0, 1), out=patch)
        bowl = np.maximum(0, 1 - r**2) ** 2
        rim = np.exp(-((r - 1.02) / 0.14) ** 2)
        depth[y0:y1, x0:x1] += min(0.044, 0.3 * radius * mm_per_px) * (bowl - 0.12 * rim)
    return depth


def plot_layers(pcb_path, out_dir, kicad_cli):
    """Plot the six faces' layers to one PDF. Needs nothing from the board but its file."""
    pdf_path = out_dir / "_layers.pdf"
    layers_arg = "F.Cu,F.Mask,F.SilkS,B.Cu,B.Mask,B.SilkS"
    subprocess.run(
        [
            kicad_cli,
            "pcb",
            "export",
            "pdf",
            "--mode-multipage",
            "--layers",
            layers_arg,
            "--black-and-white",
            "--subtract-soldermask",
            "--no-property-popups",
            "--drill-shape-opt",
            "2",
            "-o",
            str(pdf_path),
            str(pcb_path),
        ],
        check=True,
        capture_output=True,
    )
    return pdf_path


def _strip_rows(px_w: int, overlap: int) -> int:
    """Rows of output per strip. A strip also computes `overlap` rows on both sides.

    While an array of floats with its overlap stays under 1 MB the allocator reuses it.
    Larger ones are returned to the system and faulted in again at every operation. macOS
    keeps those too, there taller strips only have to outweigh the overlap. On tiny boards
    the overlap alone is too large for either: 256 rows then.
    """
    full = 4096 / px_w
    if sys.platform == "darwin":
        rows = 64 * full
        worth = rows >= 4 * overlap
    else:
        rows = min(32 * full, 62 * full - 2 * overlap)
        worth = rows >= overlap
    return min(256, int(rows)) if worth else 256


def raster_layers(pcb_path, out_dir, bbox_mm, kicad_cli, max_dim_px, plot=None):
    """Rasterize all pages on a single worker, independent of assembly geometry."""
    x0, y0, x1, y1 = bbox_mm
    w_mm = max(1.0, x1 - x0)
    h_mm = max(1.0, y1 - y0)

    # Target pixel resolution preserving exact board aspect ratio
    if w_mm >= h_mm:
        px_w = max_dim_px
        px_h = max(64, round(max_dim_px * h_mm / w_mm))
    else:
        px_h = max_dim_px
        px_w = max(64, round(max_dim_px * w_mm / h_mm))
    mm_per_px = w_mm / px_w
    scale_x = px_w / (w_mm * MM_TO_PT)
    scale_y = px_h / (h_mm * MM_TO_PT)

    pdf_path = plot.result() if plot else plot_layers(pcb_path, out_dir, kicad_cli)
    clip = pymupdf.Rect(x0 * MM_TO_PT, y0 * MM_TO_PT, x1 * MM_TO_PT, y1 * MM_TO_PT)
    mat = pymupdf.Matrix(scale_x, scale_y)

    # KiCad 9 treats -o as a directory for multi-page exports.
    pdf_file = pdf_path / f"{pcb_path.stem}.pdf" if pdf_path.is_dir() else pdf_path
    doc = pymupdf.open(str(pdf_file))
    if len(doc) != 6:
        raise RuntimeError(f"Expected 6 PDF layer pages, got {len(doc)}")

    def raster_page(idx: int) -> np.ndarray:
        pix = doc[idx].get_pixmap(matrix=mat, clip=clip, colorspace=pymupdf.csGRAY, alpha=False)
        arr = np.frombuffer(pix.samples, dtype=np.uint8).reshape(pix.height, pix.width)
        if arr.shape != (px_h, px_w):
            im = Image.fromarray(arr).resize((px_w, px_h), Image.Resampling.BILINEAR)
            arr = np.asarray(im, dtype=np.uint8)
        # KiCad black-and-white plots black ink on white paper -> invert to [0..1] coverage
        return 255 - arr

    layer_cov = {
        "F.Cu": raster_page(0),
        "F.Mask": raster_page(1),
        "F.SilkS": raster_page(2),
        "B.Cu": raster_page(3),
        "B.Mask": raster_page(4),
        "B.SilkS": raster_page(5),
    }
    doc.close()
    try:
        pdf_file.unlink()
        if pdf_path.is_dir():
            pdf_path.rmdir()
    except OSError:
        pass

    return px_w, px_h, mm_per_px, layer_cov


def synthesize_board_textures(
    pcb_path: Path,
    out_dir: Path,
    bbox_mm: list[float],
    kicad_cli: str,
    style: dict[str, str],
    max_dim_px: int = 4096,
    components: np.ndarray | None = None,
    board_y_mm: tuple[float, float] = (0.0, 1.6),
    pcb_ast: list[Any] | None = None,
    raster: tuple | None = None,
) -> dict[str, Any]:
    """Export 6 KiCad layers in one PDF and synthesize front/back PBR texture sets."""
    out_dir.mkdir(parents=True, exist_ok=True)
    if raster is None:
        raster = raster_layers(pcb_path, out_dir, bbox_mm, kicad_cli, max_dim_px)
    px_w, px_h, mm_per_px, layer_cov = raster

    sm = SOLDERMASK_PRESETS.get(style.get("soldermask", "red"), SOLDERMASK_PRESETS["red"])
    fin_col, fin_rough = FINISH_PRESETS.get(style.get("finish", "enig"), FINISH_PRESETS["enig"])
    silk_col = SILK_PRESETS.get(style.get("silkscreen", "white"), SILK_PRESETS["white"])

    # Bake the same fine cast texture used by the ENIG and silk coupons.
    # Downsample in physical units before repeating to avoid aliasing on large PCBs.
    grain, mr = detail_maps("cast")

    def tile(finish):
        period = max(1, round(finish.period / mm_per_px))
        n = min(period, len(grain))
        raw = np.dstack((grain[..., :2], mr[..., 1]))
        data = np.asarray(Image.fromarray(raw).resize((n, n), Image.Resampling.BOX), np.float32)
        data[..., :2] = (data[..., :2] / 127.5 - 1) * finish.strength
        data[..., 2] = (data[..., 2] / mr[..., 1].mean() - 1) * finish.rough
        return data, period

    metal_tile = tile(LIBRARY["enig"]) if style.get("finish", "enig") == "enig" else None
    ink_tile = tile(LIBRARY["white_ink"])

    # Crossed glass bundles aligned to the 0.31x0.29 mm shader weave (used only on bare exposed FR4;
    # soldermask fiberglass telegraphing is computed cleanly in 32-bit float shaders with zero double-weave beating).
    x = np.arange(px_w, dtype=np.float32)[None, :] * (math.tau * mm_per_px / 0.31)
    y = np.arange(px_h, dtype=np.float32)[:, None] * (math.tau * mm_per_px / 0.29)
    files: dict[str, str] = {}
    sigma_cu = 0.023 / mm_per_px
    # Limit peak memory for macro textures. Include the full convolution
    # footprint, derivatives and AA kernel in the overlap between strips.
    overlap = math.ceil(3 * sigma_cu) + 4
    strip_rows = _strip_rows(px_w, overlap)
    for side, prefix in (("top", "F"), ("bot", "B")):
        top = side == "top"
        coverage = (
            contact_coverage(components, bbox_mm, board_y_mm[int(top)], top, (px_w, px_h))
            if components is not None and components.size
            else np.zeros((px_h, px_w), np.float32)
        )
        vias = list(_via_dimples(pcb_ast or [], prefix, layer_cov[f"{prefix}.Mask"], bbox_mm))
        maps = {
            name: np.empty((px_h, px_w, channels), np.uint8)
            for name, channels in (
                ("basecolor", 3),
                ("surface", 4),
                ("normal", 3),
                ("layers", 4),
            )
        }
        def strip(row):
            start = max(0, row - overlap)
            stop = min(px_h, row + strip_rows)
            rows = slice(start, stop + overlap)
            C, O, ink = (
                layer_cov[f"{prefix}.{layer}"][rows].astype(np.float32) / 255
                for layer in ("Cu", "Mask", "SilkS")
            )
            S = ink * (1 - O)
            gold = C * O
            masked_cu = C * (1 - O)
            masked_fr4 = (1 - C) * (1 - O)
            exposed_fr4 = O * (1 - C)
            weave = 0.55 * np.cos(x) + 0.45 * np.cos(y[rows]) + 0.32 * np.sin(0.5 * x) * np.sin(0.5 * y[rows])
            weave *= np.clip(2 - mm_per_px / 0.05, 0, 1)
            bare_fibers = weave * exposed_fr4
            support = C.copy() if vias else C
            dimple = _meniscus(vias, start, C.shape, mm_per_px, support) * (1 - O)
            silk = _gaussian_blur_2d(S, 0.012 / mm_per_px)
            ink_shadow = np.maximum(0, silk - S)
            base = (
                masked_fr4[..., None] * np.array(sm["fr4"], dtype=np.float32)
                + masked_cu[..., None] * np.array(sm["cu"], dtype=np.float32)
                + (exposed_fr4 + 0.27 * bare_fibers)[..., None]
                * np.array(EXPOSED_FR4_LIN, dtype=np.float32)
                + gold[..., None] * np.array(fin_col, dtype=np.float32)
            )
            base = base * (1 - S[..., None]) + S[..., None] * np.array(silk_col, dtype=np.float32)
            base *= (1 - 0.30 * coverage[rows] - 0.45 * ink_shadow)[..., None]
            base *= (1 - 9 * np.maximum(dimple, 0))[..., None]

            rough = (
                masked_fr4 * sm["rough_fr4"]
                + masked_cu * sm["rough_cu"]
                + exposed_fr4 * 0.71
                + 0.025 * bare_fibers
                + gold * fin_rough
            )
            rough = rough * (1 - S) + S * LIBRARY["white_ink"].rough
            coat = (
                masked_fr4 * sm["coat_fr4"]
                + masked_cu * sm["coat_cu"]
                + 0.04 * exposed_fr4
            ) * (1 - S)
            coat_rough = 0.25 if style.get("soldermask") == "matte_black" else 0.085
            coat_rough = (coat_rough + 0.020 * masked_fr4) * (1 - S) + 0.20 * S
            coat_rough += (0.48 - coat_rough) * exposed_fr4

            # Keep 8-bit normal map free of sub-LSB micro-noise (which quantizes into flat-shaded
            # "galvanized" islands); fine FR4 fiberglass weave + epoxy grit run in 32-bit float shaders.
            copper = 0.034 * _gaussian_blur_2d(support, sigma_cu)
            relief = (
                0.0014 * bare_fibers
                - dimple
                + copper
                - 0.019 * _gaussian_blur_2d(O, 0.012 / mm_per_px)
                + 0.025 * silk
            )
            dy, dx = np.gradient(relief, mm_per_px)
            for detail, mask in ((metal_tile, gold), (ink_tile, S)):
                if detail is None or not mask.any():
                    continue
                data, period = detail
                iy = (np.arange(start, start + len(C)) % period) * len(data) // period
                ix = (np.arange(px_w) % period) * len(data) // period
                patch = data[iy[:, None], ix]
                dx -= patch[..., 0] * mask
                dy -= patch[..., 1] * mask
                rough += patch[..., 2] * mask
            normal = np.stack([-dx, -dy, np.ones_like(dx)], axis=-1)
            normal /= np.sqrt(1 + dx * dx + dy * dy)[..., None]
            # Toksvig: the loss in length of a filtered unit normal estimates
            # unresolved slope variance. Broaden both GGX lobes in alpha^2.
            length_sq = sum(_gaussian_blur_2d(n, 0.85) ** 2 for n in normal.transpose(2, 0, 1))
            variance = np.clip(0.5 * (1 - length_sq), 0, 0.025)
            # A resolved slope is geometry, not microfacet noise. Cap the
            # broadening separately for the base and the polished lacquer.
            rough = (rough**4 + np.minimum(variance, 0.0025)) ** 0.25
            coat_rough = (coat_rough**4 + np.minimum(variance * 0.04, 0.00032)) ** 0.25
            # The Hessian determinant vanishes along a straight bevel, even
            # on a diagonal. Broaden only where both slopes turn within a
            # couple of texels. Use copper alone to leave raised ink intact.
            cy, cx = np.gradient(copper, mm_per_px)
            cyy, cyx = np.gradient(cy)
            bend = np.abs(cyy * np.gradient(cx, axis=1) - cyx**2)
            corner = np.clip((bend - 0.004) / 0.016, 0, 1) * (1 - O) * (1 - S)
            coat_rough += 0.09 * corner
            rough += 0.04 * corner
            surface = np.stack([rough, gold * (1 - S), coat, coat_rough], axis=-1)
            layers = np.stack([C, O, S, 1 - coverage[rows]], axis=-1)
            for name, data in (
                ("basecolor", _linear_to_srgb(base)),
                ("normal", normal * 0.5 + 0.5),
                ("surface", surface),
                ("layers", layers),
            ):
                maps[name][row:stop] = np.rint(np.clip(data[row - start : stop - start], 0, 1) * 255)
        def save(item):
            name, pixels = item
            Image.fromarray(pixels).save(out_dir / files[f"{side}_{name}"], compress_level=1)

        for name in maps:
            files[f"{side}_{name}"] = f"{side}_{name}.png"

        # NumPy releases the GIL for these kernels. Each strip reads a halo
        # from the immutable raster and writes disjoint output rows.
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(strip, range(0, px_h, strip_rows)))
            list(pool.map(save, maps.items()))


    return {
        "width_px": px_w,
        "height_px": px_h,
        "mm_per_px": round(mm_per_px, 6),
        "style": style,
        "files": files,
    }
