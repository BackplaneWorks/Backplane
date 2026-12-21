"""Optional bottom-left Backplane editorial watermark for sexcrandr renders.

Renders the bundled vector Backplane logo + horizontal wordmark alongside
normal Roboto metadata (board/filename, renderer technology, resolution, shot,
and board specs) with a soft drop shadow directly onto the exported PNG.
"""

from __future__ import annotations

import argparse
import json
import platform
from pathlib import Path
from typing import Any

import pymupdf
from PIL import Image, ImageDraw, ImageFilter, ImageFont

_PKG_DIR = Path(__file__).resolve().parent
_LOCKUP_SVG = _PKG_DIR / "assets" / "backplane-lockup-horizontal.svg"
_ROBOTO_ASSETS_TTF = _PKG_DIR / "assets" / "Roboto.ttf"
_ROBOTO_TTF = _PKG_DIR / "web_viewer" / "fonts" / "Roboto.ttf"


def _rasterize_lockup(target_height_px: int) -> Image.Image:
    """Rasterize the bundled vector Backplane lockup SVG at exact crisp pixel height."""
    doc = pymupdf.open(str(_LOCKUP_SVG))
    try:
        page = doc[0]
        rect = page.rect
        zoom = max(0.25, float(target_height_px) / max(rect.height, 1.0))
        pix = page.get_pixmap(matrix=pymupdf.Matrix(zoom, zoom), alpha=True)
        img = Image.frombytes("RGBA", (pix.width, pix.height), pix.samples)
    finally:
        doc.close()
    # Trim any transparent outer padding so the left edge aligns cleanly with the text below.
    bbox = img.getbbox()
    return img.crop(bbox) if bbox else img


