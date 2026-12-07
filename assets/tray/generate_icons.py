#!/usr/bin/env python3
"""Generate unified, pixel-snapped Backplane system tray icons, true multi-size ICOs, and visual contact sheets.

Design:
  Three bold, non-overlapping isometric boards (vertical-sided parallelograms stepping up-right)
  filling ~14x13px of a 16px canvas (~88% fill). Vertical edges are snapped to exact integer pixels
  at EVERY size (16, 20, 22, 24, 32, 36, 44, 64) so 2x (32/44) is literally 1x (16/22) doubled
  with zero vertical semi-transparent fringe.
"""
from __future__ import annotations

import argparse
import io
import struct
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

SIZES = [16, 20, 22, 24, 32, 36, 44, 64]
STATES = ["idle", "working", "needs-you", "error"]
THEMES = ["dark", "light", "template"]

MARK_COLORS = {
    "dark": (0xE6, 0xE9, 0xDE),      # #e6e9de on dark bar
    "light": (0x11, 0x14, 0x10),     # #111410 on light bar
    "template": (0x00, 0x00, 0x00),  # macOS template black (alpha-driven)
}

BADGE_COLORS = {
    "working": {
        "dark": (0x22, 0xC5, 0x5E),   # emerald-500
        "light": (0x15, 0x80, 0x3D),  # emerald-700
        "template": (0x00, 0x00, 0x00),
    },
    "needs-you": {
        "dark": (0xF5, 0x9E, 0x0B),   # amber-500
        "light": (0xD9, 0x77, 0x06),  # amber-600
        "template": (0x00, 0x00, 0x00),
    },
    "error": {
        "dark": (0xEF, 0x44, 0x44),   # red-500
        "light": (0xDC, 0x26, 0x26),  # red-600
        "template": (0x00, 0x00, 0x00),
    },
}

# Exact integer column geometry per size: (x_margin, board_w, gap_w, board_h, step_y, slant_dy, top_y_rightmost)
# Guaranteed:
#   32 = exact 2x of 16
#   44 = exact 2x of 22
#   64 = exact 4x of 16
#   36 = exact 2x of 18 (between 16 and 20)
# Vertical edges are exact integer pixel boundaries -> ZERO vertical semi-transparent fringe!
LAYOUT = {
    # size: (x0, bw, gap, bh, step_y, slant_dy, y_top_b2)
    16: (1,  4, 1,  8, 2, 1, 1),   # x: [1..5], [6..10], [11..15] -> 14x13px fill!
    20: (1,  5, 1, 10, 2, 1, 2),   # x: [1..6], [7..12], [13..18] -> 17x15px fill
    22: (2,  5, 2, 11, 2, 2, 2),   # x: [2..7], [9..14], [16..21] -> 19x17px fill
    24: (2,  6, 1, 12, 3, 2, 2),   # x: [2..8], [9..15], [16..22] -> 20x20px fill
    32: (2,  8, 2, 16, 4, 2, 2),   # EXACT 2x of 16!
    36: (3,  8, 3, 18, 4, 3, 3),   # 30x29px fill
    44: (4, 10, 4, 22, 4, 4, 4),   # EXACT 2x of 22!
    64: (4, 16, 4, 32, 8, 4, 4),   # EXACT 4x of 16!
}


