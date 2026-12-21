"""PCB finishes in linear RGB. Detail periods are millimetres in the part frame.

Rules run before batching, even when STEP assigned a single material index
to unrelated parts. Override by exact reference or library:footprint, e.g.
{"Connector:USB": {"steel": "nickel"}, "J4": {"steel": "bright_tin"}}.
Keys in a sub-map are the original inferred finish, source material name
(e.g. mat_2), or "*". Reference takes priority over footprint.
"""

from __future__ import annotations

import math
import re
from dataclasses import dataclass
from typing import Any

import numpy as np

RGB = tuple[float, float, float]
Overrides = dict[str, str | dict[str, str]]


@dataclass(frozen=True)
class Finish:
    color: RGB
    metal: float
    rough: float
    detail: str
    period: float
    strength: float = 1
    direction: str = "x"
    anisotropy: float = 0
    coat: float = 0
    coat_rough: float = 0.18
    tint: bool = False  # preserve CAD pigment for coloured plastics, inks etc.
    # Translucent plastics scatter light under the surface: no sharp highlight,
    # a soft glow of the body colour towards grazing angles. Rendered as sheen
    # in the body colour (real-time stand-in for subsurface scattering).
    scatter: float = 0


LIBRARY = {
    "matte_tin": Finish((0.70, 0.71, 0.71), 0.97, 0.255, "cast", 0.55, 0.14, "z", 0.0),
    "bright_tin": Finish((0.81, 0.83, 0.85), 0.97, 0.205, "satin", 0.75, 0.18, "z", 0.12),
    "solder": Finish((0.78, 0.80, 0.82), 0.97, 0.18, "reflow", 1.6),
    "enig": Finish((0.79, 0.49, 0.18), 1, 0.285, "cast", 1.2, 0.40),
    "hard_gold": Finish((0.98, 0.62, 0.16), 0.98, 0.18, "brush", 1, 0.3, "x", 0.22),
    "copper": Finish((0.935, 0.345, 0.228), 0.98, 0.272, "brush", 1.75, 0.84, "z", 0.32),
    "enamel": Finish((0.70, 0.15, 0.026), 0.78, 0.24, "brush", 2, 0.38, "x", 0.2, 0.64, 0.12),
    "aluminium": Finish((0.81, 0.81, 0.79), 0.94, 0.405, "satin", 1.25, 0.04, "can", 0.05),
    "aluminium_top": Finish((0.87, 0.87, 0.85), 0.93, 0.395, "brush", 2.6, 0.075, "x", 0.36),
    "steel": Finish((0.68, 0.71, 0.74), 0.99, 0.175, "satin", 0.75, 0.10, "x", 0.09),
    "nickel": Finish((0.66, 0.63, 0.56), 0.96, 0.245, "cast", 1.3, 0.48),
    "shunt_alloy": Finish((0.39, 0.33, 0.23), 0.93, 0.49, "brush", 2.6, 1.1, "z", 0.28),
    "epoxy": Finish((0.008, 0.009, 0.012), 0, 0.54, "cast", 1.3, 1.08),
    "mlcc_tan": Finish((0.33, 0.144, 0.061), 0, 0.48, "sinter", 1, 0.54, coat=0.08),
    "mlcc_grey": Finish((0.245, 0.24, 0.22), 0, 0.51, "sinter", 1, 0.6),
    "alumina": Finish((0.81, 0.79, 0.73), 0, 0.53, "sinter", 1.2, 0.62),
    "ferrite": Finish((0.102, 0.093, 0.083), 0, 0.64, "sinter", 2.3, 1.35),
    # Moulded nylon (XT60 and similar) is dead matte in hand; no clearcoat.
    "nylon_yellow": Finish((0.80, 0.33, 0.002), 0, 0.78, "peel", 2, 0.3, scatter=0.55),
    "nylon": Finish((0.075, 0.19, 0.41), 0, 0.78, "peel", 2, 0.3, tint=True, scatter=0.55),
    "pbt_black": Finish((0.012, 0.013, 0.015), 0, 0.43, "peel", 1.8, 0.92, coat=0.12),
    "pbt_white": Finish((0.79, 0.79, 0.755), 0, 0.345, "peel", 1.3, 0.58, coat=0.19),
    "pbt_beige": Finish((0.77, 0.57, 0.365), 0, 0.36, "peel", 1.3, 0.62, coat=0.17),
    "pbt": Finish((0.007, 0.106, 0.03), 0, 0.425, "peel", 1.8, 0.85, coat=0.14, tint=True),
    "black_resin": Finish((0.008, 0.008, 0.009), 0, 0.31, "cast", 1, 0.36, coat=0.23),
    "lens": Finish(
        (0.95, 0.68, 0.19),
        0,
        0.19,
        "peel",
        1.4,
        0.2,
        coat=0.48,
        coat_rough=0.09,
        tint=True,
    ),
    "ink": Finish((0.026, 0.027, 0.030), 0, 0.62, "cast", 1.1, 0.16, tint=True),
    "blue_ink": Finish((0.012, 0.27, 0.48), 0, 0.60, "cast", 1.1, 0.16),
    "red_ink": Finish((0.55, 0.018, 0.012), 0, 0.60, "cast", 1.1, 0.16),
    "white_ink": Finish((0.76, 0.75, 0.72), 0, 0.47, "cast", 1.2, 0.68),
    "laser": Finish((0.105, 0.103, 0.095), 0, 0.66, "cast", 1.4, 1),
    "rubber": Finish((0.009, 0.01, 0.012), 0, 0.71, "peel", 2, 1.2),
    "ptfe": Finish((0.89, 0.88, 0.83), 0, 0.47, "cast", 1.6, 0.6),
    "kapton": Finish((0.53, 0.145, 0.009), 0, 0.28, "peel", 2.7, 0.29, coat=0.34),
}

