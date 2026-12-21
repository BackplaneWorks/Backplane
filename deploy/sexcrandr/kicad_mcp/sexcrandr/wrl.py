"""Pure-Python VRML 2.0 (.wrl) mesh loader for sexcrandr.

KiCad 10.99 / 11.0 (OpenCASCADE 7.9.3) currently hits a NULL-pointer SIGSEGV in
STEP_PCB_MODEL::getModelLabel when `kicad-cli pcb export glb` loads VRML 2.0
models.  This module parses VRML 2.0 component models directly and appends them
to the raw component GLB with KiCad's exact unit scale (2.54 mm / VRML unit),
basis conversion, and footprint/model transforms so scene preparation never
crashes and keeps 100% of original WRL geometry and colors.
"""

from __future__ import annotations

import math
import os
import re
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import numpy as np

from .. import sexpr
from . import fallback_models, glb

# KiCad VRML units are 0.1 inch = 2.54 mm = 0.00254 m.
VRML_TO_M = 0.00254

# Basis conversion from VRML (X right, Y north, Z up) to GLB (X right, Y up, Z south).
_VRML_TO_GLB_BASIS = np.array(
    [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]],
    dtype=np.float64,
)

_TOKEN_RE = re.compile(
    r"""
    \#[^\n]*                              # comment
    | "(?:\\.|[^"\\])*"                   # string literal
    | [\[\]\{\}]                          # structural delimiters
    | [^\s,\[\]\{\}\#"]+                  # identifier or number
    """,
    re.VERBOSE,
)


@dataclass
class _VrmlMat:
    diffuse: tuple[float, float, float] = (0.7, 0.7, 0.7)
    emissive: tuple[float, float, float] = (0.0, 0.0, 0.0)
    specular: tuple[float, float, float] = (0.2, 0.2, 0.2)
    shininess: float = 0.2
    transparency: float = 0.0

    def key(self) -> tuple[Any, ...]:
        return (
            tuple(round(c, 4) for c in self.diffuse),
            tuple(round(c, 4) for c in self.emissive),
            round(self.shininess, 3),
            round(self.transparency, 3),
        )


@dataclass
class _VrmlChunk:
    positions: np.ndarray  # (N, 3) float32 in local GLB meters
    normals: np.ndarray    # (N, 3) float32
    indices: np.ndarray    # (M,) uint32
    material: _VrmlMat