def _load_roboto(size_px: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    for candidate in (_ROBOTO_ASSETS_TTF, _ROBOTO_TTF):
        if candidate.is_file():
            return ImageFont.truetype(str(candidate), size=max(8, size_px))
    return ImageFont.load_default()


def _default_gpu_api() -> str:
    sys_name = platform.system()
    if sys_name == "Darwin":
        return "Metal"
    if sys_name == "Windows":
        return "D3D12"
    return "Vulkan"


def format_renderer_label(backend: str, samples: int | None = None, gpu_api: str | None = None) -> str:
    """Format a clean human-readable renderer technology string."""
    b = backend.lower().strip()
    if b in ("wgpu-pt", "pathtrace", "wgpu-pathtrace"):
        api = gpu_api or _default_gpu_api()
        spp = f", {samples} spp" if samples else ""
        return f"wgpu Path Tracer + OIDN ({api}{spp})"
    if b == "wgpu":
        api = gpu_api or _default_gpu_api()
        spp = f", {samples} spp" if samples else ""
        return f"wgpu Deferred ({api}{spp})"
    if b in ("filament", "native"):
        api = gpu_api or _default_gpu_api()
        spp = f", {samples} spp" if samples else ""
        return f"Google Filament ({api}{spp})"
    if b == "webgpu":
        return "Three.js (WebGPU)"
    if b in ("web", "webgl", "webgl2"):
        api = gpu_api or "WebGL2"
        return f"Three.js ({api})"
    return backend


def metadata_from_scene(scene_json: Path | str | None) -> dict[str, Any]:
    """Extract board filename, layer count, and board dimensions from scene.json."""
    if not scene_json:
        return {}
    p = Path(scene_json)
    if not p.is_file():
        return {}
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    out: dict[str, Any] = {}
    pcb_file = data.get("pcb_file")
    if pcb_file:
        out["board_name"] = Path(str(pcb_file)).name
    if data.get("layer_count"):
        out["layer_count"] = int(data["layer_count"])
    size_mm = data.get("board_size_mm")
    if isinstance(size_mm, list) and len(size_mm) == 2:
        out["board_size_mm"] = (float(size_mm[0]), float(size_mm[1]))
    return out


def apply_watermark(
    png_path: Path | str,
    *,
    out_path: Path | str | None = None,
    board_name: str | None = None,
    renderer: str = "Google Filament (Vulkan)",
    shot: str | None = None,
    layer_count: int | None = None,
    board_size_mm: tuple[float, float] | None = None,
    scene_json: Path | str | None = None,
    opacity: float = 0.90,
) -> Path:
    """Composite the Backplane logo + wordmark and Roboto metadata in the bottom-left corner."""
    src = Path(png_path)
    dst = Path(out_path) if out_path else src

    meta = metadata_from_scene(scene_json)
    board_label = board_name or meta.get("board_name") or src.stem
    layers = layer_count if layer_count is not None else meta.get("layer_count")
    size_mm = board_size_mm if board_size_mm is not None else meta.get("board_size_mm")

    with Image.open(src) as im:
        orig_mode = im.mode
        base = im.convert("RGBA")

    w, h = base.size
    scale = max(0.75, min(w, h) / 1080.0)
    pad_x = max(16, round(38 * scale))
    pad_y = max(14, round(32 * scale))

    # Build crisp vector Backplane logo + wordmark lockup
    lockup_h = max(14, round(26 * scale))
    lockup = _rasterize_lockup(lockup_h)
    # Apply subtle master opacity to the lockup
    r_ch, g_ch, b_ch, a_ch = lockup.split()
    a_ch = a_ch.point(lambda v: round(v * max(0.0, min(1.0, opacity))))
    lockup = Image.merge("RGBA", (r_ch, g_ch, b_ch, a_ch))

    # Build clean normal Roboto metadata lines
    font_primary = _load_roboto(round(15.5 * scale))
    font_secondary = _load_roboto(round(13.0 * scale))

    line1 = str(board_label)
    parts = [renderer, f"{w}×{h}"]
    if shot:
        parts.append(shot.replace("_", " ").title())
    if layers and size_mm:
        parts.append(f"{layers}L {size_mm[0]:.1f}×{size_mm[1]:.1f} mm")
    elif size_mm:
        parts.append(f"{size_mm[0]:.1f}×{size_mm[1]:.1f} mm")
    line2 = "  ·  ".join(parts)

    # Measure text blocks accurately
    probe = ImageDraw.Draw(Image.new("RGBA", (8, 8), (0, 0, 0, 0)))
    b1 = probe.textbbox((0, 0), line1, font=font_primary)
    b2 = probe.textbbox((0, 0), line2, font=font_secondary)
    h1 = b1[3] - b1[1]
    h2 = b2[3] - b2[1]

    gap_lockup_to_text = max(6, round(10 * scale))
    gap_lines = max(3, round(5 * scale))
    total_h = lockup.height + gap_lockup_to_text + h1 + gap_lines + h2

    top_y = h - pad_y - total_h
    x0 = pad_x

    # Render foreground (logo + normal Roboto text) onto a transparent overlay layer
    fg = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    fg.alpha_composite(lockup, (x0, top_y))

    draw = ImageDraw.Draw(fg)
    y1 = top_y + lockup.height + gap_lockup_to_text - b1[1]
    y2 = top_y + lockup.height + gap_lockup_to_text + h1 + gap_lines - b2[1]
    a1 = round(255 * max(0.0, min(1.0, opacity * 0.94)))
    a2 = round(255 * max(0.0, min(1.0, opacity * 0.78)))
    draw.text((x0, y1), line1, font=font_primary, fill=(238, 241, 234, a1))
    draw.text((x0, y2), line2, font=font_secondary, fill=(214, 220, 228, a2))

    # Generate soft dark drop shadow from the foreground alpha channel
    shadow_alpha = fg.getchannel("A").point(lambda v: round(v * 0.78))
    shadow = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    shadow.putalpha(shadow_alpha)
    blur_radius = max(1.4, 2.8 * scale)
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=blur_radius))

    # Composite offset shadow + crisp foreground onto the render
    sh_dx = 0
    sh_dy = max(1, round(1.8 * scale))
    composed = base.copy()
    composed.alpha_composite(shadow, (sh_dx, sh_dy))
    composed.alpha_composite(fg, (0, 0))

    if orig_mode == "RGB":
        composed.convert("RGB").save(dst, format="PNG")
    else:
        composed.save(dst, format="PNG")
    return dst


def main() -> int:
    ap = argparse.ArgumentParser(description="Apply bottom-left Backplane watermark to a PCB render PNG.")
    ap.add_argument("png", help="Input PNG path")
    ap.add_argument("--out", default=None, help="Output PNG path (defaults to overwriting input)")
    ap.add_argument("--scene", default=None, help="Optional scene.json for board metadata")
    ap.add_argument("--board", default=None, help="Board / filename label override")
    ap.add_argument("--renderer", default="Google Filament (Vulkan)", help="Renderer technology label")
    ap.add_argument("--shot", default=None, help="Camera shot label (e.g. hero, closeup)")
    args = ap.parse_args()
    out = apply_watermark(
        args.png,
        out_path=args.out,
        board_name=args.board,
        renderer=args.renderer,
        shot=args.shot,
        scene_json=args.scene,
    )
    print(f"Watermarked -> {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
