"""Flat package markings. Layout uses millimetres in the footprint's board view."""

from __future__ import annotations

import hashlib
import math
import re
from decimal import Decimal
from functools import lru_cache

import numpy as np
from PIL import Image, ImageDraw, ImageFont

from . import materials


# IEC 60062 unit-as-decimal notation as well as ordinary decimal values.
def _value(value, units, suffix):
    text = re.sub(
        suffix + r"$", "", value.strip().replace(" ", ""), flags=re.IGNORECASE
    )
    if len(text) > 24:
        return None
    match = re.fullmatch(r"(\d*\.?\d*)([a-zA-Zµμ]?)(\d*)", text)
    if not match:
        return None
    whole, unit, fraction = match.groups()
    if (
        unit not in units
        or not (whole + fraction).replace(".", "")
        or (fraction and "." in whole)
    ):
        return None
    return Decimal(whole + ("." + fraction if fraction else "")).scaleb(units[unit])


def _eia(number, places):
    if number is None:
        return None
    if not number:
        return "000"
    if number < 10 or (number < 100 and number % 1):
        code = format(number.normalize(), "f").replace(".", "R").lstrip("0")
        if "R" not in code:
            code += "R"
        return code.ljust(places, "0") if len(code) <= 4 else None
    for digits in (2, 3):
        exponent = number.adjusted() - digits + 1
        mantissa = number.scaleb(-exponent)
        if 0 <= exponent <= 9 and mantissa == int(mantissa):
            return f"{int(mantissa)}{exponent}"
    return None


def resistor_code(value: str) -> str | None:
    value = value.removeprefix("R_").partition("_")[0]
    ohms = _value(
        value,
        {"": 0, "R": 0, "r": 0, "m": -3, "k": 3, "K": 3, "M": 6, "G": 9},
        r"(?:ohms?|Ω|(?<=m)R)",
    )
    return _eia(ohms, 4 if ohms is not None and ohms < 1 else 3)


def inductor_code(value: str) -> str | None:
    value = value.removeprefix("L_").partition("_")[0]
    uh = _value(
        value,
        {"": 0, "R": 0, "r": 0, "u": 0, "U": 0, "µ": 0, "μ": 0, "n": -3, "m": 3},
        "H",
    )
    return _eia(uh, 3) if uh else None


def part_code(value: str) -> str:
    """Keep the device stem, dropping packaging, temperature and order suffixes."""
    stem = re.sub(r"^(?:IC|MCU)[_ -]+", "", value.strip().upper())
    stem = re.split(r"[^A-Z0-9]", stem.replace(" ", ""), maxsplit=1)[0]
    if not re.search(r"\d", stem):
        return ""
    stem = re.sub(r"(?<=\d)[A-Z]{3,}$", "", stem)
    # Retain the series prefix when a long order code includes several numeric fields.
    return re.sub(r"^([A-Z]+\d+[A-Z]\d)\d{2,}[A-Z].*$", r"\1", stem)[:8]


def footprint_frame(part):
    """Row-vector mapping from board XZ to footprint XZ, including back-side pad convention."""
    angle = math.radians(part.get("rot_deg", 0))
    c, s = math.cos(angle), math.sin(angle)
    return np.array([[c, s], [-s, c]])


def _top(parts, keys, side, frame):
    """Require a continuous, broad planar lid. Reject protrusions, bands and metal caps."""
    points = np.concatenate([p for _, p, _ in parts]) * 1000
    y = points[:, 1] * side
    top = y.max()
    flat = y >= top - 0.002
    candidates = []
    offset = 0
    for (_, p, indices), key in zip(parts, keys):
        if flat[offset : offset + len(p)].sum() >= 3:
            triangles = indices.reshape(-1, 3) + offset
            on_top = triangles[flat[triangles].all(axis=1)]
            if len(on_top):
                candidates.append((key, on_top))
        offset += len(p)
    if not candidates:
        return None
    keys = {key for key, _ in candidates}
    if len(keys) != 1:
        # Resistors commonly have terminal caps flush with the glaze.
        if "black_resin" not in keys or any(
            k != "black_resin" and not materials.LIBRARY[k].metal for k in keys
        ):
            return None
        candidates = [(k, t) for k, t in candidates if k == "black_resin"]
    key = candidates[0][0]
    if materials.LIBRARY[key].metal:
        return None
    xz = points[:, ::2] @ frame
    tri = xz[np.concatenate([t for _, t in candidates])]
    lo, hi = tri.min(axis=(0, 1)), tri.max(axis=(0, 1))
    a, b = (tri[:, 1:] - tri[:, :1]).transpose(1, 0, 2)
    area = abs(a[:, 0] * b[:, 1] - b[:, 0] * a[:, 1]).sum() / 2
    if area < 0.1 or area < 0.90 * np.prod(hi - lo):
        return None
    return key, (lo + hi) / 2, hi - lo, np.ptp(xz, axis=0), (top + 0.012) * side


# A single fixed-cost glyph sheet, even for thousands of different date codes.
_GLYPHS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ.@#"
_CELL = 96
_COLUMNS = 8


@lru_cache(maxsize=1)
def atlas():
    mask = Image.new("L", (_CELL * _COLUMNS, _CELL * 5))
    draw = ImageDraw.Draw(mask)
    try:
        font = ImageFont.truetype("DejaVuSansMono.ttf", 88)
    except OSError:
        # Pillow 10.0 predates scalable default fonts.
        try:
            font = ImageFont.load_default(size=88)
        except TypeError:
            font = ImageFont.load_default()
    for i, char in enumerate(_GLYPHS):
        x, y = i % _COLUMNS * _CELL, i // _COLUMNS * _CELL
        box = (x + 15, y + 15, x + 80, y + 80)
        if char == ".":
            draw.ellipse(box, fill=255)
        elif char == "@":
            draw.ellipse(box, outline=85, width=5)
        elif char == "#":
            draw.rectangle(box, fill=255)
        else:
            l, t, r, b = font.getbbox(char)
            draw.text(
                (x + (96 - l - r) / 2, y + (96 - t - b) / 2), char, font=font, fill=255
            )
    image = Image.new("RGBA", mask.size, "white")
    image.putalpha(mask)
    return np.asarray(image)