# First matching package wins. Prefer specific model names to broad reference classes.
PACKAGES = (
    (r"kapton|polyimide", "kapton"),
    (r"teflon|ptfe", "ptfe"),
    (r"grommet|silicone|rubber", "rubber"),
    # A library name can contain "USB" even when the package is an IC.
    (
        r"(?:^|[^a-z0-9])(?:[a-z0-9]{0,3}(?:qfn|dfn|qfp|bga|sop)|[uw]son|soic|sot|so\d)",
        "ic",
    ),
    (r"rj[-_ ]?45|usb|hdmi|edac[ _-]690-019|shield|card.?socket", "shield"),
    (r"xt[-_]?(30|60|90)|amass", "xt"),
    (r"css4j", "metal_strip"),
    (r"wsl|shunt|current.?sense", "shunt"),
    (r"cp[_-]elec|electroly|alumini?um|radial_d|\bbulk\b|cp_smd", "can"),
    (r"potentiometer|trimmer|res-adj", "trim"),
    (r"\bled|led_", "led"),
    (
        r"pinheader|header|connector|terminalblock|molex|phoenix|degson|jst|mstb|socket",
        "connector",
    ),
    (r"inductor|ferrite|eru\d|\bl_", "coil"),
    (r"\bpoly\b|tantal", "polymer"),
    (r"mlcc|\bc(_|\b)|\bcer|bypass|sscap|capacitor_smd", "mlcc"),
    (r"\br(_|\b)|resistor_smd", "resistor"),
    (r"\bd(_|\b)|diode|tvs|sod-", "diode"),
    (r"package_", "ic"),
    (r"nylon", "nylon"),
)
CLASSES = {
    "J": "connector",
    "P": "connector",
    "CN": "connector",
    "L": "coil",
    "FB": "coil",
    "D": "diode",
    "LED": "led",
    "U": "ic",
    "Q": "ic",
    "RV": "trim",
    "RS": "shunt",
    "CP": "can",
}

# Ordered tests per package. The same warm silver used by KiCad on nearly all
# leads is also used on aluminium caps, so the latter use local height too.
RULES = {
    "can": (
        ("dark_base", "pbt_black"),
        ("dark", "ink"),
        ("white", "white_ink"),
        ("foot", "matte_tin"),
        ("silver", "aluminium"),
        ("*", "ink"),
    ),
    "metal_strip": (("dark", "epoxy"), ("warm", "copper"), ("*", "matte_tin")),
    "shunt": (
        ("dark", "epoxy"),
        ("warm", "copper"),
        ("light", "copper"),
        ("*", "shunt_alloy"),
    ),
    "coil": (("warm", "enamel"), ("light", "matte_tin"), ("*", "ferrite")),
    "xt": (
        ("dark", "ink"),
        ("silver", "nickel"),
        ("gold_pin", "hard_gold"),
        ("*", "nylon_yellow"),
    ),
    "shield": (
        ("gold", "hard_gold"),
        ("silver", "steel"),
        ("grey", "steel"),
        ("dark", "pbt_black"),
        ("*", "pbt"),
    ),
    "connector": (
        ("gold", "hard_gold"),
        ("white", "pbt_white"),
        ("cream", "pbt_beige"),
        ("silver", "bright_tin"),
        ("dark", "pbt_black"),
        ("*", "pbt"),
    ),
    "trim": (
        ("dark", "ink"),
        ("cream", "pbt_beige"),
        ("white", "pbt_white"),
        ("warm_silver", "pbt_white"),
        ("silver", "nickel"),
        ("warm", "pbt_beige"),
        ("*", "pbt"),
    ),
    "led": (
        ("white", "alumina"),
        ("cream", "lens"),
        ("gold", "hard_gold"),
        ("silver", "bright_tin"),
        ("dark", "ink"),
        ("*", "lens"),
    ),
    "mlcc": (("warm", "mlcc_tan"), ("silver", "matte_tin"), ("*", "mlcc_grey")),
    "resistor": (
        ("cream", "alumina"),
        ("white", "alumina"),
        ("silver", "matte_tin"),
        ("*", "black_resin"),
    ),
    "polymer": (("white", "white_ink"), ("silver", "matte_tin"), ("*", "epoxy")),
    "diode": (
        ("dark", "black_resin"),
        ("white", "white_ink"),
        ("silver", "bright_tin"),
        ("*", "ink"),
    ),
    "ic": (
        ("gold", "hard_gold"),
        ("ic_metal", "bright_tin"),
        ("*", "epoxy"),
    ),
    "generic": (
        ("gold", "hard_gold"),
        ("warm", "copper"),
        ("silver", "bright_tin"),
        ("dark", "epoxy"),
        ("*", "pbt"),
    ),
}


