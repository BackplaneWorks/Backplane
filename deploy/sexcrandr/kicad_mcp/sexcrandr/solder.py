"""Blender-free procedural reflowed solder fillet generator (pure Python + NumPy).

Generates smooth concave SMD meniscus fillets and THT volcano fillets directly
from KiCad `.kicad_pcb` pad geometry and emits a standalone glTF 2.0 `solder.glb`
in KiCad's Y-up meter coordinate frame:
  glTF X =  kicad_x_mm * 0.001
  glTF Y =  z_up_mm    * 0.001   (y_top_mm for F.Cu, y_bot_mm for B.Cu)
  glTF Z =  kicad_y_mm * 0.001
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import numpy as np

from . import fallback_models, materials
from . import glb as glb_mod

MM = 0.001

_SKIP_FP_KEYWORDS = (*fallback_models._SKIP_FP_KEYWORDS, "bga", "lga", "ublox_zed", "ltm8074", "wlcsp")
_SKIP_FP = fallback_models.skip_pattern(_SKIP_FP_KEYWORDS)


def _compute_vertex_normals(pos: np.ndarray, idx: np.ndarray) -> np.ndarray:
    tris = idx.reshape(-1, 3)
    pos = pos.astype(np.float64)
    p0 = pos[tris[:, 0]]
    p1 = pos[tris[:, 1]]
    p2 = pos[tris[:, 2]]
    fn = np.cross(p1 - p0, p2 - p0)
    vnorm = np.zeros_like(pos, dtype=np.float64)
    # Angle weighting prevents long skirt triangles biasing the highlight
    # across the narrow top quads, independent of each quad's diagonal.
    areas = np.linalg.norm(fn, axis=1)
    fn /= np.maximum(areas, 1e-24)[:, None]
    for i, (a, b, c) in enumerate(((p0, p1, p2), (p1, p2, p0), (p2, p0, p1))):
        angle = np.arctan2(areas, np.sum((b - a) * (c - a), axis=1))
        np.add.at(vnorm, tris[:, i], fn * angle[:, None])
    nlen = np.linalg.norm(vnorm, axis=1, keepdims=True)
    vnorm = np.where(nlen > 1e-12, vnorm / np.maximum(nlen, 1e-12), np.array([0.0, 1.0, 0.0]))
    return vnorm.astype(np.float32)


def _smd_fillet_mesh(
    cx_mm: float,
    cy_mm: float,
    inward_dx: float,
    inward_dy: float,
    length_mm: float,
    width_mm: float,
    height_mm: float,
    y_surface_mm: float,
    top_side: bool,
) -> tuple[np.ndarray, np.ndarray]:
    """Generate a smooth concave SMD meniscus fillet on one pad."""
    sign = 1.0 if top_side else -1.0
    nu, nv = 11, 9
    t, v = np.meshgrid(np.linspace(0.0, 1.0, nu), np.linspace(-1.0, 1.0, nv), indexing="ij")

    along = length_mm * (t - 0.5)
    w_local = width_mm * (0.86 + 0.14 * np.sin(np.minimum(1.0, 1.4 * t) * (math.pi * 0.5)))
    across = 0.5 * w_local * v

    crown = 0.23 + 0.77 * np.sqrt(np.maximum(0.0, 1.0 - (0.98 * v) ** 2))
    rise = height_mm * (0.025 + 0.975 * np.power(t, 2.85))
    y_top = y_surface_mm + sign * (0.012 + rise * crown)
    y_base = y_surface_mm - sign * 0.015

    # Perpendicular axis in KiCad XY
    px, py = -inward_dy, inward_dx
    kx = cx_mm + along * inward_dx + across * px
    ky = cy_mm + along * inward_dy + across * py

    # Keep only perimeter vertices from the base grid when stitching the skirt.
    top_pts = np.stack([kx * MM, y_top * MM, ky * MM], axis=-1).reshape(-1, 3)
    bot_pts = np.stack([kx * MM, np.full_like(y_top, y_base) * MM, ky * MM], axis=-1).reshape(-1, 3)

    tris: list[tuple[int, int, int]] = []
    n_top = nu * nv

    def tid(i: int, j: int) -> int:
        return i * nv + j

    # Determine winding so normals point outward (+Y on top_side, -Y on bottom)
    # Check cross product of (du, dv) in glTF (X, Y, Z) = (kx, y, ky)
    # du ~ (inward_dx, 0, inward_dy), dv ~ (-inward_dy, 0, inward_dx)
    # cross(du, dv).y = du.z * dv.x - du.x * dv.z = -inward_dy^2 - inward_dx^2 = -1 < 0!
    # So (a, c, b) points +Y (top), and (a, b, c) points -Y (bottom).
    flip = top_side

    for i in range(nu - 1):
        for j in range(nv - 1):
            a, b = tid(i, j), tid(i + 1, j)
            c, d = tid(i + 1, j + 1), tid(i, j + 1)
            if flip:
                tris.append((a, c, b))
                tris.append((a, d, c))
            else:
                tris.append((a, b, c))
                tris.append((a, c, d))

    # Perimeter skirt connecting top surface boundary to embedded base
    ring: list[int] = []
    for i in range(nu):
        ring.append(tid(i, 0))
    for j in range(1, nv):
        ring.append(tid(nu - 1, j))
    for i in range(nu - 2, -1, -1):
        ring.append(tid(i, nv - 1))
    for j in range(nv - 2, 0, -1):
        ring.append(tid(0, j))

    verts = np.concatenate([top_pts, bot_pts[ring]], axis=0).astype(np.float32)
    m = len(ring)
    for k in range(m):
        u0, u1 = ring[k], ring[(k + 1) % m]
        b0, b1 = n_top + k, n_top + (k + 1) % m
        if flip:
            tris.append((u0, u1, b1))
            tris.append((u0, b1, b0))
        else:
            tris.append((u0, b1, u1))
            tris.append((u0, b0, b1))

    return verts, np.array(tris, dtype=np.uint32).reshape(-1)


def _tht_volcano_mesh(
    cx_mm: float,
    cy_mm: float,
    outer_rx_mm: float,
    outer_ry_mm: float,
    pin_r_mm: float,
    height_mm: float,
    y_surface_mm: float,
    top_side: bool,
) -> tuple[np.ndarray, np.ndarray]:
    """Generate a smooth annular THT volcano solder fillet around a through-hole pin."""
    sign = 1.0 if top_side else -1.0
    nr, ntheta = 9, 32
    t = np.linspace(0.0, 1.0, nr)[:, None]
    theta = np.arange(ntheta)[None, :] * (2.0 * math.pi / ntheta)

    rx = outer_rx_mm * (1.0 - t) + pin_r_mm * t
    ry = outer_ry_mm * (1.0 - t) + pin_r_mm * t
    kx = cx_mm + rx * np.cos(theta)
    ky = cy_mm + ry * np.sin(theta)
    y_val = y_surface_mm + sign * (0.015 + height_mm * np.power(t, 2.2))
    y_grid = np.broadcast_to(y_val, kx.shape)

    verts = np.stack([kx * MM, y_grid * MM, ky * MM], axis=-1).reshape(-1, 3).astype(np.float32)

    tris: list[tuple[int, int, int]] = []
    for i in range(nr - 1):
        for j in range(ntheta):
            jn = (j + 1) % ntheta
            a = i * ntheta + j
            b = i * ntheta + jn
            c = (i + 1) * ntheta + jn
            d = (i + 1) * ntheta + j
            if top_side:
                tris.append((a, c, b))
                tris.append((a, d, c))
            else:
                tris.append((a, b, c))
                tris.append((a, c, d))

    return verts, np.array(tris, dtype=np.uint32).reshape(-1)


def generate_solder_glb(
    pcb_ast: list[Any],
    out_glb: Path,
    y_bot_mm: float,
    y_top_mm: float,
    include_dnp: bool = False,
    populated_refs: set[str] | None = None,
) -> dict[str, Any]:
    """Parse KiCad PCB footprints/pads and emit a reflowed solder fillet `solder.glb`."""
    all_pos: list[np.ndarray] = []
    all_idx: list[np.ndarray] = []
    v_offset = 0
    smd_count = 0
    tht_count = 0

    for part in fallback_models.populated_parts(pcb_ast, include_dnp, skip=_SKIP_FP):
        if populated_refs is not None and part.ref not in populated_refs:
            continue
        # Includes prefixed grids such as FCBGA and TFBGA.
        if "bga" in str(part.fp[1]).lower():
            continue
        rad = math.radians(part.angle)
        cos_r, sin_r = math.cos(rad), math.sin(rad)
        bcx = sum(p.x for p in part.pads) / len(part.pads)
        bcy = sum(p.z for p in part.pads) / len(part.pads)
        for p in part.pads:
            wx = part.x + p.x * cos_r + p.z * sin_r
            wy = part.z - p.x * sin_r + p.z * cos_r
            if p.drill is None:
                if populated_refs is None and min(p.w, p.d) > 5:
                    continue
                # Skip large hidden thermal / exposed pads (near center & large area)
                if p.w * p.d > 4.5 and math.hypot(p.x - bcx, p.z - bcy) < 0.8:
                    continue
                dx = (bcx - p.x) * cos_r + (bcy - p.z) * sin_r
                dy = -(bcx - p.x) * sin_r + (bcy - p.z) * cos_r
                if math.hypot(dx, dy) < 1e-4:
                    continue

                # Snap inward direction to the pad's signed local axis so QFP/SOT/USB-C fillets stay 100% inside pads!
                prad = math.radians(part.angle + p.angle)
                ax, ay = (
                    math.cos(prad),
                    -math.sin(prad),
                )  # pad local X axis in KiCad world
                bx, by = (
                    math.sin(prad),
                    math.cos(prad),
                )  # pad local Y axis in KiCad world
                dot_a = dx * ax + dy * ay
                dot_b = dx * bx + dy * by
                if abs(dot_a) >= abs(dot_b):
                    s = 1.0 if dot_a >= 0.0 else -1.0
                    inx, iny = s * ax, s * ay
                    plen, pwid = p.w, p.d
                else:
                    s = 1.0 if dot_b >= 0.0 else -1.0
                    inx, iny = s * bx, s * by
                    plen, pwid = p.d, p.w

                # Determine actual solder side from pad layers (handles dual-sided edge-launch SMA cleanly!)
                pl = p.layers
                has_f = any(layer in ("F.Cu", "*.Cu", "F&B.Cu") for layer in pl)
                has_b = any(layer in ("B.Cu", "*.Cu", "F&B.Cu") for layer in pl)
                pad_sides: list[bool] = []
                if has_f:
                    pad_sides.append(True)
                if has_b:
                    pad_sides.append(False)
                if not pad_sides:
                    pad_sides.append(part.top)

                # Scale meniscus height by pad dimensions (0402 -> ~0.09mm, 0805 -> ~0.16mm, 1206+ -> ~0.24mm)
                h_mm = max(0.055, min(0.26, min(plen, pwid) * 0.22))
                for pad_top in pad_sides:
                    verts, idx = _smd_fillet_mesh(
                        wx,
                        wy,
                        inx,
                        iny,
                        plen * 0.92,
                        pwid * 0.88,
                        h_mm,
                        y_top_mm if pad_top else y_bot_mm,
                        top_side=pad_top,
                    )
                    all_pos.append(verts)
                    all_idx.append(idx + v_offset)
                    v_offset += len(verts)
                    smd_count += 1

            elif p.drill > 0.25:
                # Tented thermal vias in exposed pads have no mask opening.
                if p.layers == ("*.Cu",) and p.drill <= 0.4:
                    continue
                outer_rx = max(p.drill * 0.55, p.w * 0.47)
                outer_ry = max(p.drill * 0.55, p.d * 0.47)
                pin_r = p.drill * 0.36
                if outer_rx <= pin_r + 0.05:
                    continue
                h_mm = max(0.35, min(1.05, (outer_rx - pin_r) * 1.15))
                # Emit volcano fillet on bottom (wave/hand solder side) and subtle top fillet
                for side_top, h_scale in ((False, 1.0), (True, 0.55)):
                    verts, idx = _tht_volcano_mesh(
                        wx,
                        wy,
                        outer_rx,
                        outer_ry,
                        pin_r,
                        h_mm * h_scale,
                        y_top_mm if side_top else y_bot_mm,
                        top_side=side_top,
                    )
                    all_pos.append(verts)
                    all_idx.append(idx + v_offset)
                    v_offset += len(verts)
                tht_count += 1

    if not all_pos:
        # Empty tiny dummy triangle below floor if board has zero solderable pads
        pos = np.zeros((3, 3), dtype=np.float32)
        nrm = np.tile(np.array([0.0, 1.0, 0.0], dtype=np.float32), (3, 1))
        idx = np.array([0, 1, 2], dtype=np.uint32)
    else:
        pos = np.concatenate(all_pos, axis=0)
        idx = np.concatenate(all_idx, axis=0)
        nrm = _compute_vertex_normals(pos, idx)

    finish = materials.LIBRARY["solder"]
    solder_mat = materials.material("solder")
    maps = materials.detail_maps(finish.detail)
    materials.normalize_roughness(solder_mat, maps[1])
    # A continuous oblique projection avoids polar seams on annular joints
    # and leaves the vertical skirts with a non-zero texture area.
    u, v = np.array([[1.0, 0.18, 0.0], [0.0, 0.12, 1.0]])
    uv = pos @ np.stack([u, v]).T / (finish.period * 0.001)
    # Along a constant-V line on the surface, orient T toward increasing U.
    tangent = np.cross(v, nrm)
    degenerate = np.linalg.norm(tangent, axis=1) < 1.0e-6
    tangent[degenerate] = np.cross(u, nrm[degenerate])
    handedness = np.where(tangent @ u < 0, -1.0, 1.0)[:, None]
    tangent *= handedness / np.linalg.norm(tangent, axis=1, keepdims=True)
    frame = np.concatenate([tangent, handedness], axis=1)
    glb_mod.write_mesh_glb(out_glb, pos, nrm, idx, solder_mat, uv=uv, tangents=frame, maps=maps)
    return {
        "smd_fillets": smd_count,
        "tht_fillets": tht_count,
        "vertices": len(pos),
        "triangles": int(len(idx) // 3),
    }