def draw_mark(size: int, color: tuple[int, int, int], alpha: int) -> Image.Image:
    """Render the unified 3-board isometric Backplane stack with exact integer vertical edges."""
    x0, bw, gap, bh, step_y, slant_dy, y_top_b2 = LAYOUT[size]
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    px = out.load()
    r, g, b = color
    hard = size <= 24

    # Draw 3 non-overlapping boards stepping DOWN-and-right (matching assets/web/favicon.svg):
    # idx=0 (leftmost/back, HIGHEST), idx=1 (middle), idx=2 (rightmost/front, LOWEST).
    # This eliminates the "signal bars" illusion AND leaves both top-right and bottom-left
    # corners naturally open for badges with near-zero mark clipping!
    for idx in range(3):
        bx0 = x0 + idx * (bw + gap)
        bx1 = bx0 + bw  # exact integer vertical bounds -> 0 horizontal AA fringe!
        # Top-left y of this board: leftmost highest, stepping down-right
        by_top = y_top_b2 + idx * step_y

        for x in range(bx0, bx1):
            # Fraction across this board's width for the isometric down-right slant
            # Using column-center sampling (4 sub-rows per pixel) so vertical edges stay 100% crisp
            # while diagonal top/bottom edges are clean at 32px+ and pixel-snapped at <=24px.
            frac = (x - bx0 + 0.5) / bw
            y_start = by_top + frac * slant_dy
            y_end = y_start + bh

            for y in range(size):
                if hard:
                    # Pixel-center test: crisp 0/255 alpha at 16..24px
                    yc = y + 0.5
                    if y_start <= yc < y_end:
                        px[x, y] = (r, g, b, alpha)
                else:
                    # Exact vertical coverage of [y, y+1] intersected with [y_start, y_end]
                    lo = max(float(y), y_start)
                    hi = min(float(y + 1), y_end)
                    cov = max(0.0, hi - lo)
                    if cov > 0.0:
                        a = int(round(cov * alpha))
                        if a > 0:
                            px[x, y] = (r, g, b, a)
    return out


def clear_circle_clean(img: Image.Image, cx: float, cy: float, radius: float, soft: bool) -> None:
    """Carve a clean circular cutout halo around a badge."""
    w, h = img.size
    px = img.load()
    for y in range(h):
        for x in range(w):
            if px[x, y][3] == 0:
                continue
            if not soft:
                dx = (x + 0.5) - cx
                dy = (y + 0.5) - cy
                if dx * dx + dy * dy <= radius * radius:
                    px[x, y] = (0, 0, 0, 0)
            else:
                hits = 0
                for sy in (0.125, 0.375, 0.625, 0.875):
                    for sx in (0.125, 0.375, 0.625, 0.875):
                        dx = (x + sx) - cx
                        dy = (y + sy) - cy
                        if dx * dx + dy * dy <= radius * radius:
                            hits += 1
                if hits == 16:
                    px[x, y] = (0, 0, 0, 0)
                elif hits > 0:
                    r, g, b, a = px[x, y]
                    na = (a * (16 - hits)) // 16
                    px[x, y] = (r, g, b, na) if na > 0 else (0, 0, 0, 0)


def prune_tiny_fragments(img: Image.Image, min_pixels: int) -> None:
    """Remove any tiny disconnected orphan fragments left after badge cutout."""
    w, h = img.size
    px = img.load()
    visited = [[False] * w for _ in range(h)]
    for y in range(h):
        for x in range(w):
            if visited[y][x] or px[x, y][3] == 0:
                continue
            comp = []
            stack = [(x, y)]
            visited[y][x] = True
            while stack:
                cx, cy = stack.pop()
                comp.append((cx, cy))
                for nx, ny in ((cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)):
                    if 0 <= nx < w and 0 <= ny < h and not visited[ny][nx] and px[nx, ny][3] > 0:
                        visited[ny][nx] = True
                        stack.append((nx, ny))
            if len(comp) < min_pixels:
                for cx, cy in comp:
                    px[cx, cy] = (0, 0, 0, 0)


def draw_filled_circle(img: Image.Image, cx: float, cy: float, radius: float, rgba: tuple[int, int, int, int]) -> None:
    w, h = img.size
    px = img.load()
    r, g, b, a = rgba
    for y in range(h):
        for x in range(w):
            hits = 0
            for sy in (0.125, 0.375, 0.625, 0.875):
                for sx in (0.125, 0.375, 0.625, 0.875):
                    dx = (x + sx) - cx
                    dy = (y + sy) - cy
                    if dx * dx + dy * dy <= radius * radius:
                        hits += 1
            if hits > 0:
                cov = (hits * a) // 16
                if w <= 24:
                    cov = a if hits >= 8 else 0
                if cov > 0:
                    px[x, y] = (r, g, b, cov)