def _srgb_to_linear(c: float) -> float:
    c = max(0.0, min(1.0, c))
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def _axis_angle_matrix(ax: float, ay: float, az: float, angle: float) -> np.ndarray:
    norm = math.sqrt(ax * ax + ay * ay + az * az)
    if norm < 1e-12 or abs(angle) < 1e-12:
        return np.eye(3, dtype=np.float64)
    x, y, z = ax / norm, ay / norm, az / norm
    c, s = math.cos(angle), math.sin(angle)
    t = 1.0 - c
    return np.array(
        [
            [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
            [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
            [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
        ],
        dtype=np.float64,
    )


def _rot_x(deg: float) -> np.ndarray:
    c, s = math.cos(math.radians(deg)), math.sin(math.radians(deg))
    return np.array([[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]], dtype=np.float64)


def _rot_y(deg: float) -> np.ndarray:
    c, s = math.cos(math.radians(deg)), math.sin(math.radians(deg))
    return np.array([[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]], dtype=np.float64)


def _rot_z(deg: float) -> np.ndarray:
    c, s = math.cos(math.radians(deg)), math.sin(math.radians(deg))
    return np.array([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], dtype=np.float64)


def _mat3_to_quat(rot: np.ndarray) -> list[float]:
    """Convert 3x3 proper rotation matrix to glTF [x, y, z, w] unit quaternion."""
    tr = float(rot[0, 0] + rot[1, 1] + rot[2, 2])
    if tr > 0.0:
        s = 2.0 * math.sqrt(tr + 1.0)
        q = [(rot[2, 1] - rot[1, 2]) / s, (rot[0, 2] - rot[2, 0]) / s, (rot[1, 0] - rot[0, 1]) / s, 0.25 * s]
    elif rot[0, 0] > rot[1, 1] and rot[0, 0] > rot[2, 2]:
        s = 2.0 * math.sqrt(max(1e-12, 1.0 + rot[0, 0] - rot[1, 1] - rot[2, 2]))
        q = [0.25 * s, (rot[0, 1] + rot[1, 0]) / s, (rot[0, 2] + rot[2, 0]) / s, (rot[2, 1] - rot[1, 2]) / s]
    elif rot[1, 1] > rot[2, 2]:
        s = 2.0 * math.sqrt(max(1e-12, 1.0 + rot[1, 1] - rot[0, 0] - rot[2, 2]))
        q = [(rot[0, 1] + rot[1, 0]) / s, 0.25 * s, (rot[1, 2] + rot[2, 1]) / s, (rot[0, 2] - rot[2, 0]) / s]
    else:
        s = 2.0 * math.sqrt(max(1e-12, 1.0 + rot[2, 2] - rot[0, 0] - rot[1, 1]))
        q = [(rot[0, 2] + rot[2, 0]) / s, (rot[1, 2] + rot[2, 1]) / s, 0.25 * s, (rot[1, 0] - rot[0, 1]) / s]
    n = math.sqrt(sum(v * v for v in q)) or 1.0
    return [v / n for v in q]


def _box_mesh(size: tuple[float, float, float]) -> tuple[np.ndarray, np.ndarray]:
    sx, sy, sz = size[0] * 0.5, size[1] * 0.5, size[2] * 0.5
    verts = np.array(
        [
            [-sx, -sy, -sz], [sx, -sy, -sz], [sx, sy, -sz], [-sx, sy, -sz],
            [-sx, -sy, sz], [sx, -sy, sz], [sx, sy, sz], [-sx, sy, sz],
        ],
        dtype=np.float64,
    )
    tris = np.array(
        [
            [0, 2, 1], [0, 3, 2],  # -Z
            [4, 5, 6], [4, 6, 7],  # +Z
            [0, 1, 5], [0, 5, 4],  # -Y
            [2, 3, 7], [2, 7, 6],  # +Y
            [0, 4, 7], [0, 7, 3],  # -X
            [1, 2, 6], [1, 6, 5],  # +X
        ],
        dtype=np.int32,
    )
    return verts, tris


def _cylinder_mesh(radius: float, height: float, segs: int = 24) -> tuple[np.ndarray, np.ndarray]:
    hy = height * 0.5
    angles = np.linspace(0.0, math.tau, segs, endpoint=False)
    xs = radius * np.cos(angles)
    zs = -radius * np.sin(angles)
    bot = np.column_stack([xs, np.full(segs, -hy), zs])
    top = np.column_stack([xs, np.full(segs, hy), zs])
    c_bot = np.array([[0.0, -hy, 0.0]])
    c_top = np.array([[0.0, hy, 0.0]])
    verts = np.vstack([bot, top, c_bot, c_top])
    tris = []
    ib, it = 2 * segs, 2 * segs + 1
    for i in range(segs):
        j = (i + 1) % segs
        tris.append([i, j, segs + j])
        tris.append([i, segs + j, segs + i])
        tris.append([ib, j, i])
        tris.append([it, segs + i, segs + j])
    return verts, np.array(tris, dtype=np.int32)


def _sphere_mesh(radius: float, stacks: int = 12, slices: int = 20) -> tuple[np.ndarray, np.ndarray]:
    verts = []
    for i in range(stacks + 1):
        phi = math.pi * i / stacks
        sp, cp = math.sin(phi), math.cos(phi)
        for j in range(slices):
            th = math.tau * j / slices
            verts.append([radius * sp * math.cos(th), radius * cp, -radius * sp * math.sin(th)])
    tris = []
    for i in range(stacks):
        for j in range(slices):
            jn = (j + 1) % slices
            a = i * slices + j
            b = i * slices + jn
            c = (i + 1) * slices + jn
            d = (i + 1) * slices + j
            if i > 0:
                tris.append([a, d, b])
            if i < stacks - 1:
                tris.append([b, d, c])
    return np.array(verts, dtype=np.float64), np.array(tris, dtype=np.int32)


@dataclass
class _VrmlNode:
    kind: str
    fields: dict[str, Any] = field(default_factory=dict)


class _VrmlParser:
    def __init__(self, text: str) -> None:
        self.tokens = [t for t in _TOKEN_RE.findall(text) if not t.startswith("#")]
        self.pos = 0
        self.defs: dict[str, Any] = {}

    def peek(self) -> str | None:
        return self.tokens[self.pos] if self.pos < len(self.tokens) else None

    def next(self) -> str:
        tok = self.tokens[self.pos]
        self.pos += 1
        return tok

    def parse_root(self) -> list[_VrmlNode]:
        nodes: list[_VrmlNode] = []
        while self.pos < len(self.tokens):
            tok = self.peek()
            if tok in ("PROTO", "EXTERNPROTO"):
                self._skip_proto()
                continue
            if tok == "ROUTE":
                self.pos = min(len(self.tokens), self.pos + 4)
                continue
            node = self._parse_node()
            if isinstance(node, _VrmlNode):
                nodes.append(node)
        return nodes

    def _skip_proto(self) -> None:
        self.next()
        if self.pos < len(self.tokens):
            self.next()  # name
        for opener, closer in (("[", "]"), ("{", "}")):
            if self.peek() == opener:
                self._skip_balanced(opener, closer)

    def _skip_balanced(self, opener: str, closer: str) -> None:
        depth = 0
        while self.pos < len(self.tokens):
            tok = self.next()
            if tok == opener:
                depth += 1
            elif tok == closer:
                depth -= 1
                if depth <= 0:
                    return

    def _parse_node(self) -> Any:
        tok = self.peek()
        if tok is None:
            return None
        if tok == "DEF":
            self.next()
            name = self.next()
            node = self._parse_node()
            self.defs[name] = node
            return node
        if tok == "USE":
            self.next()
            name = self.next()
            return self.defs.get(name)
        if tok == "NULL":
            self.next()
            return None
        kind = self.next()
        if self.peek() != "{":
            return kind
        self.next()  # '{'
        fields: dict[str, Any] = {}
        while self.pos < len(self.tokens) and self.peek() != "}":
            fname = self.next()
            if fname in ("ROUTE", "IS"):
                self.pos = min(len(self.tokens), self.pos + (3 if fname == "ROUTE" else 1))
                continue
            if fname in ("exposedField", "field", "eventIn", "eventOut"):
                self.pos = min(len(self.tokens), self.pos + 2)
                continue
            fields[fname] = self._parse_field_value(kind, fname)
        if self.peek() == "}":
            self.next()
        return _VrmlNode(kind, fields)

    def _parse_field_value(self, kind: str, fname: str) -> Any:
        tok = self.peek()
        if tok == "[":
            return self._parse_list(fname)
        if tok in ("DEF", "USE", "NULL") or (
            self.pos + 1 < len(self.tokens) and self.tokens[self.pos + 1] == "{"
        ):
            return self._parse_node()
        # Known fixed-arity numeric vector fields
        vec_arities = {
            "translation": 3,
            "center": 3,
            "scale": 3,
            "size": 3,
            "diffuseColor": 3,
            "emissiveColor": 3,
            "specularColor": 3,
            "bboxCenter": 3,
            "bboxSize": 3,
            "rotation": 4,
            "scaleOrientation": 4,
        }
        if fname in vec_arities:
            n = vec_arities[fname]
            vals = []
            for _ in range(n):
                if self.pos < len(self.tokens):
                    vals.append(self._to_float(self.next()))
            return vals
        val = self.next()
        if val in ("TRUE", "FALSE"):
            return val == "TRUE"
        try:
            return float(val)
        except ValueError:
            return val

    def _parse_list(self, fname: str) -> list[Any]:
        self.next()  # '['
        # Fast path for numeric arrays (Coordinate.point, IndexedFaceSet.coordIndex, etc.)
        if fname in ("point", "vector", "coordIndex", "normalIndex", "colorIndex", "texCoordIndex", "color"):
            out: list[float] = []
            is_int = fname.endswith("Index")
            while self.pos < len(self.tokens) and self.peek() != "]":
                tok = self.next()
                try:
                    out.append(int(tok) if is_int else float(tok))
                except ValueError:
                    pass
            if self.peek() == "]":
                self.next()
            return out
        items: list[Any] = []
        while self.pos < len(self.tokens) and self.peek() != "]":
            if self.peek() in ("DEF", "USE", "NULL") or (
                self.pos + 1 < len(self.tokens) and self.tokens[self.pos + 1] == "{"
            ):
                item = self._parse_node()
                if item is not None:
                    items.append(item)
            else:
                items.append(self.next())
        if self.peek() == "]":
            self.next()
        return items

    @staticmethod
    def _to_float(s: str) -> float:
        try:
            return float(s)
        except ValueError:
            return 0.0


def _transform_matrix(node: _VrmlNode) -> np.ndarray:
    t = node.fields.get("translation", [0.0, 0.0, 0.0])
    c = node.fields.get("center", [0.0, 0.0, 0.0])
    r = node.fields.get("rotation", [0.0, 0.0, 1.0, 0.0])
    s = node.fields.get("scale", [1.0, 1.0, 1.0])
    sr = node.fields.get("scaleOrientation", [0.0, 0.0, 1.0, 0.0])

    def _t4(v: list[float]) -> np.ndarray:
        m = np.eye(4, dtype=np.float64)
        m[:3, 3] = v[:3]
        return m

    def _r4(rv: list[float]) -> np.ndarray:
        m = np.eye(4, dtype=np.float64)
        if len(rv) >= 4:
            m[:3, :3] = _axis_angle_matrix(rv[0], rv[1], rv[2], rv[3])
        return m

    def _s4(sv: list[float]) -> np.ndarray:
        m = np.eye(4, dtype=np.float64)
        m[0, 0], m[1, 1], m[2, 2] = sv[0], sv[1], sv[2]
        return m

    # VRML 2.0 spec: P' = T * C * R * SR * S * SR^-1 * C^-1 * P
    sr_m = _r4(sr)
    sr_inv = sr_m.T
    c_neg = [-c[0], -c[1], -c[2]]
    return _t4(t) @ _t4(c) @ _r4(r) @ sr_m @ _s4(s) @ sr_inv @ _t4(c_neg)


def _extract_material(app_node: Any) -> _VrmlMat:
    mat = _VrmlMat()
    if not isinstance(app_node, _VrmlNode):
        return mat
    mnode = app_node.fields.get("material")
    if not isinstance(mnode, _VrmlNode):
        return mat
    if isinstance(mnode.fields.get("diffuseColor"), list) and len(mnode.fields["diffuseColor"]) >= 3:
        d = mnode.fields["diffuseColor"]
        mat.diffuse = (float(d[0]), float(d[1]), float(d[2]))
    if isinstance(mnode.fields.get("emissiveColor"), list) and len(mnode.fields["emissiveColor"]) >= 3:
        e = mnode.fields["emissiveColor"]
        mat.emissive = (float(e[0]), float(e[1]), float(e[2]))
    if isinstance(mnode.fields.get("specularColor"), list) and len(mnode.fields["specularColor"]) >= 3:
        sp = mnode.fields["specularColor"]
        mat.specular = (float(sp[0]), float(sp[1]), float(sp[2]))
    if isinstance(mnode.fields.get("shininess"), (int, float)):
        mat.shininess = float(mnode.fields["shininess"])
    if isinstance(mnode.fields.get("transparency"), (int, float)):
        mat.transparency = float(mnode.fields["transparency"])
    return mat


def _triangulate_ifs(geo: _VrmlNode) -> tuple[np.ndarray, np.ndarray] | None:
    coord = geo.fields.get("coord")
    if not isinstance(coord, _VrmlNode):
        return None
    raw_pts = coord.fields.get("point")
    raw_idx = geo.fields.get("coordIndex")
    if not raw_pts or not raw_idx:
        return None
    n_pts = len(raw_pts) // 3
    if n_pts < 3:
        return None
    pts = np.asarray(raw_pts[: n_pts * 3], dtype=np.float64).reshape(-1, 3)
    ccw = geo.fields.get("ccw", True)
    tris: list[tuple[int, int, int]] = []
    face: list[int] = []
    for idx in raw_idx:
        i = int(idx)
        if i < 0:
            if len(face) >= 3:
                v0 = face[0]
                for k in range(1, len(face) - 1):
                    a, b, c = v0, face[k], face[k + 1]
                    if 0 <= a < n_pts and 0 <= b < n_pts and 0 <= c < n_pts and a != b and b != c and a != c:
                        tris.append((a, b, c) if ccw else (a, c, b))
            face.clear()
        else:
            face.append(i)
    if len(face) >= 3:
        v0 = face[0]
        for k in range(1, len(face) - 1):
            a, b, c = v0, face[k], face[k + 1]
            if 0 <= a < n_pts and 0 <= b < n_pts and 0 <= c < n_pts and a != b and b != c and a != c:
                tris.append((a, b, c) if ccw else (a, c, b))
    if not tris:
        return None
    return pts, np.asarray(tris, dtype=np.int32)


def _compute_normals(pos: np.ndarray, tris: np.ndarray, crease_angle: float) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Return (positions, normals, indices) with angle-aware crease smoothing.

    Smooths curved surfaces (like cylindrical electrolytic cans) where adjacent face
    normals meet below the crease threshold while keeping sharp >= 45 deg edges crisp.
    """
    tri_pos = pos[tris]  # (T, 3, 3)
    e1 = tri_pos[:, 1] - tri_pos[:, 0]
    e2 = tri_pos[:, 2] - tri_pos[:, 0]
    fn = np.cross(e1, e2)
    lens = np.linalg.norm(fn, axis=1, keepdims=True)
    valid = lens[:, 0] > 1e-18
    if not np.any(valid):
        return (
            np.zeros((0, 3), dtype=np.float32),
            np.zeros((0, 3), dtype=np.float32),
            np.zeros((0,), dtype=np.uint32),
        )
    tri_pos = tri_pos[valid]
    tris = tris[valid]
    fn = fn[valid] / lens[valid]

    cos_thresh = math.cos(crease_angle if crease_angle > 0.05 else math.radians(40.0))
    # Build vertex -> incident triangle list using quantized position keys so
    # duplicated seam vertices smooth identically to OpenCASCADE.
    qpos = np.round(pos * 1e6).astype(np.int64)
    key_to_tris: dict[tuple[int, int, int], list[int]] = {}
    for t_i in range(len(tris)):
        for c_i in range(3):
            k = (int(qpos[tris[t_i, c_i], 0]), int(qpos[tris[t_i, c_i], 1]), int(qpos[tris[t_i, c_i], 2]))
            key_to_tris.setdefault(k, []).append(t_i)

    out_n = np.empty((len(tris), 3, 3), dtype=np.float64)
    for t_i in range(len(tris)):
        f0 = fn[t_i]
        for c_i in range(3):
            k = (int(qpos[tris[t_i, c_i], 0]), int(qpos[tris[t_i, c_i], 1]), int(qpos[tris[t_i, c_i], 2]))
            inc = key_to_tris[k]
            if len(inc) == 1:
                out_n[t_i, c_i] = f0
            else:
                inc_n = fn[inc]
                dots = inc_n @ f0
                acc = inc_n[dots >= cos_thresh].sum(axis=0)
                nlen = float(np.linalg.norm(acc))
                out_n[t_i, c_i] = acc / nlen if nlen > 1e-12 else f0

    out_pos = tri_pos.reshape(-1, 3).astype(np.float32)
    out_n_f = out_n.reshape(-1, 3).astype(np.float32)
    out_idx = np.arange(len(out_pos), dtype=np.uint32)
    return out_pos, out_n_f, out_idx


def parse_wrl(wrl_path: Path) -> list[_VrmlChunk]:
    """Parse a VRML 2.0 file into local GLB-space (meters) triangle chunks grouped by material."""
    text = wrl_path.read_text(encoding="utf-8", errors="ignore")
    if not text.lstrip().startswith("#VRML V2.0"):
        return []
    parser = _VrmlParser(text)
    roots = parser.parse_root()

    grouped: dict[tuple[Any, ...], tuple[_VrmlMat, list[tuple[np.ndarray, np.ndarray, np.ndarray]]]] = {}

    def visit(node: Any, xform: np.ndarray) -> None:
        if not isinstance(node, _VrmlNode):
            return
        if node.kind == "Transform":
            xform = xform @ _transform_matrix(node)
            for child in node.fields.get("children", []):
                visit(child, xform)
        elif node.kind in ("Group", "Collision", "Anchor"):
            for child in node.fields.get("children", []):
                visit(child, xform)
        elif node.kind == "Switch":
            which = int(node.fields.get("whichChoice", -1))
            choices = node.fields.get("choice", [])
            if 0 <= which < len(choices):
                visit(choices[which], xform)
        elif node.kind == "Shape":
            geo = node.fields.get("geometry")
            if not isinstance(geo, _VrmlNode):
                return
            mesh_data: tuple[np.ndarray, np.ndarray] | None = None
            crease = 0.0
            if geo.kind == "IndexedFaceSet":
                mesh_data = _triangulate_ifs(geo)
                crease = float(geo.fields.get("creaseAngle", 0.0) or 0.0)
            elif geo.kind == "Box":
                sz = geo.fields.get("size", [2.0, 2.0, 2.0])
                mesh_data = _box_mesh((float(sz[0]), float(sz[1]), float(sz[2])))
            elif geo.kind == "Cylinder":
                r = float(geo.fields.get("radius", 1.0))
                h = float(geo.fields.get("height", 2.0))
                mesh_data = _cylinder_mesh(r, h)
                crease = 0.6
            elif geo.kind == "Sphere":
                r = float(geo.fields.get("radius", 1.0))
                mesh_data = _sphere_mesh(r)
                crease = 1.5
            if mesh_data is None:
                return
            pts, tris = mesh_data
            rot = xform[:3, :3]
            tr = xform[:3, 3]
            pts_vrml = pts @ rot.T + tr
            if np.linalg.det(rot) < 0.0:
                tris = tris[:, [0, 2, 1]]
            # Convert VRML (0.1 inch, Z-up) -> local GLB (meters, Y-up, Z=-Y_vrml)
            pts_glb = (pts_vrml @ _VRML_TO_GLB_BASIS.T) * VRML_TO_M
            out_pos, out_n, out_idx = _compute_normals(pts_glb, tris, crease)
            if len(out_idx) == 0:
                return
            mat = _extract_material(node.fields.get("appearance"))
            key = mat.key()
            if key not in grouped:
                grouped[key] = (mat, [])
            grouped[key][1].append((out_pos, out_n, out_idx))

    ident = np.eye(4, dtype=np.float64)
    for r in roots:
        visit(r, ident)

    chunks: list[_VrmlChunk] = []
    for mat, parts in grouped.values():
        pos_list, n_list, idx_list = [], [], []
        offset = 0
        for p, n, idx in parts:
            pos_list.append(p)
            n_list.append(n)
            idx_list.append(idx + offset)
            offset += len(p)
        chunks.append(
            _VrmlChunk(
                positions=np.concatenate(pos_list, axis=0),
                normals=np.concatenate(n_list, axis=0),
                indices=np.concatenate(idx_list, axis=0),
                material=mat,
            )
        )
    return chunks


def resolve_model_path(raw_path: str, pcb_dir: Path) -> Path | None:
    """Resolve a KiCad `(model "...")` path including ${KIPRJMOD} and env vars."""
    s = raw_path.replace("${KIPRJMOD}", str(pcb_dir))
    s = os.path.expandvars(s)
    if "$" in s:
        return None
    p = Path(s).expanduser()
    if not p.is_absolute():
        p = pcb_dir / p
    return p


def has_step_sibling(wrl_path: Path) -> bool:
    return any(wrl_path.with_suffix(ext).is_file() for ext in (".step", ".stp", ".STEP", ".STP"))


def _xyz(node: Any, default: tuple[float, float, float]) -> tuple[float, float, float]:
    if not isinstance(node, list):
        return default
    xyz = sexpr.first(node, "xyz")
    if not xyz or len(xyz) < 4:
        return default
    try:
        return (float(xyz[1]), float(xyz[2]), float(xyz[3]))
    except (TypeError, ValueError):
        return default


def _footprint_wrl_models(fp: list[Any], pcb_dir: Path, prefer_step: bool = True) -> list[tuple[Path, tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]]:
    out = []
    for m in sexpr.find(fp, "model"):
        if len(m) < 2:
            continue
        if "hide" in m[2:] or sexpr.scalar(m, "hide") == "yes":
            continue
        raw = str(m[1])
        p = resolve_model_path(raw, pcb_dir)
        if p is None or p.suffix.lower() != ".wrl" or not p.is_file():
            continue
        if prefer_step and has_step_sibling(p):
            continue
        offset = _xyz(sexpr.first(m, "offset"), (0.0, 0.0, 0.0))
        scale = _xyz(sexpr.first(m, "scale"), (1.0, 1.0, 1.0))
        rotate = _xyz(sexpr.first(m, "rotate"), (0.0, 0.0, 0.0))
        out.append((p, offset, scale, rotate))
    return out


def has_unresolved_wrl_models(pcb_ast: list[Any], pcb_path: Path) -> bool:
    """Return True if any footprint references a .wrl file on disk with no .step sibling."""
    pcb_dir = pcb_path.parent
    for fp in sexpr.find(pcb_ast, "footprint"):
        if _footprint_wrl_models(fp, pcb_dir, prefer_step=True):
            return True
    return False


def strip_wrl_models_for_export(pcb_path: Path, out_pcb: Path) -> int:
    """Write a staging copy of `pcb_path` with `.wrl`-only model blocks removed and
    `${KIPRJMOD}` resolved so KiCad 10.99/11 can export all `.step` models without crashing.
    """
    text = pcb_path.read_text(encoding="utf-8")
    pcb_dir = pcb_path.parent
    # First resolve ${KIPRJMOD} so the staging copy finds project-relative STEP models.
    text = text.replace("${KIPRJMOD}", str(pcb_dir))

    removed = 0
    out_parts: list[str] = []
    i = 0
    n = len(text)
    model_pat = re.compile(r'\(model\s+"([^"]+)"')
    while i < n:
        m = model_pat.search(text, i)
        if not m:
            out_parts.append(text[i:])
            break
        raw = m.group(1)
        p = resolve_model_path(raw, pcb_dir)
        strip_this = p is not None and p.suffix.lower() == ".wrl" and not has_step_sibling(p)
        if not strip_this:
            out_parts.append(text[i : m.end()])
            i = m.end()
            continue
        # Walk balanced parens from m.start() to end of (model ...) form.
        out_parts.append(text[i : m.start()])
        depth = 0
        in_str = False
        esc = False
        j = m.start()
        while j < n:
            ch = text[j]
            if in_str:
                if esc:
                    esc = False
                elif ch == "\\":
                    esc = True
                elif ch == '"':
                    in_str = False
            else:
                if ch == '"':
                    in_str = True
                elif ch == "(":
                    depth += 1
                elif ch == ")":
                    depth -= 1
                    if depth == 0:
                        j += 1
                        break
            j += 1
        removed += 1
        i = j

    out_pcb.write_text("".join(out_parts), encoding="utf-8")
    return removed


def append_wrl_models_to_glb(
    raw_comp_glb: Path,
    pcb_ast: list[Any],
    pcb_path: Path,
    y_bot_mm: float,
    y_top_mm: float,
    include_dnp: bool = False,
) -> int:
    """Parse `.wrl` models for any footprint not already exported in `raw_comp_glb`
    and append them directly using KiCad's exact coordinate transforms.
    """
    doc, blob = glb.read_glb(raw_comp_glb)
    refs = {fallback_models.reference(fp) for fp in sexpr.find(pcb_ast, "footprint")} - {""}
    exported = fallback_models._mesh_refs(doc, blob, refs)

    pcb_dir = pcb_path.parent
    bb = glb._BinBuilder()
    bb.buf.extend(blob)
    bb.buffer_views = doc.setdefault("bufferViews", [])
    bb.accessors = doc.setdefault("accessors", [])
    nodes = doc.setdefault("nodes", [])
    scenes = doc.setdefault("scenes", [{"nodes": []}])
    roots = scenes[doc.get("scene", 0)].setdefault("nodes", [])
    meshes = doc.setdefault("meshes", [])
    mats = doc.setdefault("materials", [])

    mesh_cache: dict[Path, int | None] = {}
    mat_cache: dict[tuple[Any, ...], int] = {}
    added_count = 0

    for fp in sexpr.find(pcb_ast, "footprint"):
        attrs = set((sexpr.first(fp, "attr") or [])[1:])
        if not include_dnp and "dnp" in attrs:
            continue
        if attrs & {"board_only", "virtual"}:
            continue
        ref = fallback_models.reference(fp)
        if ref and ref in exported:
            continue
        wrl_models = _footprint_wrl_models(fp, pcb_dir, prefer_step=False)
        if not wrl_models:
            continue
        at = fallback_models.footprint_at(fp)
        if not at or len(at) < 3:
            continue
        fp_x = float(at[1])
        fp_z = float(at[2])
        fp_angle = float(at[3]) if len(at) > 3 else 0.0
        top = sexpr.scalar(fp, "layer", "F.Cu") == "F.Cu"
        y_surf = y_top_mm if top else y_bot_mm
        r_fp = _rot_y(fp_angle) if top else (_rot_y(fp_angle) @ _rot_x(180.0))

        child_indices: list[int] = []
        for wrl_path, offset, scale, rotate in wrl_models:
            if wrl_path not in mesh_cache:
                chunks = parse_wrl(wrl_path)
                if not chunks:
                    mesh_cache[wrl_path] = None
                else:
                    prims = []
                    for ch in chunks:
                        mkey = ch.material.key()
                        if mkey not in mat_cache:
                            mat_cache[mkey] = len(mats)
                            r_lin, g_lin, b_lin = (_srgb_to_linear(c) for c in ch.material.diffuse)
                            alpha = max(0.0, min(1.0, 1.0 - ch.material.transparency))
                            gmat: dict[str, Any] = {
                                "name": f"wrl_{len(mats)}",
                                "pbrMetallicRoughness": {
                                    "baseColorFactor": [r_lin, g_lin, b_lin, alpha],
                                },
                                "doubleSided": True,
                            }
                            if alpha < 0.99:
                                gmat["alphaMode"] = "BLEND"
                            if any(v > 0.01 for v in ch.material.emissive):
                                gmat["emissiveFactor"] = [_srgb_to_linear(c) for c in ch.material.emissive]
                            mats.append(gmat)
                        prims.append(
                            {
                                "mode": 4,
                                "material": mat_cache[mkey],
                                "attributes": {
                                    "POSITION": bb.add(ch.positions, 5126, "VEC3", 34962, True),
                                    "NORMAL": bb.add(ch.normals, 5126, "VEC3", 34962),
                                },
                                "indices": bb.add(ch.indices, 5125, "SCALAR", 34963),
                            }
                        )
                    mesh_cache[wrl_path] = len(meshes)
                    meshes.append({"name": wrl_path.stem, "primitives": prims})

            mesh_idx = mesh_cache[wrl_path]
            if mesh_idx is None:
                continue

            rm_vrml = _rot_z(-rotate[2]) @ _rot_y(-rotate[1]) @ _rot_x(-rotate[0])
            rm_glb = _VRML_TO_GLB_BASIS @ rm_vrml @ _VRML_TO_GLB_BASIS.T
            r_total = r_fp @ rm_glb
            off_local_mm = np.array([offset[0], offset[2], -offset[1]], dtype=np.float64)
            t_mm = np.array([fp_x, y_surf, fp_z], dtype=np.float64) + r_fp @ off_local_mm

            # Scale in VRML local space -> GLB local axes (X, Z, Y)
            sc_glb = [float(scale[0]), float(scale[2]), float(scale[1])]
            node: dict[str, Any] = {
                "mesh": mesh_idx,
                "translation": [float(t_mm[0] * 0.001), float(t_mm[1] * 0.001), float(t_mm[2] * 0.001)],
                "rotation": _mat3_to_quat(r_total),
            }
            if any(abs(v - 1.0) > 1e-6 for v in sc_glb):
                node["scale"] = sc_glb
            if len(wrl_models) == 1:
                if ref:
                    node["name"] = ref
                roots.append(len(nodes))
                nodes.append(node)
            else:
                child_indices.append(len(nodes))
                nodes.append(node)

        if len(wrl_models) > 1 and child_indices:
            parent: dict[str, Any] = {"children": child_indices}
            if ref:
                parent["name"] = ref
            roots.append(len(nodes))
            nodes.append(parent)

        if child_indices or (len(wrl_models) == 1 and mesh_cache.get(wrl_models[0][0]) is not None):
            added_count += 1

    if added_count > 0:
        doc["buffers"] = [{"byteLength": len(bb.buf)}]
        glb.write_glb(raw_comp_glb, doc, bytes(bb.buf))
    return added_count