def package(ref: str, footprint: str, model: str, mount: str) -> str:
    name = f"{model} {footprint}".lower()
    for pattern, family in PACKAGES:
        if re.search(pattern, name):
            return family
    prefix = re.match("[A-Z]*", ref.upper())[0]
    if mount == "smd":
        if prefix == "C":
            return "mlcc"
        if prefix == "R":
            return "resistor"
    return CLASSES.get(prefix, "generic")


def classify(
    family: str, rgb: RGB, height_mm: float = 2, *, source: str = "", role: str = ""
) -> str:
    if family in LIBRARY and family not in RULES:
        return family
    r, g, b = rgb
    value = (r + g + b) / 3
    spread = max(rgb) - min(rgb)
    dark = value < 0.105 and spread < 0.065
    if family == "ic":
        # STEP colours are often shared by many faces or absent altogether.
        # Explicit material names outrank geometric hints and CAD pigment.
        words = set(re.findall("[a-z]+", source.lower()))
        if words & {"mark", "marking", "markings", "laser", "text", "logo"}:
            return "laser"
        if words & {"lead", "leads", "pin", "pins", "terminal", "terminals", "tin"}:
            role = "contact"
        elif words & {"body", "epoxy", "mold", "mould"}:
            return "epoxy"
        elif role == "mark" and not dark:
            return "laser"
    tests = {
        "dark": dark,
        "dark_base": dark and height_mm < 1.4,
        "foot": height_mm < 0.32,
        "white": min(rgb) > 0.72,
        "cream": r > 0.63 and g > 0.55 and 0.38 < b < r - 0.10,
        "warm_silver": value > 0.5 and r > b + 0.04,
        "light": value > 0.46 and spread < 0.14,
        "silver": value > 0.355 and spread < 0.14,
        "ic_metal": role == "contact"
        or (role == "metal" and not dark)
        or (spread < 0.14 and value > 0.58),
        "grey": value > 0.18 and spread < 0.08,
        "warm": r > 1.16 * g and g > b and spread > 0.035,
        "gold": r > 0.55 and 0.2 < g < 0.82 and b < 0.36 and r > 1.12 * g,
        "gold_pin": b > 0.2 or r < 0.7,
        "*": True,
    }
    return next(name for test, name in RULES[family] if tests[test])


def resolve(inferred: str, source: str, ref: str, footprint: str, overrides: Overrides) -> str:
    for key in (ref, footprint):
        rule = overrides.get(key, {})
        if isinstance(rule, str):
            name = rule
        else:
            name = rule.get(source, rule.get(inferred, rule.get("*")))
        if name is not None:
            if name not in LIBRARY:
                raise ValueError(f"Unknown PCB material {name!r} for {key}")
            return name
    return inferred