class Decals:
    """Batch all visible glyphs by finish. Winding faces away from the board on both sides."""

    def __init__(self):
        self.groups = {}

    def add(self, part, family, parts, keys, *, has_pin=False):
        value = part.get("value", "")
        side = -1 if part.get("layer") == "B.Cu" else 1
        frame = footprint_frame(part)
        surface = _top(parts, keys, side, frame)
        if surface is None:
            return
        key, center, size, extent, y = surface
        pin = part.get("pin1_mm")
        delta = np.asarray(pin) @ frame - center if pin is not None else None
        # Orient the baseline along the package, preserving readable back-side text.
        direction = extent if family in ("resistor", "diode", "polymer") else size
        turn = direction[1] > direction[0] + 1e-4
        axes = np.array([[0, 1], [-side, 0]]) if turn else np.diag([1, side])
        w, h = size[::-1] if turn else size
        if delta is not None:
            delta = delta @ axes.T
        glyphs = []

        def symbol(char, x, z, width, height):
            glyphs.append((_GLYPHS.index(char), x, z, width, height))

        def line(text, height, z=0):
            for i, char in enumerate(text):
                symbol(
                    char,
                    (i - (len(text) - 1) / 2) * height * 0.79,
                    z,
                    height * 0.85,
                    height,
                )

        if family == "ic":
            code = part_code(value)
            if key != "epoxy" or max(extent) < 2 - 1e-5 or w < 1.6 or not code:
                return
            ink = "etch"
            lot = w >= 4.5 and h >= 1.6
            count = min(len(code), int(w * 0.64 / (0.35 * 0.79)))
            height = min(1.3, h * (0.23 if lot else 0.35), 0.64 * w / (count * 0.79))
            if height < 0.35:
                return
            line(code[:count], height, -height * 0.49 if lot else 0)
            if lot:
                seed = hashlib.blake2s(value.encode(), digest_size=2).digest()
                date = f"25{1 + seed[0] % 52:02}{chr(65 + seed[1] % 26)}"
                line(date, min(0.64 * w / 4, max(0.35, height * 0.65)), height * 0.65)
            corner = np.where(delta >= 0, 1, -1) if delta is not None else None
            if corner is not None and not has_pin:
                diameter = min(0.46, 0.115 * h)
                symbol(".", *(corner * [0.38 * w, 0.38 * h]), diameter, diameter)
            if w >= 5 and h >= 3:
                diameter = min(0.7, 0.11 * h)
                for sx in (-1, 1):
                    sz = -corner[1] if corner is not None else 1
                    symbol("@", sx * w * 0.38, sz * h * 0.38, diameter, diameter)
        elif family in ("resistor", "coil"):
            resistor = family == "resistor"
            if key != ("black_resin" if resistor else "ferrite"):
                return
            if max(extent) < (1.4 if resistor else 3.0) - 1e-5:
                return
            code = resistor_code(value) if resistor else inductor_code(value)
            if not code:
                return
            ink = "print" if resistor else "ferrite"
            line(code, min(h * 0.62, w * 0.88 / (len(code) * 0.79)))
        else:
            if delta is None or max(extent) < 2 - 1e-5 or abs(delta[0]) < abs(delta[1]):
                return
            ink = "band"
            symbol("#", math.copysign(w * 0.32, delta[0]), 0, w * 0.105, h * 0.86)

        ids, x, z, widths, heights = np.asarray(glyphs).T
        corners = np.array([[-1, -1], [-1, 1], [1, 1], [1, -1]])
        xz = (
            np.column_stack([x, z])[:, None, :]
            + corners * np.column_stack([widths, heights])[:, None, :] / 2
        )
        pos = np.empty((len(ids), 4, 3))
        pos[:, :, ::2] = (xz @ axes + center) @ frame.T
        pos[:, :, 1] = y
        cells = np.column_stack([ids % _COLUMNS, ids // _COLUMNS])
        uv = ((cells[:, None, :] + 0.5) * _CELL + corners * 34) / np.array(
            atlas().shape[1::-1]
        )
        self.groups.setdefault(ink, []).append((pos / 1000, uv, side))

    def batches(self):
        colors = {
            "etch": (
                [0.254, 0.238, 0.216, 0.46],
                materials.LIBRARY["epoxy"].rough + 0.18,
            ),
            "print": ([0.80, 0.79, 0.74, 0.93], 0.52),
            "ferrite": ([0.65, 0.63, 0.58, 0.76], 0.74),
            "band": ([0.66, 0.63, 0.58, 0.76], 0.6),
        }
        for ink, chunks in self.groups.items():
            pos = np.concatenate([p for p, _, _ in chunks]).reshape(-1, 3)
            uv = np.concatenate([uv for _, uv, _ in chunks]).reshape(-1, 2)
            normal = np.zeros_like(pos)
            normal[:, 1] = np.concatenate(
                [np.full(len(p) * 4, side) for p, _, side in chunks]
            )
            indices = (np.arange(0, len(pos), 4)[:, None] + [0, 1, 2, 0, 2, 3]).ravel()
            yield ink, colors[ink], pos, normal, uv, indices