def draw_ring_badge(img: Image.Image, size: int, color: tuple[int, int, int]) -> None:
    """Working state: bottom-left crisp hollow ring in the open space under Board 0."""
    if size <= 24:
        ring_specs = {
            16: (0, 10, [
                ".####.",
                "##..##",
                "#....#",
                "#....#",
                "##..##",
                ".####.",
            ], 3.0, 13.0, 3.8),
            20: (0, 13, [
                "..###..",
                ".##.##.",
                "##...##",
                "#.....#",
                "##...##",
                ".##.##.",
                "..###..",
            ], 3.5, 16.5, 4.4),
            22: (0, 14, [
                "..####..",
                ".######.",
                "##....##",
                "##....##",
                "##....##",
                "##....##",
                ".######.",
                "..####..",
            ], 4.0, 18.0, 4.9),
            24: (0, 16, [
                "..####..",
                ".######.",
                "##....##",
                "##....##",
                "##....##",
                "##....##",
                ".######.",
                "..####..",
            ], 4.0, 20.0, 5.0),
        }
        ox, oy, grid, cx, cy, hr = ring_specs[size]
        clear_circle_clean(img, cx, cy, hr, soft=False)
        prune_tiny_fragments(img, min_pixels=4)
        px = img.load()
        r, g, b = color
        for dy, row in enumerate(grid):
            for dx, ch in enumerate(row):
                if ch == "#":
                    px[ox + dx, oy + dy] = (r, g, b, 255)
        return

    outer_r = size * 0.195
    stroke = max(2.0, size * 0.072)
    inner_r = max(1.5, outer_r - stroke)
    halo = 2.0 if size <= 44 else 2.5
    cx = outer_r + 0.5
    cy = size - outer_r - 0.5

    clear_circle_clean(img, cx, cy, outer_r + halo, soft=True)
    prune_tiny_fragments(img, min_pixels=max(8, (size // 16) * 8))
    w, h = img.size
    px = img.load()
    r, g, b = color
    for y in range(h):
        for x in range(w):
            hits = 0
            for sy in (0.125, 0.375, 0.625, 0.875):
                for sx in (0.125, 0.375, 0.625, 0.875):
                    dx = (x + sx) - cx
                    dy = (y + sy) - cy
                    d2 = dx * dx + dy * dy
                    if inner_r * inner_r <= d2 <= outer_r * outer_r:
                        hits += 1
            if hits > 0:
                px[x, y] = (r, g, b, (hits * 255) // 16)


def draw_needs_you_badge(img: Image.Image, size: int, color: tuple[int, int, int]) -> None:
    """Needs-You state: top-right solid filled circle pushed cleanly into the corner with tight halo."""
    if size <= 24:
        dot_specs = {
            16: (11, 0, [
                ".###.",
                "#####",
                "#####",
                "#####",
                ".###.",
            ], 13.5, 2.5, 3.3),   # tight ~1px halo: cleanly arcs top of Board 3 without splitting it!
            20: (14, 0, [
                ".####.",
                "######",
                "######",
                "######",
                "######",
                ".####.",
            ], 17.0, 3.0, 3.9),
            22: (16, 0, [
                ".####.",
                "######",
                "######",
                "######",
                "######",
                ".####.",
            ], 19.0, 3.0, 4.0),   # pushed into corner, 1px halo -> Board 3 stays one solid unbroken shape!
            24: (18, 0, [
                ".####.",
                "######",
                "######",
                "######",
                "######",
                ".####.",
            ], 21.0, 3.0, 4.1),
        }
        ox, oy, grid, cx, cy, hr = dot_specs[size]
        clear_circle_clean(img, cx, cy, hr, soft=False)
        prune_tiny_fragments(img, min_pixels=4)
        px = img.load()
        r, g, b = color
        for dy, row in enumerate(grid):
            for dx, ch in enumerate(row):
                if ch == "#":
                    px[ox + dx, oy + dy] = (r, g, b, 255)
        return

    # At 32/36/44/64: exact proportional corner placement + tight 2px halo so Board 3 arcs cleanly with zero fragments
    radius = size * 0.145
    halo = 2.0 if size <= 44 else 2.5
    cx = size - radius - 0.5
    cy = radius + 0.5
    clear_circle_clean(img, cx, cy, radius + halo, soft=True)
    prune_tiny_fragments(img, min_pixels=max(10, (size // 16) * 10))
    draw_filled_circle(img, cx, cy, radius, (*color, 255))


def draw_error_badge(img: Image.Image, size: int, color: tuple[int, int, int], theme: str) -> None:
    """Error state: bottom-left warning triangle with crisp '!' cutout in the open space under Board 0."""
    excl = (255, 255, 255, 255) if theme != "template" else (0, 0, 0, 0)

    if size == 16:
        px = img.load()
        for y in range(8, 16):
            for x in range(0, 8):
                if (7 - x) + (y - 8) >= 4:
                    px[x, y] = (0, 0, 0, 0)
        prune_tiny_fragments(img, min_pixels=4)
        tri16 = [
            "...#...",
            "..###..",
            ".##!##.",
            ".##!##.",
            "###.###",
            "###!###",
            "#######",
        ]
        r, g, b = color
        for dy, row in enumerate(tri16):
            for dx, ch in enumerate(row):
                if ch == "#":
                    px[0 + dx, 9 + dy] = (r, g, b, 255)
                elif ch == "!":
                    px[0 + dx, 9 + dy] = excl
        return

    ss = 4
    w_tri = max(9, int(round(size * 0.42)))
    if w_tri % 2 == 0:
        w_tri += 1
    h_tri = w_tri
    x0 = 0
    y0 = size - h_tri
    halo = 1 if size <= 24 else 2

    cut = Image.new("L", (size * ss, size * ss), 0)
    dc = ImageDraw.Draw(cut)
    apex = ((x0 + w_tri / 2.0) * ss, (y0 - halo) * ss)
    bl = ((x0 - halo) * ss, (y0 + h_tri + halo) * ss)
    br = ((x0 + w_tri + halo) * ss, (y0 + h_tri + halo) * ss)
    dc.polygon([apex, br, bl], fill=255)
    cut_sm = cut.resize((size, size), Image.Resampling.BOX)
    cpx = cut_sm.load()
    px = img.load()
    for y in range(size):
        for x in range(size):
            if cpx[x, y] > 40:
                px[x, y] = (0, 0, 0, 0)
    prune_tiny_fragments(img, min_pixels=4 if size <= 24 else 12)

    tri = Image.new("L", (size * ss, size * ss), 0)
    dt = ImageDraw.Draw(tri)
    t_apex = ((x0 + w_tri / 2.0) * ss, y0 * ss)
    t_bl = (x0 * ss, (y0 + h_tri) * ss)
    t_br = ((x0 + w_tri) * ss, (y0 + h_tri) * ss)
    dt.polygon([t_apex, t_br, t_bl], fill=255)
    tri_sm = tri.resize((size, size), Image.Resampling.BOX)
    tpx = tri_sm.load()
    r, g, b = color
    for y in range(size):
        for x in range(size):
            a = tpx[x, y]
            if size <= 24:
                a = 255 if a >= 110 else 0
            if a > 0:
                px[x, y] = (r, g, b, a)

    cx = x0 + w_tri // 2
    stem_w = max(1, w_tri // 7)
    sx0 = cx - stem_w // 2
    sx1 = sx0 + stem_w
    stem_y0 = y0 + max(2, int(round(h_tri * 0.30)))
    stem_y1 = y0 + max(stem_y0 - y0 + 2, int(round(h_tri * 0.66)))
    dot_y0 = y0 + min(h_tri - 2, int(round(h_tri * 0.76)))
    dot_y1 = min(y0 + h_tri - 1, dot_y0 + max(1, stem_w))
    for y in range(stem_y0, stem_y1):
        for x in range(sx0, sx1):
            px[x, y] = excl
    for y in range(dot_y0, dot_y1):
        for x in range(sx0, sx1):
            px[x, y] = excl


def render_icon(state: str, theme: str, size: int) -> Image.Image:
    mark_alpha = 155 if state == "error" else 255
    img = draw_mark(size, MARK_COLORS[theme], mark_alpha)
    if state == "working":
        draw_ring_badge(img, size, BADGE_COLORS["working"][theme])
    elif state == "needs-you":
        draw_needs_you_badge(img, size, BADGE_COLORS["needs-you"][theme])
    elif state == "error":
        draw_error_badge(img, size, BADGE_COLORS["error"][theme], theme)
    return img


def write_multi_ico(out_path: Path, png_paths: list[Path]) -> None:
    """Write a genuine multi-resolution ICO file (ICONDIR + N PNG-encoded ICONDIRENTRY records)."""
    entries: list[tuple[int, int, bytes]] = []
    for p in png_paths:
        raw = p.read_bytes()
        im = Image.open(io.BytesIO(raw))
        entries.append((im.width, im.height, raw))

    count = len(entries)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    dir_bytes = bytearray()
    payloads = bytearray()
    for w, h, raw in entries:
        bw = 0 if w >= 256 else w
        bh = 0 if h >= 256 else h
        dir_bytes += struct.pack("<BBBBHHII", bw, bh, 0, 0, 1, 32, len(raw), offset)
        payloads += raw
        offset += len(raw)

    out_path.write_bytes(header + bytes(dir_bytes) + bytes(payloads))


def read_ico_entries(ico_path: Path) -> list[tuple[int, Image.Image]]:
    """Decode every image entry directly from a shipped .ico file."""
    data = ico_path.read_bytes()
    reserved, ico_type, count = struct.unpack_from("<HHH", data, 0)
    assert reserved == 0 and ico_type == 1, f"invalid ICO header in {ico_path}"
    out = []
    for i in range(count):
        bw, bh, _cc, _res, _pl, _bpp, size, offset = struct.unpack_from("<BBBBHHII", data, 6 + i * 16)
        w = 256 if bw == 0 else bw
        im = Image.open(io.BytesIO(data[offset : offset + size])).convert("RGBA")
        assert im.width == w, f"ICO entry mismatch: header {w} vs image {im.width}"
        out.append((w, im))
    return out


def _load_font(size: int) -> ImageFont.ImageFont:
    for p in (
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ):
        if Path(p).exists():
            return ImageFont.truetype(p, size)
    return ImageFont.load_default()


def render_contact_sheet(out_path: Path, icons_dir: Path) -> None:
    """Render a visual contact sheet from the exact shipped PNG and .ico bytes."""
    sheet_sizes = [16, 20, 22, 24, 32, 44, 64]
    w, h = 1560, 1520
    canvas = Image.new("RGBA", (w, h), (0x14, 0x16, 0x13, 255))
    d = ImageDraw.Draw(canvas)
    f_title = _load_font(16)
    f_sub = _load_font(12)
    f_lbl = _load_font(11)

    def composite(bg: tuple[int, int, int], icon: Image.Image, x: int, y: int, scale: int = 1) -> None:
        if scale > 1:
            icon = icon.resize((icon.width * scale, icon.height * scale), Image.Resampling.NEAREST)
        tile = Image.new("RGBA", icon.size, (*bg, 255))
        tile.alpha_composite(icon)
        canvas.paste(tile, (x, y))

    def tint_template(tmpl: Image.Image, tint_rgb: tuple[int, int, int]) -> Image.Image:
        out = Image.new("RGBA", tmpl.size, (0, 0, 0, 0))
        sp = tmpl.load()
        dp = out.load()
        tr, tg, tb = tint_rgb
        for y in range(tmpl.height):
            for x in range(tmpl.width):
                a = sp[x, y][3]
                if a > 0:
                    dp[x, y] = (tr, tg, tb, a)
        return out

    d.text((24, 14), "BACKPLANE SYSTEM TRAY ICONS -- PIXEL-SNAPPED 3-BOARD STACK (1x->2x IDENTICAL)", fill=(235, 238, 228, 255), font=f_title)
    d.text((24, 38), "14x13px fill @ 16px | Zero vertical fringe @ 32/44px | Clean badge arcs (zero fragments) | Verified 4-entry .ico | macOS template + adaptive badges", fill=(165, 170, 160, 255), font=f_sub)

    for t_idx, (theme, bg, fg) in enumerate([
        ("dark", (0x1C, 0x1E, 0x1A), (225, 230, 220, 255)),
        ("light", (0xF3, 0xF4, 0xF6), (25, 28, 24, 255)),
    ]):
        bx = 24 + t_idx * 760
        by = 68
        d.rectangle([bx, by, bx + 736, by + 404], fill=(*bg, 255), outline=(90, 95, 88, 255))
        d.text((bx + 14, by + 10), f"{theme.upper()} BAR -- NATIVE 1x PIXELS", fill=fg, font=f_sub)
        col_x = [110, 175, 245, 320, 405, 505, 625]
        for sz, cx in zip(sheet_sizes, col_x):
            d.text((bx + cx, by + 34), f"{sz}px", fill=fg, font=f_lbl)
        for s_idx, state in enumerate(STATES):
            ry = by + 72 + s_idx * 80
            d.text((bx + 14, ry + 22), state, fill=fg, font=f_lbl)
            for sz, cx in zip(sheet_sizes, col_x):
                im = Image.open(icons_dir / f"{state}-{theme}-{sz}.png").convert("RGBA")
                composite(bg, im, bx + cx, ry + (64 - sz) // 2, scale=1)

    zy = 496
    d.text((24, zy), "6x NEAREST-NEIGHBOR PIXEL INSPECTION (16px = 96px, 22px = 132px) -- ZERO RESAMPLING BLUR", fill=(235, 238, 228, 255), font=f_sub)
    for t_idx, (theme, bg, fg) in enumerate([
        ("dark", (0x1C, 0x1E, 0x1A), (225, 230, 220, 255)),
        ("light", (0xF3, 0xF4, 0xF6), (25, 28, 24, 255)),
    ]):
        bx = 24 + t_idx * 760
        by = zy + 24
        d.rectangle([bx, by, bx + 736, by + 324], fill=(*bg, 255), outline=(90, 95, 88, 255))
        d.text((bx + 14, by + 10), f"{theme.upper()} BAR -- 16px @ 6x (top) & 22px @ 6x (bottom)", fill=fg, font=f_lbl)
        for s_idx, state in enumerate(STATES):
            cx = bx + 28 + s_idx * 176
            d.text((cx, by + 32), state, fill=fg, font=f_lbl)
            im16 = Image.open(icons_dir / f"{state}-{theme}-16.png").convert("RGBA")
            composite(bg, im16, cx, by + 52, scale=6)
            im22 = Image.open(icons_dir / f"{state}-{theme}-22.png").convert("RGBA")
            composite(bg, im22, cx, by + 166, scale=6)

    gy = 868
    d.text((24, gy), "GREYSCALE SHAPE/BADGE CHECK (22px @ 5x) & DECODED WINDOWS .ICO (4 ENTRIES: 16/20/24/32px)", fill=(235, 238, 228, 255), font=f_sub)

    d.rectangle([24, gy + 24, 760, gy + 364], fill=(0x20, 0x22, 0x1E, 255), outline=(90, 95, 88, 255))
    d.text((38, gy + 34), "PURE GREYSCALE (distinguishable by shape, position & opacity alone)", fill=(225, 230, 220, 255), font=f_lbl)
    for r_idx, (theme, bg) in enumerate([("dark", (0x1C, 0x1E, 0x1A)), ("light", (0xF3, 0xF4, 0xF6))]):
        ry = gy + 64 + r_idx * 144
        d.rectangle([38, ry, 744, ry + 130], fill=(*bg, 255))
        for s_idx, state in enumerate(STATES):
            im = Image.open(icons_dir / f"{state}-{theme}-22.png").convert("RGBA")
            tile = Image.new("RGBA", im.size, (*bg, 255))
            tile.alpha_composite(im)
            gray = tile.convert("L").convert("RGBA").resize((22 * 5, 22 * 5), Image.Resampling.NEAREST)
            canvas.paste(gray, (56 + s_idx * 168, ry + 10))

    d.rectangle([784, gy + 24, 1520, gy + 364], fill=(0x20, 0x22, 0x1E, 255), outline=(90, 95, 88, 255))
    d.text((798, gy + 34), "DECODED FROM SHIPPED .ICO FILES (ICONDIR count=4: 16/20/24/32px)", fill=(225, 230, 220, 255), font=f_lbl)
    for r_idx, (theme, bg, fg, label) in enumerate([
        ("dark", (0x20, 0x20, 0x20), (235, 235, 235, 255), "Win11 Dark Taskbar (#202020) -- decoded <state>-dark.ico"),
        ("light", (0xF3, 0xF3, 0xF3), (24, 24, 24, 255), "Win11 Light Taskbar (#F3F3F3) -- decoded <state>-light.ico"),
    ]):
        ry = gy + 64 + r_idx * 144
        d.rectangle([798, ry, 1506, ry + 130], fill=(*bg, 255))
        d.text((810, ry + 8), label, fill=fg, font=f_lbl)
        for s_idx, state in enumerate(STATES):
            cx = 810 + s_idx * 172
            ico_entries = read_ico_entries(icons_dir / f"{state}-{theme}.ico")
            assert [sz for sz, _ in ico_entries] == [16, 20, 24, 32]
            d.text((cx, ry + 30), f"{state} ({len(ico_entries)}x)", fill=fg, font=f_lbl)
            ox = cx
            for sz, im in ico_entries:
                composite(bg, im, ox, ry + 56 + (32 - sz) // 2, scale=1)
                ox += sz + 8

    my = 1260
    d.text((24, my), "MACOS SHIPPED MENU BAR SET (Idle: template-22/44 setTemplate:YES | Working/Needs-You/Error: adaptive dark/light-22/44 preserving badge color)", fill=(235, 238, 228, 255), font=f_sub)
    for t_idx, (theme, bg, fg, tint, label) in enumerate([
        ("dark", (0x26, 0x29, 0x2C), (235, 238, 240, 255), (255, 255, 255), "macOS Dark Menu Bar (Idle=template tinted white, Badges=dark-22/44)"),
        ("light", (0xE6, 0xE8, 0xEC), (20, 22, 24, 255), (0, 0, 0), "macOS Light Menu Bar (Idle=template tinted black, Badges=light-22/44)"),
    ]):
        bx = 24 + t_idx * 760
        by = my + 24
        d.rectangle([bx, by, bx + 736, by + 210], fill=(*bg, 255), outline=(90, 95, 88, 255))
        d.text((bx + 14, by + 10), label, fill=fg, font=f_lbl)
        for s_idx, state in enumerate(STATES):
            cx = bx + 28 + s_idx * 176
            d.text((cx, by + 34), f"{state} (1x / 2x)", fill=fg, font=f_lbl)
            if state == "idle":
                im22 = tint_template(Image.open(icons_dir / "idle-template-22.png").convert("RGBA"), tint)
                im44 = tint_template(Image.open(icons_dir / "idle-template-44.png").convert("RGBA"), tint)
            else:
                im22 = Image.open(icons_dir / f"{state}-{theme}-22.png").convert("RGBA")
                im44 = Image.open(icons_dir / f"{state}-{theme}-44.png").convert("RGBA")
            composite(bg, im22, cx, by + 76, scale=1)
            composite(bg, im44, cx + 38, by + 65, scale=1)
            composite(bg, im22, cx + 96, by + 65, scale=2)
            d.text((cx, by + 132), "22  44  22x2", fill=fg, font=f_lbl)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(out_path)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent), help="Directory for tray PNGs")
    ap.add_argument("--sheet", default="", help="Optional path for visual contact sheet PNG")
    args = ap.parse_args()

    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)

    count = 0
    for state in STATES:
        for theme in THEMES:
            for sz in SIZES:
                img = render_icon(state, theme, sz)
                img.save(out_dir / f"{state}-{theme}-{sz}.png", optimize=True)
                count += 1

    for state in STATES:
        for theme in ("dark", "light"):
            ico_path = out_dir / f"{state}-{theme}.ico"
            write_multi_ico(ico_path, [out_dir / f"{state}-{theme}-{sz}.png" for sz in (16, 20, 24, 32)])
            decoded = read_ico_entries(ico_path)
            assert [sz for sz, _ in decoded] == [16, 20, 24, 32], f"ICO verify failed for {ico_path}"

    print(f"Generated {count} PNGs + 8 verified 4-entry ICOs in {out_dir}")
    if args.sheet:
        render_contact_sheet(Path(args.sheet), out_dir)
        print(f"Wrote contact sheet: {args.sheet}")


if __name__ == "__main__":
    main()