def material(name: str, rgb: RGB | None = None, alpha: float = 1.0) -> dict[str, Any]:
    f = LIBRARY[name]
    result = {
        "name": name,
        "pbrMetallicRoughness": {
            "baseColorFactor": [*(rgb if f.tint and rgb else f.color), alpha],
            "metallicFactor": f.metal,
            "roughnessFactor": f.rough,
        },
    }
    if f.coat:
        result.setdefault("extensions", {})["KHR_materials_clearcoat"] = {
            "clearcoatFactor": f.coat,
            "clearcoatRoughnessFactor": f.coat_rough,
        }
    if f.scatter:
        colour = result["pbrMetallicRoughness"]["baseColorFactor"][:3]
        result.setdefault("extensions", {})["KHR_materials_sheen"] = {
            "sheenColorFactor": [min(1.0, c * f.scatter * 1.6 + 0.02) for c in colour],
            "sheenRoughnessFactor": 0.7,
        }
    if f.anisotropy:
        # Grooves run along U. The broad specular axis is across them.
        result.setdefault("extensions", {})["KHR_materials_anisotropy"] = {
            "anisotropyStrength": f.anisotropy,
            "anisotropyRotation": math.pi / 2,
        }
    return result


def _sac_maps() -> tuple[np.ndarray, np.ndarray]:
    """Periodic 1.6 mm patch of frozen capillary waves and tin grain."""
    rng = np.random.default_rng(305)
    y, x = np.mgrid[:256, :256] * (math.tau / 256)
    phase = 11 * x + 5 * y + 1.5 * np.cos(4 * y - x) + 0.8 * np.sin(3 * x + 2 * y)
    wave = np.sin(phase) + 0.55 * np.sin(13 * y - 4 * x + 1.6 * np.sin(3 * x))
    height = 0.065 * wave + 0.010 * rng.normal(size=x.shape)
    du, dv = [(np.roll(height, 1, axis=i) - np.roll(height, -1, axis=i)) * 0.5 for i in (1, 0)]
    normal = np.stack([du, dv, np.ones_like(x)], axis=-1)
    normal /= np.linalg.norm(normal, axis=-1, keepdims=True)
    mr = np.full(normal.shape, 255, np.uint8)
    mr[..., 1] = np.clip(237 + 10 * wave + rng.normal(0, 5, x.shape), 0, 255)
    return np.rint(127.5 * (normal + 1)).astype(np.uint8), mr


def detail_maps(kind: str) -> tuple[np.ndarray, np.ndarray]:
    """Periodic height fields, central differences and correlated roughness.

    Fourier filtering is circular. No edge padding, seam blending or runtime
    procedural shader needed. One pair of PNGs per detail type, shared by finishes.
    """
    if kind == "reflow":
        return _sac_maps()
    n = 128
    rng = np.random.default_rng(1906)
    y, x = np.ogrid[:n, :n]
    freq = np.fft.fftfreq(n) * math.tau

    def noise(sx, sy):
        band = np.exp(-0.5 * ((freq[x] * sx) ** 2 + (freq[y] * sy) ** 2))
        a = np.fft.ifft2(np.fft.fft2(rng.standard_normal((n, n))) * band).real
        return a / a.std()

    fine = noise(0.45, 0.45)
    if kind == "brush":
        field = 0.76 * noise(13, 0.66) + 0.38 * noise(26, 1.8) + 0.16 * fine
        slope, spread = 0.061, 25
    elif kind == "satin":
        # Stamping leaves short, faint scratches. Normal scale alone does
        # not attenuate the long dark stripes in the brushed roughness map.
        field = 0.55 * noise(6, 0.65) + 0.45 * fine
        slope, spread = 0.045, 7
    elif kind == "cast":
        field = fine + 0.3 * noise(1.5, 1.5)
        slope, spread = 0.05, 20
    elif kind == "sinter":
        field = noise(0.95, 0.95) + 0.56 * fine + 0.37 * noise(2.8, 2.8)
        field -= 0.42 * np.maximum(0, -field) ** 2
        slope, spread = 0.103, 24
    elif kind == "peel":
        field = noise(2.5, 2.5) + 0.48 * noise(1.1, 1.1) + 0.09 * fine
        slope, spread = 0.038, 14
    else:
        raise ValueError(kind)
    du, dv = [np.roll(field, 1, i) - np.roll(field, -1, i) for i in (1, 0)]
    scale = slope / np.sqrt(np.mean(du**2 + dv**2))
    normal = np.stack([du * scale, dv * scale, np.ones_like(field)], axis=-1)
    normal /= np.linalg.norm(normal, axis=-1, keepdims=True)
    mr = np.full(normal.shape, 255, np.uint8)
    mr[..., 1] = np.clip(221 - spread * field / field.std() + 6 * fine, 0, 255)
    return np.rint(127.5 * (normal + 1)).astype(np.uint8), mr


def normalize_roughness(mat: dict, mr: np.ndarray) -> None:
    """glTF multiplies by G. Preserve the library mean through the mip chain."""
    mat["pbrMetallicRoughness"]["roughnessFactor"] *= 255 / float(mr[..., 1].mean())
