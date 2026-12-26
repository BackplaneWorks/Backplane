"""GLB (binary glTF 2.0) utilities for sexcrandr.

Provides:
- Minimal, zero-dependency GLB v2 read/write with 4-byte chunk alignment.
- `split_board_glb`: splits KiCad's `--board-only` GLB into three clean named
  primitives (`board_top`, `board_bot`, `board_edge`) with exact board-aligned
  UVs and tangent frames so Filament's custom `board.mat` shader renders crisp
  copper-under-soldermask micro-relief on both faces and routed FR4 on edges.
- `upgrade_components_glb`: upgrades KiCad's flat GLB component materials into
  realistic PBR (gleaming metals, matte IC epoxy, clearcoated ceramics).
- `write_mesh_glb`: packs indexed triangle meshes (e.g. procedural reflowed
  solder fillets) into a standalone GLB binary.
"""

from __future__ import annotations

import bisect
import hashlib
import io
import json
import math
import re
import struct
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image

from . import markings
from . import materials as finishes
from .textures import laminate_map, laminate_surface

GLB_MAGIC = b"glTF"
CHUNK_JSON = 0x4E4F534A
CHUNK_BIN = 0x004E4942

COMP_DTYPE = {
    5120: np.int8,
    5121: np.uint8,
    5122: np.int16,
    5123: np.uint16,
    5125: np.uint32,
    5126: np.float32,
}
TYPE_NCOMP = {
    "SCALAR": 1,
    "VEC2": 2,
    "VEC3": 3,
    "VEC4": 4,
    "MAT4": 16,
}


def _cross(a, b):
    """np.cross for rows of three, without its axis handling. Parts have many tiny faces."""
    out = np.empty(a.shape, np.result_type(a, b))
    a0, a1, a2 = a[:, 0], a[:, 1], a[:, 2]
    b0, b1, b2 = b[:, 0], b[:, 1], b[:, 2]
    out[:, 0] = a1 * b2 - a2 * b1
    out[:, 1] = a2 * b0 - a0 * b2
    out[:, 2] = a0 * b1 - a1 * b0
    return out


def _lengths(a):
    """np.linalg.norm(a, axis=1) for rows of floats."""
    return np.sqrt(np.add.reduce(a * a, axis=1))


def read_glb(path: Path) -> tuple[dict[str, Any], bytes]:
    data = path.read_bytes()
    magic, version, _ = struct.unpack_from("<4sII", data, 0)
    if magic != GLB_MAGIC or version != 2:
        raise ValueError(f"Not a glTF 2.0 GLB: {path}")
    pos = 12
    gltf: dict[str, Any] = {}
    bin_blob = b""
    while pos + 8 <= len(data):
        clen, ctype = struct.unpack_from("<II", data, pos)
        payload = data[pos + 8 : pos + 8 + clen]
        pos += 8 + clen
        if ctype == CHUNK_JSON:
            gltf = json.loads(payload.decode("utf-8"))
        elif ctype == CHUNK_BIN:
            bin_blob = payload
    return gltf, bin_blob


def write_glb(path: Path, gltf: dict[str, Any], bin_blob: bytes) -> None:
    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    json_pad = (4 - (len(json_bytes) % 4)) % 4
    json_chunk = json_bytes + b" " * json_pad

    bin_pad = (4 - (len(bin_blob) % 4)) % 4
    bin_chunk = bin_blob + b"\x00" * bin_pad

    total_len = 12 + 8 + len(json_chunk) + (8 + len(bin_chunk) if bin_chunk else 0)
    out = bytearray()
    out += struct.pack("<4sII", GLB_MAGIC, 2, total_len)
    out += struct.pack("<II", len(json_chunk), CHUNK_JSON)
    out += json_chunk
    if bin_chunk:
        out += struct.pack("<II", len(bin_chunk), CHUNK_BIN)
        out += bin_chunk
    path.write_bytes(bytes(out))


def _read_accessor(gltf: dict[str, Any], blob: bytes, acc_idx: int) -> np.ndarray:
    acc = gltf["accessors"][acc_idx]
    bv = gltf["bufferViews"][acc["bufferView"]]
    offset = bv.get("byteOffset", 0) + acc.get("byteOffset", 0)
    dtype = COMP_DTYPE[acc["componentType"]]
    ncomp = TYPE_NCOMP[acc["type"]]
    count = acc["count"]
    stride = bv.get("byteStride")
    item_size = np.dtype(dtype).itemsize * ncomp
    if stride and stride != item_size:
        arr = np.empty((count, ncomp), dtype=dtype)
        for i in range(count):
            start = offset + i * stride
            arr[i] = np.frombuffer(blob, dtype=dtype, count=ncomp, offset=start)
        return arr if ncomp > 1 else arr.reshape(-1)
    arr = np.frombuffer(blob, dtype=dtype, count=count * ncomp, offset=offset)
    return arr.reshape((count, ncomp)) if ncomp > 1 else arr


def _triangle_primitives(doc, blob, mesh):
    """Ignore STEP wirework, points and incomplete triangle lists before reading geometry."""
    for prim in mesh.get("primitives", []):
        if prim.get("mode", 4) != 4 or "POSITION" not in prim.get("attributes", {}):
            continue
        pos = _read_accessor(doc, blob, prim["attributes"]["POSITION"])
        idx = (
            _read_accessor(doc, blob, prim["indices"]).astype(np.uint32, copy=False)
            if "indices" in prim
            else np.arange(len(pos), dtype=np.uint32)
        )
        if idx.ndim != 1 or len(idx) < 3 or len(idx) % 3 or idx.max() >= len(pos):
            continue
        yield prim, pos, idx


class _BinBuilder:
    """Packs aligned typed arrays into a single glTF binary buffer."""

    def __init__(self) -> None:
        self.buf = bytearray()
        self.buffer_views: list[dict[str, Any]] = []
        self.accessors: list[dict[str, Any]] = []

    def add(
        self,
        arr: np.ndarray,
        comp_type: int,
        acc_type: str,
        target: int | None = None,
        bounds: bool = False,
    ) -> int:
        raw = np.ascontiguousarray(arr).tobytes()
        pad = (4 - (len(self.buf) % 4)) % 4
        if pad:
            self.buf += b"\x00" * pad
        offset = len(self.buf)
        self.buf += raw
        bv_idx = len(self.buffer_views)
        bv: dict[str, Any] = {"buffer": 0, "byteOffset": offset, "byteLength": len(raw)}
        if target is not None:
            bv["target"] = target
        self.buffer_views.append(bv)

        acc: dict[str, Any] = {
            "bufferView": bv_idx,
            "componentType": comp_type,
            "count": int(arr.shape[0]),
            "type": acc_type,
        }
        if bounds:
            acc["min"] = [float(v) for v in arr.min(axis=0)]
            acc["max"] = [float(v) for v in arr.max(axis=0)]
        acc_idx = len(self.accessors)
        self.accessors.append(acc)
        return acc_idx


def _embed_png(gltf, bb: _BinBuilder, pixels: np.ndarray) -> dict[str, int]:
    stream = io.BytesIO()
    Image.fromarray(pixels).save(stream, format="PNG")
    bb.buf.extend(bytes(-len(bb.buf) % 4))
    data = stream.getvalue()
    view = len(bb.buffer_views)
    bb.buffer_views.append({"buffer": 0, "byteOffset": len(bb.buf), "byteLength": len(data)})
    bb.buf.extend(data)
    images = gltf.setdefault("images", [])
    textures = gltf.setdefault("textures", [])
    textures.append({"source": len(images)})
    images.append({"bufferView": view, "mimeType": "image/png"})
    return {"index": len(textures) - 1}


def split_board_glb(
    board_glb: Path,
    out_glb: Path,
    bbox_mm: list[float],
    stackup: list[Any] | None = None,
) -> dict[str, Any]:
    """Split KiCad `--board-only` GLB into board_top, board_bot, board_edge with UVs & tangents."""
    gltf, blob = read_glb(board_glb)
    x0_m, z0_m, x1_m, z1_m = [v * 0.001 for v in bbox_mm]
    w_m = max(1e-6, x1_m - x0_m)
    h_m = max(1e-6, z1_m - z0_m)

    buckets: dict[str, list[tuple[np.ndarray, np.ndarray, np.ndarray]]] = {
        "board_top": [],
        "board_bot": [],
        "board_edge": [],
    }
    y_min, y_max = float("inf"), float("-inf")

    for mesh in gltf.get("meshes", []):
        for prim, pos, idx in _triangle_primitives(gltf, blob, mesh):
            attrs = prim["attributes"]
            pos = pos.astype(np.float32, copy=False)
            if "NORMAL" in attrs:
                nrm = _read_accessor(gltf, blob, attrs["NORMAL"]).astype(np.float32)
            else:
                nrm = np.zeros_like(pos)
                nrm[:, 1] = 1.0

            y_min = min(y_min, float(pos[:, 1].min()))
            y_max = max(y_max, float(pos[:, 1].max()))

            # glTF is Y-up: +Y = top face, -Y = bottom face. KiCad writes a primitive
            # per face, Blood the whole board as one, so sort the triangles.
            tris = idx.reshape(-1, 3)
            ny = nrm[tris, 1].mean(axis=1)
            sides = np.where(ny > 0.7, 0, np.where(ny < -0.7, 1, 2))
            for side, bucket in enumerate(buckets.values()):
                part = tris[sides == side]
                if len(part) == len(tris):
                    bucket.append((pos, nrm, idx))
                elif len(part):
                    used, local = np.unique(part, return_inverse=True)
                    bucket.append((pos[used], nrm[used], local.reshape(-1).astype(np.uint32)))

    if not any(buckets.values()):
        write_glb(
            out_glb, {"asset": {"version": "2.0"}, "scene": 0, "scenes": [{}]}, b""
        )
        return {"y_bot_mm": 0.0, "y_top_mm": 0.0, "thickness_mm": 0.0}

    bb = _BinBuilder()
    nodes: list[dict[str, Any]] = []
    meshes_out: list[dict[str, Any]] = []
    materials = [
        {
            "name": "board_top_mat",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.4, 0.05, 0.05, 1.0],
                "metallicFactor": 0.0,
                "roughnessFactor": 0.3,
            },
        },
        {
            "name": "board_bot_mat",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.4, 0.05, 0.05, 1.0],
                "metallicFactor": 0.0,
                "roughnessFactor": 0.3,
            },
        },
        {
            "name": "board_edge_mat",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.46, 0.44, 0.28, 1.0],
                "metallicFactor": 0.0,
                "roughnessFactor": 0.68,
            },
        },
    ]
    mat_idx_map = {"board_top": 0, "board_bot": 1, "board_edge": 2}

    for part_name in ("board_top", "board_bot", "board_edge"):
        chunks = buckets[part_name]
        if not chunks:
            continue
        pos_list, nrm_list, idx_list = [], [], []
        v_off = 0
        for p, n, ix in chunks:
            pos_list.append(p)
            nrm_list.append(n)
            idx_list.append(ix + v_off)
            v_off += len(p)
        P = np.concatenate(pos_list, axis=0).astype(np.float32)
        N = np.concatenate(nrm_list, axis=0).astype(np.float32)
        I = np.concatenate(idx_list, axis=0).astype(np.uint32)

        # Normalize normals safely
        nlen = np.linalg.norm(N, axis=1, keepdims=True)
        N = np.where(
            nlen > 1e-6,
            N / np.maximum(nlen, 1e-6),
            np.array([0.0, 1.0, 0.0], dtype=np.float32),
        )

        # Planar UVs: u = (x - x0) / w, v = (z - z0) / h matching top-down PDF rasterization!
        u = np.clip((P[:, 0] - x0_m) / w_m, 0.0, 1.0)
        v = np.clip((P[:, 2] - z0_m) / h_m, 0.0, 1.0)
        UV = np.stack([u, v], axis=-1).astype(np.float32)

        # Tangent frames (VEC4: xyz tangent, w handedness)
        T = np.zeros((len(P), 4), dtype=np.float32)
        if part_name == "board_top":
            # N = (0,+1,0), T = (+1,0,0), B = cross(N,T)*w = (0,0,-1)*w -> w=-1 gives +Z along +V!
            T[:, 0] = 1.0
            T[:, 3] = -1.0
        elif part_name == "board_bot":
            # N = (0,-1,0), T = (+1,0,0), B = cross(N,T)*w = (0,0,+1)*w -> w=+1 gives +Z along +V!
            T[:, 0] = 1.0
            T[:, 3] = 1.0
        else:
            UV[:, 0] = (P[:, 0] + P[:, 2]) / 0.006
            UV[:, 1] = (y_max - P[:, 1]) / max(y_max - y_min, 1e-8)
            # Edge tangent: perpendicular to N in XZ plane
            tx = -N[:, 2]
            tz = N[:, 0]
            tlen = np.sqrt(tx * tx + tz * tz)
            good = tlen > 1e-4
            T[good, 0] = tx[good] / tlen[good]
            T[good, 2] = tz[good] / tlen[good]
            T[~good, 0] = 1.0
            T[:, 3] = 1.0

        pos_acc = bb.add(P, 5126, "VEC3", target=34962, bounds=True)
        nrm_acc = bb.add(N, 5126, "VEC3", target=34962)
        uv_acc = bb.add(UV, 5126, "VEC2", target=34962)
        tan_acc = bb.add(T, 5126, "VEC4", target=34962)
        idx_acc = bb.add(I, 5125, "SCALAR", target=34963)

        mesh_i = len(meshes_out)
        meshes_out.append(
            {
                "name": part_name,
                "primitives": [
                    {
                        "attributes": {
                            "POSITION": pos_acc,
                            "NORMAL": nrm_acc,
                            "TEXCOORD_0": uv_acc,
                            "TANGENT": tan_acc,
                        },
                        "indices": idx_acc,
                        "material": mat_idx_map[part_name],
                    }
                ],
            }
        )
        if part_name == "board_edge":
            # Inward curvature identifies drill walls without darkening
            # convex outline corners. Occlusion grows with depth / radius.
            tri = I.reshape(-1, 3)
            a, b = tri.ravel(), np.roll(tri, -1, axis=1).ravel()
            chord = P[b][:, ::2] - P[a][:, ::2]
            bend = N[a][:, ::2] - N[b][:, ::2]
            curvature = np.sum(chord * bend, axis=1) / np.maximum(np.sum(chord**2, axis=1), 1e-12)
            inward = np.zeros(len(P), np.float32)
            np.maximum.at(inward, a, curvature)
            np.maximum.at(inward, b, curvature)
            visibility = 1 / (1 + (y_max - y_min) * inward * 0.85)
            colors = np.repeat(visibility[:, None], 3, axis=1).astype(np.float32)
            attrs = meshes_out[mesh_i]["primitives"][0]["attributes"]
            attrs["COLOR_0"] = bb.add(colors, 5126, "VEC3", target=34962)
        nodes.append({"name": part_name, "mesh": mesh_i})

    out_gltf = {
        "asset": {"version": "2.0", "generator": "sexcrandr-board"},
        "scene": 0,
        "scenes": [{"nodes": list(range(len(nodes)))}],
        "nodes": nodes,
        "meshes": meshes_out,
        "materials": materials,
        "accessors": bb.accessors,
        "bufferViews": bb.buffer_views,
        "buffers": [{"byteLength": len(bb.buf)}],
    }
    edge = materials[2]["pbrMetallicRoughness"]
    edge["baseColorFactor"] = [1, 1, 1, 1]
    edge["baseColorTexture"] = _embed_png(out_gltf, bb, laminate_map(stackup or []))
    # The routed wall has +V pointing down. Roll its normals towards the
    # adjacent faces over the outer 45 microns, including inside drill bores.
    v = (np.arange(256) + 0.5) / 256
    slope = np.sign(v - 0.5) * np.maximum(0, 1 - np.minimum(v, 1 - v) * (y_max - y_min) / 0.000045)
    bevel = np.stack([np.zeros_like(v), slope, np.ones_like(v)], axis=-1)
    bevel /= np.linalg.norm(bevel, axis=1, keepdims=True)
    materials[2]["normalTexture"] = _embed_png(out_gltf, bb, np.rint((1 + bevel[:, None]) * 127.5).astype(np.uint8))
    edge.update(
        metallicFactor=1.0,
        roughnessFactor=1.0,
        metallicRoughnessTexture=_embed_png(out_gltf, bb, laminate_surface(stackup or [])),
    )
    out_gltf["buffers"][0]["byteLength"] = len(bb.buf)
    write_glb(out_glb, out_gltf, bytes(bb.buf))
    return {
        "y_bot_mm": round(y_min * 1000.0, 4),
        "y_top_mm": round(y_max * 1000.0, 4),
        "thickness_mm": round((y_max - y_min) * 1000.0, 4),
    }


def _node_transform(node: dict[str, Any]) -> np.ndarray:
    if "matrix" in node:
        return np.array(node["matrix"]).reshape(4, 4).T
    x, y, z, w = node.get("rotation", (0, 0, 0, 1))
    skew = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
    transform = np.eye(4)
    transform[:3, :3] = (np.eye(3) + 2 * (w * skew + skew @ skew)) * node.get("scale", (1, 1, 1))
    transform[:3, 3] = node.get("translation", (0, 0, 0))
    return transform


def _unit(n):
    lengths = _lengths(n)[:, None]
    return np.where(lengths > 1.0e-14, n / np.maximum(lengths, 1.0e-14), [0, 1, 0])


def _project_faces(faces, axes, finish):
    """_project for many (p, local, n, idx) of one part and finish at once.

    Each face keeps its own vertices, so the result is the faces' own results
    one after the other. Not for "can", which fits its repeats to each face.
    """
    p, local, n, _ = (faces[0] if len(faces) == 1 else map(np.concatenate, zip(*faces)))
    offsets = np.cumsum([0] + [len(f[0]) for f in faces[:-1]])
    idx = np.concatenate([f[3].astype(np.int64) + o for f, o in zip(faces, offsets)])
    n = _unit(n)
    src, uv, t, ix = _project(local, axes, n, idx, finish)
    return p[src], n[src], uv, t, ix


def _project(local, axes, n, idx, finish):
    """Box unwrap in part space, splitting shared vertices only at chart seams.

    local is in metres, axes rotates world row vectors into the part frame.
    Use the geometric face normal for chart choice even on smoothed bevels.
    """
    a, b, c = idx.reshape(-1, 3).T
    face = _cross(local[b] - local[a], local[c] - local[a])
    plane = np.argmax(abs(face), axis=1)
    # Chart U is the brush direction. On the end face, continue round the corner.
    table = [[2, 1], [0, 2], [0, 1]]
    if finish.direction == "z":
        table = [[2, 1], [2, 0], [0, 1]]
    keys = idx.astype(np.int64) * 6 + np.repeat(plane, 3)
    if finish.direction == "can":
        # Unroll the side wall on an integral number of repeats. Duplicate
        # vertices on triangles straddling atan2's branch cut, not entire rings.
        angle = np.arctan2(local[:, 2], local[:, 0]) / (2 * np.pi)
        seam = (plane != 1) & (np.ptp(angle[idx.reshape(-1, 3)], axis=1) > 0.5)
        keys += 3 * (np.repeat(seam, 3) & (angle[idx] < 0))
    key, indices = np.unique(keys, return_inverse=True)
    src = key // 6
    chart = key % 3
    pairs = np.asarray(table)[chart]
    period = finish.period * 0.001
    uv = np.take_along_axis(local[src], pairs, axis=1) / period
    u, v = axes.T[pairs].transpose(1, 0, 2)
    if finish.direction == "can":
        wall = chart != 1
        theta = angle[src[wall]]
        radius = np.hypot(local[src[wall], 0], local[src[wall], 2])
        repeats = max(1, round(2 * np.pi * radius.max(initial=0) / period))
        uv[wall, 0] = (theta + (key[wall] % 6 >= 3)) * repeats
        u[wall] = np.outer(-np.sin(2 * np.pi * theta), axes[:, 0]) + np.outer(
            np.cos(2 * np.pi * theta), axes[:, 2]
        )
    normal = n[src]
    # Tangent follows constant V. Handedness also handles mirrored instances.
    t = _cross(v, normal)
    bad = _lengths(t) < 1.0e-7
    t[bad] = _cross(u[bad], normal[bad])
    sign = np.where(np.sum(t * u, axis=1) < 0, -1.0, 1.0)[:, None]
    t *= sign / _lengths(t)[:, None]
    return src, uv, np.hstack((t, sign)), indices.ravel().astype(np.uint32)


def _fix_inverted_ic(parts, axes, origin):
    """Flip dead-bug inverted SMD gull-wing IC STEP models 180 deg right-side-up."""
    lo = np.array([local.min(axis=0) for _, _, _, local in parts])
    hi = np.array([local.max(axis=0) for _, _, _, local in parts])
    extent = hi - lo
    area = extent[:, 0] * extent[:, 2]
    body = area.argmax()
    broad = area >= 0.6 * area[body]
    bottom, top = lo[:, 1].min(), hi[:, 1].max()
    height = top - bottom
    if height <= 1e-9:
        return parts, None
    low, high = lo[:, 1] - bottom, top - hi[:, 1]
    margin = np.minimum(0.00018, 0.05 * extent[body, ::2])
    outside = (
        (lo[:, ::2] < lo[body, ::2] - margin) | (hi[:, ::2] > hi[body, ::2] + margin)
    ).any(axis=1)
    leads_above = outside & (hi[:, 1] > hi[broad, 1].max() + 0.03 * height)
    leads_below = outside & (lo[:, 1] < lo[broad, 1].min() - 0.03 * height)
    if not (
        high[broad].min() > low[broad].min() + 0.05 * height
        and leads_above.any()
        and not leads_below.any()
    ):
        return parts, None
    # Proper 180 deg rigid rotation around the IC's local X axis through its bbox centre
    # (det = +1, so triangle winding is preserved and gull-wing feet seat onto the pads).
    center_local = np.array([
        0.5 * (lo[:, 0].min() + hi[:, 0].max()),
        0.5 * (bottom + top),
        0.5 * (lo[:, 2].min() + hi[:, 2].max()),
    ])
    flip_diag = np.array([1.0, -1.0, -1.0])
    axes_inv = np.linalg.inv(axes)
    flip_world = axes @ np.diag(flip_diag) @ axes_inv
    flipped = []
    for prim, _p, idx, local in parts:
        new_local = center_local + (local - center_local) * flip_diag
        new_p = origin + new_local @ axes_inv
        flipped.append((prim, new_p, idx, new_local))
    return flipped, flip_world


def _ic_roles(parts):
    """Infer leads and shallow markings relative to the broad mould faces."""
    lo = np.array([local.min(axis=0) for _, _, _, local in parts])
    hi = np.array([local.max(axis=0) for _, _, _, local in parts])
    extent = hi - lo
    area = extent[:, 0] * extent[:, 2]
    body = area.argmax()
    broad = area >= 0.6 * area[body]
    # Some STEP substitutes are inverted. The lead feet project farther
    # beyond the mould than the etched lettering on the opposite face.
    bottom, top = lo[:, 1].min(), hi[:, 1].max()
    height = top - bottom
    low, high = lo[:, 1] - bottom, top - hi[:, 1]
    if high[broad].min() > low[broad].min() + 0.05 * height:
        low, high = high, low
    # Allow for the draft angle between the lid and the package mould line.
    margin = np.minimum(0.00018, 0.05 * extent[body, ::2])
    outside = (
        (lo[:, ::2] < lo[body, ::2] - margin) | (hi[:, ::2] > hi[body, ::2] + margin)
    ).any(axis=1)
    feet = (low + extent[:, 1] < 0.35 * height) & ~broad
    shallow = high + extent[:, 1] < 0.08 * height
    marks = shallow & (area < 0.25 * area[body])
    # A separate thin heat spreader atop a solid package (e.g. a BGA
    # module) is metal. A single planar face of a STEP mould is not.
    plate = (
        shallow
        & broad
        & (extent[:, 1] > 1e-6)
        & (extent[broad, 1].max() > 0.5 * height)
    )
    return np.select([outside | feet | plate, marks], ["metal", "mark"], default="")


def _assembly_variation(part, family, points):
    """Limit total rigid-body travel to 12% of the smallest land/end clearance (mm)."""
    pads = part.get("lands", ())
    zero = (0.0, 0.0, 0.0, 0)
    if (
        part.get("mount") != "smd"
        or len(pads) != 2
        or not re.fullmatch(r"(?:R|C|L|FB|D)\d+[A-Z]*", part["ref"], re.IGNORECASE)
        or family not in ("resistor", "mlcc", "coil", "diode", "polymer", "led")
        or any(
            p.drill is not None or abs(math.remainder(p.angle, 90)) > 1e-5 for p in pads
        )
    ):
        return zero
    if pads[0].number == pads[1].number:
        return zero
    frame = markings.footprint_frame(part)
    local = (points[:, ::2] * 1000 - part["pos_mm"]) @ frame
    lo, hi = local.min(0), local.max(0)
    centers = np.array([(p.x, p.z) for p in pads])
    half = np.array([p.span() for p in pads]) / 2
    if (
        max((centers + half).max(0) - (centers - half).min(0)) >= 3.5
        or max(hi - lo) >= 3.5
    ):
        return zero
    axis = abs(centers[1] - centers[0]).argmax()
    ends = np.array([lo, hi])
    if centers[0, axis] > centers[1, axis]:
        ends = ends[::-1]
    # Each terminal's two outer corners must already lie on its own land.
    cross = 1 - axis
    margin = half - abs(ends - centers)
    margin[:, cross] = np.minimum(
        margin[:, cross], half[:, cross] - abs(ends[::-1, cross] - centers[:, cross])
    )
    radii = np.array(part.get("corner_ratios", (0, 0))) * 2 * half.min(1)
    # Signed distance inside each rounded land, including its corner arcs.
    q = radii[:, None] - margin
    clearance = (
        radii - np.linalg.norm(np.maximum(q, 0), axis=1) - np.minimum(q.max(1), 0)
    ).min()
    seed = hashlib.blake2s(
        struct.pack("<dd", *part["pos_mm"]) + part["ref"].encode(), digest_size=4
    ).digest()
    tint = seed[3] % 5 - 2 if family == "mlcc" else 0
    if clearance <= 0:
        return 0.0, 0.0, 0.0, tint
    radius = math.hypot(*np.maximum(abs(lo), abs(hi)))
    budget = clearance * 0.12
    move = min(0.020, 0.5 * budget / math.sqrt(2))
    angle = min(0.55, math.degrees(0.5 * budget / max(radius, 1e-9)))
    return (*((v / 127.5 - 1) * cap for v, cap in zip(seed, (move, move, angle))), tint)


def _micro_bevel(points, idx):
    """Replace only verified closed cuboids with a 20 µm rolled edge.

    Test the six pairs of coplanar triangles together, including their shared diagonals.
    Existing fillets, holes, graphics and arbitrary freeform solids pass through.
    """
    if len(idx) != 36:
        return None
    lo, hi = points.min(0), points.max(0)
    size = hi - lo
    if min(size) < 0.00004 or np.any(
        np.minimum(abs(points - lo), abs(points - hi)) > 1e-8
    ):
        return None
    bits = (points > (lo + hi) / 2).astype(int)
    tri = bits[idx].reshape(-1, 3, 3)
    constant = np.ptp(tri, axis=1) == 0
    if not np.all(constant.sum(1) == 1):
        return None
    axis = constant.argmax(1)
    face = 2 * axis + tri[np.arange(12), 0, axis]
    ids = (tri @ [1, 2, 4])[face.argsort()].reshape(6, 2, 3)
    if not np.array_equal(np.sort(face), np.arange(6).repeat(2)):
        return None
    if np.any(np.diff(np.sort(ids, axis=2), axis=2) == 0):
        return None
    shared = (ids[:, 0, :, None] == ids[:, 1, None, :]).any(2)
    if not np.all(shared.sum(1) == 2):
        return None
    diagonal = ids[:, 0][shared].reshape(-1, 2)
    if not np.all((diagonal[:, 0] ^ diagonal[:, 1]) == [6, 6, 5, 5, 3, 3]):
        return None
    # The fallback modeller already uses split planar normals on this template.
    from .fallback_models import _box

    p, n, indices = _box(size[0], size[2], size[1], min(0.000020, min(size) * 0.12))
    return (
        p + [lo[0] + size[0] / 2, lo[1], lo[2] + size[2] / 2],
        n,
        indices.astype(np.uint32),
    )


def _roll_quad_edges(parts, normals, faces, axes, origin):
    """Roll normals only inside a narrow strip on paired planar STEP edges.

    Open shells (e.g. a film on a ceramic substrate) cannot be replaced by
    closed boxes. Keep their exact silhouette and leave unpaired edges alone.
    """
    if not 2 <= len(faces) <= 64:
        return
    # Sort each rectangle into boundary order via its shared triangle diagonal.
    ix = np.array([parts[i][2] for i in faces]).reshape(-1, 2, 3)
    matches = ix[:, 0, :, None] == ix[:, 1, None, :]
    if not np.all(matches.sum((1, 2)) == 2):
        return
    row = np.arange(len(faces))
    start = (~matches.any(2)).argmax(1)
    opposite = (~matches.any(1)).argmax(1)
    order = np.column_stack(
        [
            ix[row, 0, start],
            ix[row, 0, (start + 1) % 3],
            ix[row, 1, opposite],
            ix[row, 0, (start + 2) % 3],
        ]
    )
    q = np.array([parts[i][3][ids] for i, ids in zip(faces, order)])
    edge = np.roll(q, -1, axis=1) - q
    length = np.linalg.norm(edge, axis=2)
    direction = edge / np.maximum(length[..., None], 1e-12)
    normal = _cross(direction[:, 0], direction[:, 1])
    valid = (
        (length.min(1) > 1e-5)
        & (_lengths(normal) > 0.99999)
        & (abs(edge[:, 0] + edge[:, 2]).max(1) < 1e-8)
    )
    # Pair reversed, coincident edges at sub-micron precision, never across materials.
    corners = np.rint(q * 1e8).astype(np.int64)
    _, ids = np.unique(corners.reshape(-1, 3), axis=0, return_inverse=True)
    ids = ids.reshape(-1, 4)
    following = np.roll(ids, -1, axis=1)
    keys = np.minimum(ids, following) * ids.size + np.maximum(ids, following)
    _, pair, counts = np.unique(keys, return_inverse=True, return_counts=True)
    pairs = np.flatnonzero(counts[pair.ravel()] == 2)
    if not len(pairs):
        return
    a, b = pairs[pair.ravel()[pairs].argsort()].reshape(-1, 2).T
    f, g = a // 4, b // 4
    cosine = (normal[f] * normal[g]).sum(1)
    sharp = (
        valid[f]
        & valid[g]
        & (ids.ravel()[a] == following.ravel()[b])
        & (cosine < math.cos(math.radians(42)))
        & (cosine > -0.95)
    )
    if not sharp.any():
        return
    neighbors = np.zeros_like(q)
    neighbors.reshape(-1, 3)[a[sharp]] = normal[g[sharp]]
    neighbors.reshape(-1, 3)[b[sharp]] = normal[f[sharp]]
    outer = normal[:, None] + neighbors + np.roll(neighbors, 1, axis=1)
    width = np.minimum(0.000018, length.min(1) * 0.18)
    inside = q + (direction - np.roll(direction, 1, axis=1)) * width[:, None, None]
    indices = np.array(
        [4, 5, 6, 4, 6, 7]
        + [
            j
            for k in range(4)
            for j in (k, (k + 1) % 4, k + 4, (k + 1) % 4, (k + 1) % 4 + 4, k + 4)
        ],
        dtype=np.uint32,
    )
    sign = np.sign(np.linalg.det(axes))
    for j in np.unique(np.r_[f[sharp], g[sharp]]):
        i = faces[j]
        local = np.vstack((q[j], inside[j]))
        parts[i] = (parts[i][0], origin + local @ axes.T, indices, local)
        normals[i] = np.vstack((outer[j], np.tile(normal[j], (4, 1)))) @ axes.T * sign


def _bevel_bodies(parts, normals, mats, axes, origin):
    """Keep material boundaries. A cuboid may be one WRL solid or six STEP quads."""
    by_material = {}
    for i, (prim, _, idx, _) in enumerate(parts):
        if len(idx) in (6, 36):
            by_material.setdefault(prim.get("material"), []).append(i)
    for material, members in by_material.items():
        mat = mats[material] if material is not None else {}
        pbr = mat.get("pbrMetallicRoughness", {})
        if (
            mat.get("alphaMode", "OPAQUE") != "OPAQUE"
            or "baseColorTexture" in pbr
            or pbr.get("baseColorFactor", [1, 1, 1, 1])[3] < 1
        ):
            continue
        faces = [i for i in members if len(parts[i][2]) == 6]
        _roll_quad_edges(parts, normals, faces, axes, origin)
        for i in members:
            prim, _, idx, local = parts[i]
            if len(idx) != 36:
                continue
            bevel = _micro_bevel(local, idx)
            if bevel is None:
                continue
            local, n, idx = bevel
            if np.linalg.det(axes) < 0:
                idx = idx.reshape(-1, 3)[:, ::-1].ravel()
            parts[i] = (prim, origin + local @ axes.T, idx, local)
            normals[i] = n @ axes.T


def _marking_family(part, family):
    if part.get("mount") != "smd":
        return None
    prefix = re.match("[A-Z]*", part["ref"].upper())[0]
    if prefix in ("U", "IC") and family in ("ic", "generic"):
        if (
            re.search("sot[-_ ]?23", part.get("footprint", ""), re.IGNORECASE)
            and part.get("pad_count", 0) < 5
        ):
            return None
        return "ic"
    if part.get("pad_count", 2) != 2:
        return None
    if prefix == "C" and re.search(
        r"tant|cp[_-]eia", part.get("footprint", ""), re.IGNORECASE
    ):
        return "polymer"
    if {"R": "resistor", "L": "coil", "D": "diode"}.get(prefix) == family:
        return family
    return None


def _copy_texture(gltf, blob, index, out, bb):
    """Preserve the original image, sampler and UV mapping on textured model faces."""
    tex = gltf["textures"][index]
    image = dict(gltf["images"][tex["source"]])
    if "bufferView" in image:
        view = gltf["bufferViews"][image["bufferView"]]
        start = view.get("byteOffset", 0)
        bb.buf.extend(bytes(-len(bb.buf) % 4))
        image["bufferView"] = len(bb.buffer_views)
        bb.buffer_views.append(
            {
                "buffer": 0,
                "byteOffset": len(bb.buf),
                "byteLength": view["byteLength"],
            }
        )
        bb.buf.extend(blob[start : start + view["byteLength"]])
    images = out.setdefault("images", [])
    images.append(image)
    maps = out.setdefault("textures", [])
    maps.append({**tex, "source": len(images) - 1})
    if "sampler" in tex:
        out["samplers"] = gltf["samplers"]
    return len(maps) - 1


def _resolve_coplanar_zfighting(parts, keys):
    """Auto-separate coplanar same-facing faces of different materials within a component.

    Many real-world WRL/STEP CAD models place metallic end-caps, leads, or polarity bands
    at the exact same plane (0.000 mm offset) as the dielectric body, causing sawtooth
    z-fighting in any depth-buffered renderer.  We detect overlapping coplanar patches
    between different resolved finishes and nudge the physically outer surface (markings >
    metals > dielectrics, tie-broken by smaller patch area) outward by 15 um along its
    normal, keeping split-vertex meshes watertight by moving all coplanar vertices in the
    patch footprint together.
    """
    if len(parts) < 2 or len(set(keys)) < 2:
        return parts

    def _tier(key: str) -> int:
        if key in ("white_ink", "laser", "ink"):
            return 2
        mat = finishes.LIBRARY.get(key)
        if mat is not None and mat.metal:
            return 1
        return 0

    # Extract planar face patches per primitive.
    # Patch entry: (prim_idx, key, tier, normal, d, mn, mx, area)
    patches = []
    for i, (_, p, idx, _) in enumerate(parts):
        if len(idx) < 3:
            continue
        tris = idx.reshape(-1, 3)
        tp = p[tris]
        cross = _cross(tp[:, 1] - tp[:, 0], tp[:, 2] - tp[:, 0])
        dbl_area = _lengths(cross)
        valid = dbl_area > 1e-12
        if not np.any(valid):
            continue
        tp = tp[valid]
        area_v = dbl_area[valid] * 0.5
        fn = cross[valid] / dbl_area[valid, None]
        d_v = (tp[:, 0] * fn).sum(axis=1)

        # Quantize normal (~1.1 deg) and plane offset (10 um) to cluster coplanar faces.
        q_n = np.rint(fn * 50.0).astype(np.int64)
        q_d = np.rint(d_v * 1.0e5).astype(np.int64)
        buckets: dict[tuple[int, int, int, int], list[int]] = {}
        for t_i, bk in enumerate(zip(*q_n.T.tolist(), q_d.tolist())):
            buckets.setdefault(bk, []).append(t_i)

        key = keys[i]
        tier = _tier(key)
        for t_ids in buckets.values():
            sel = np.asarray(t_ids, dtype=np.intp)
            w = area_v[sel]
            tot_area = float(w.sum())
            n_avg = (fn[sel] * w[:, None]).sum(axis=0)
            n_len = float(np.linalg.norm(n_avg))
            if n_len < 1e-12:
                continue
            n_avg /= n_len
            pts = tp[sel].reshape(-1, 3)
            d_avg = float((pts @ n_avg).mean())
            patches.append((i, key, tier, n_avg, d_avg, pts.min(axis=0), pts.max(axis=0), tot_area))

    if len(patches) < 2:
        return parts

    # Detect coplanar same-facing overlapping patches across different finishes.
    # shifts[prim_idx] -> list of (normal, d, mn, mx)
    shifts: dict[int, list[tuple[np.ndarray, float, np.ndarray, np.ndarray]]] = {}
    n_patches = len(patches)
    # Only planes within 3 um can collide. Keep original pair order so
    # deduplication selects the same representative for nearly equal normals.
    ordered = sorted(range(n_patches), key=lambda i: patches[i][4])
    offsets = [patches[i][4] for i in ordered]
    for a in range(n_patches):
        ia, ka, ta, na, da, mna, mxa, area_a = patches[a]
        lo = bisect.bisect_left(offsets, da - 3.01e-6)
        hi = bisect.bisect_right(offsets, da + 3.01e-6)
        for b in sorted(i for i in ordered[lo:hi] if i > a and patches[i][1] != ka and patches[i][0] != ia):
            ib, kb, tb, nb, db, mnb, mxb, area_b = patches[b]
            if float(na @ nb) < 0.995:
                continue
            if abs(da - db) > 3.0e-6:
                continue
            overlap = np.minimum(mxa, mxb) - np.maximum(mna, mnb)
            if np.any(overlap < -2.0e-5) or int((overlap > 1.0e-6).sum()) < 2:
                continue
            # Higher tier wins; tie-break by smaller area, then primitive index.
            a_rank = (ta, -round(area_a, 9), ia)
            b_rank = (tb, -round(area_b, 9), ib)
            if a_rank > b_rank:
                shifts.setdefault(ia, []).append((na, da, mna, mxa))
            else:
                shifts.setdefault(ib, []).append((nb, db, mnb, mxb))

    if not shifts:
        return parts

    offset_m = 1.5e-5  # 15 um outward separation (~150x 24-bit depth epsilon at macro range)
    updated = list(parts)
    for i, entries in shifts.items():
        prim, p, idx, local = updated[i]
        p_new = p.copy()
        # Deduplicate plane normals per vertex so overlapping conflict checks never double-shift.
        applied: dict[tuple[int, int, int, int], tuple[np.ndarray, float, np.ndarray, np.ndarray]] = {}
        for n, d, mn, mx in entries:
            pk = (round(float(n[0]) * 50), round(float(n[1]) * 50), round(float(n[2]) * 50), round(float(d) * 1e5))
            if pk not in applied:
                applied[pk] = (n, d, mn.copy(), mx.copy())
            else:
                an, ad, amn, amx = applied[pk]
                applied[pk] = (an, ad, np.minimum(amn, mn), np.maximum(amx, mx))
        for n, d, mn, mx in applied.values():
            on_plane = np.abs(p @ n - d) < 4.0e-6
            in_box = np.all((p >= mn - 2.5e-5) & (p <= mx + 2.5e-5), axis=1)
            sel = on_plane & in_box
            if np.any(sel):
                p_new[sel] += n * offset_m
        updated[i] = (prim, p_new, idx, local)
    return updated


def upgrade_components_glb(
    comp_glb: Path,
    out_glb: Path,
    *,
    components: list[dict] | None = None,
    material_overrides: finishes.Overrides | None = None,
    assembly_realism: bool = True,
) -> int:
    """Assign finishes per instance, then batch identical finishes in board space."""
    gltf, blob = read_glb(comp_glb)
    metadata = {p["ref"]: p for p in components or []}
    groups = {}
    instances = {}

    def visit(index, parent, ref="", frame=None):
        node = gltf["nodes"][index]
        world = parent @ _node_transform(node)
        name = node.get("name", "")
        if name and (
            name in metadata or not ref and re.fullmatch(r"[A-Za-z]+\d+[A-Za-z]*", name)
        ):
            ref, frame = name, world
        for child in node.get("children", []):
            visit(child, world, ref, frame)
        if "mesh" not in node:
            return
        mesh = gltf["meshes"][node["mesh"]]
        if frame is None:
            frame = world
        # One placement can contain several child meshes, including a separate
        # text solid. Resolve geometry, roles and placement once per instance.
        instances.setdefault(id(frame), (ref, frame, []))[2].append((mesh, world, name))

    for root in gltf["scenes"][gltf.get("scene", 0)].get("nodes", []):
        visit(root, np.eye(4))

    decals = markings.Decals()
    for ref, frame, children in instances.values():
        part = metadata.get(ref, {})
        fp = part.get("footprint", "")
        model = " ".join(
            f"{m.get('name', '')} {name if name != ref else ''}"
            for m, _, name in children
        )
        family = finishes.package(ref, fp, model, part.get("mount", ""))
        # A magnetic shield is part of the ferrite package, not a connector shell.
        if (
            family == "shield"
            and re.match(r"L\d", ref, re.IGNORECASE)
            and re.search("inductor|shielded", fp, re.IGNORECASE)
        ):
            family = "coil"
        if family == "generic" and re.match(r"IC\d", ref, re.IGNORECASE):
            family = "ic"
        axes = frame[:3, :3] / np.linalg.norm(frame[:3, :3], axis=0)
        parts, normals = [], []
        for mesh, world, _ in children:
            linear = world[:3, :3]
            normal_matrix = np.linalg.inv(linear)
            mirror = np.linalg.det(linear) < 0
            for prim, pos, idx in _triangle_primitives(gltf, blob, mesh):
                p = pos @ linear.T + world[:3, 3]
                if mirror:
                    idx = idx.reshape(-1, 3)[:, [0, 2, 1]].ravel()
                parts.append((prim, p, idx, (p - frame[:3, 3]) @ axes))
                attrs = prim["attributes"]
                if "NORMAL" in attrs:
                    n = _read_accessor(gltf, blob, attrs["NORMAL"]) @ normal_matrix
                else:
                    a, b, c = idx.reshape(-1, 3).T
                    face = _cross(p[b] - p[a], p[c] - p[a])
                    n = np.zeros_like(p)
                    for vertices in (a, b, c):
                        np.add.at(n, vertices, face)
                normals.append(n)
        if not parts:
            continue
        procedural = model.startswith("procedural ")
        if not procedural:
            _bevel_bodies(parts, normals, gltf.get("materials", []), axes, frame[:3, 3])
        if family == "ic":
            parts, ic_flip = _fix_inverted_ic(parts, axes, frame[:3, 3])
            if ic_flip is not None:
                normals = [n @ ic_flip.T for n in normals]
        roles = _ic_roles(parts) if family == "ic" else None
        marking = _marking_family(part, family)
        # Procedural packages only have a generated locator dot. Keep that
        # geometry, never duplicate it. Authored STEP/WRL marks veto the entire overlay.
        if not procedural and roles is not None and "mark" in roles:
            marking = None
        tint = 0
        if assembly_realism and part.get("lands"):
            dx, dz, yaw, tint = _assembly_variation(
                part, family, np.concatenate([p for _, p, _, _ in parts])
            )
            if yaw or dx or dz:
                pivot = np.array([part["pos_mm"][0], 0, part["pos_mm"][1]]) * 0.001
                move = np.array([dx, 0, dz]) * 0.001
                c, s = math.cos(math.radians(yaw)), math.sin(math.radians(yaw))
                rotation = np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])
                parts = [
                    (pr, (p - pivot) @ rotation.T + pivot + move, ix, local)
                    for pr, p, ix, local in parts
                ]
                normals = [n @ rotation.T for n in normals]
                axes = rotation @ axes
                part = {**part, "rot_deg": part.get("rot_deg", 0) + yaw}
                if "pin1_mm" in part:
                    pin = np.asarray(part["pin1_mm"]) - part["pos_mm"]
                    part["pin1_mm"] = (
                        pin @ rotation[::2, ::2].T + part["pos_mm"] + [dx, dz]
                    )
        surfaces, keys = [], []
        has_pin = False
        resolved_info = []
        for i, (prim, p, idx, local) in enumerate(parts):
            mat = gltf["materials"][prim["material"]] if "material" in prim else {}
            pbr = mat.get("pbrMetallicRoughness", {})
            r, g, b, alpha = pbr.get("baseColorFactor", [0.5, 0.5, 0.5, 1])
            base_map = pbr.get("baseColorTexture")
            uv_set = f"TEXCOORD_{base_map.get('texCoord', 0)}" if base_map else None
            rgb = (r, g, b)
            source = mat.get("name", "")
            inferred = finishes.classify(
                family,
                rgb,
                float(local[:, 1].mean()) * 1000,
                source=source,
                role=roles[i] if roles is not None else "",
            )
            key = finishes.resolve(inferred, source, ref, fp, material_overrides or {})
            resolved_info.append((mat, pbr, alpha, base_map, uv_set, source, inferred, key))

        parts = _resolve_coplanar_zfighting(parts, [info[7] for info in resolved_info])
        plain = {}

        for i, (prim, p, idx, local) in enumerate(parts):
            attrs = prim["attributes"]
            n = normals[i]
            mat, pbr, alpha, base_map, uv_set, source, inferred, key = resolved_info[i]
            if marking:
                if procedural and source == "laser":
                    has_pin = True
                elif (
                    key in ("laser", "white_ink")
                    or inferred == "laser"
                    or base_map is not None
                    or (
                        pbr.get("metallicFactor", 0) > 0.5
                        and not finishes.LIBRARY[key].metal
                    )
                    or re.search(
                        r"band|stripe|polarity|marking|lettering|heat.?spreader",
                        source,
                        re.IGNORECASE,
                    )
                    or mat.get("alphaMode", "OPAQUE") != "OPAQUE"
                    or alpha < 1
                ):
                    marking = None
                else:
                    surfaces.append((prim, p, idx))
                    # A dark or overridden heat spreader can otherwise be classified as epoxy.
                    keys.append(
                        "steel"
                        if not procedural and roles is not None and roles[i] == "metal"
                        else key
                    )
            # For SMD aluminum electrolytic cans, keep the deep-drawn cylindrical body smooth satin
            # ("aluminium") while splitting the flat upward-facing stamped top cap onto fine linearly
            # brushed "aluminium_top" so top-face brush grain and smooth sidewalls match real caps.
            sub_splits = [(key, idx)]
            if family == "can" and key == "aluminium" and len(idx) >= 3:
                tris = idx.reshape(-1, 3)
                a, b, c = tris.T
                face_n = _cross(local[b] - local[a], local[c] - local[a])
                face_len = _lengths(face_n)
                face_ny = np.where(
                    face_len > 1.0e-14,
                    face_n[:, 1] / np.maximum(face_len, 1.0e-14),
                    0.0,
                )
                tri_y = local[tris, 1].mean(axis=1)
                top_y = float(local[:, 1].max())
                top_mask = (face_ny > 0.82) & (tri_y > top_y - 0.00035)
                if top_mask.any() and not top_mask.all():
                    sub_splits = [
                        ("aluminium", tris[~top_mask].ravel()),
                        ("aluminium_top", tris[top_mask].ravel()),
                    ]
                elif top_mask.all():
                    sub_splits = [("aluminium_top", idx)]
            for split_key, split_idx in sub_splits:
                f = finishes.LIBRARY[split_key]
                authored = prim["material"] if base_map and uv_set in attrs else None
                batch = (
                    split_key,
                    rgb if f.tint else None,
                    alpha,
                    mat.get("doubleSided", False),
                    mat.get("alphaMode", "OPAQUE"),
                    tint if split_key in ("mlcc_tan", "mlcc_grey") else 0,
                    authored,
                )
                chunks = groups.setdefault(batch, [])
                if authored is None and f.direction != "can":
                    plain.setdefault(batch, []).append((p, local, n, split_idx))
                    continue
                unit = _unit(n)
                src, uv, t, ix = _project(local, axes, unit, split_idx, f)
                if authored is not None:
                    uv = _read_accessor(gltf, blob, attrs[uv_set])[src]
                    if np.issubdtype(uv.dtype, np.integer):
                        uv = uv / np.iinfo(uv.dtype).max
                chunks.append((p[src], unit[src], uv, t, ix))
        for batch, faces in plain.items():
            groups[batch].append(_project_faces(faces, axes, finishes.LIBRARY[batch[0]]))

        if marking and surfaces:
            decals.add(part, marking, surfaces, keys, has_pin=has_pin)

    bb = _BinBuilder()
    primitives, materials = [], []
    out = {
        "asset": {"version": "2.0", "generator": "sexcrandr-components"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "components", "mesh": 0}],
        "meshes": [{"primitives": primitives}],
        "materials": materials,
        "accessors": bb.accessors,
        "bufferViews": bb.buffer_views,
    }
    textures = {}
    source_maps = {}
    extensions = set()
    for (key, rgb, alpha, double, mode, tint, authored), chunks in groups.items():
        f = finishes.LIBRARY[key]
        mat = finishes.material(key, rgb, alpha)
        mat.update(doubleSided=double, alphaMode=mode)
        if tint:
            color = mat["pbrMetallicRoughness"]["baseColorFactor"]
            color[:3] = [
                v * (1 + tint * delta)
                for v, delta in zip(color, (0.0175, 0.013, 0.008))
            ]
        extensions.update(mat.get("extensions", {}))
        if authored is not None:
            original = gltf["materials"][authored]["pbrMetallicRoughness"]
            base = original["baseColorTexture"]
            index = base["index"]
            if index not in source_maps:
                source_maps[index] = _copy_texture(gltf, blob, index, out, bb)
            mat["pbrMetallicRoughness"].update(
                baseColorTexture={**base, "index": source_maps[index], "texCoord": 0},
                baseColorFactor=original.get("baseColorFactor", [1, 1, 1, 1]),
            )
            extensions.update(base.get("extensions", {}))
        else:
            if f.detail not in textures:
                normal, mr = finishes.detail_maps(f.detail)
                textures[f.detail] = (
                    _embed_png(out, bb, normal),
                    _embed_png(out, bb, mr),
                    mr,
                )
            normal_map, surface_map, mr = textures[f.detail]
            finishes.normalize_roughness(mat, mr)
            mat["normalTexture"] = {**normal_map, "scale": f.strength}
            mat["pbrMetallicRoughness"]["metallicRoughnessTexture"] = surface_map
        attrs = {}
        for i, (attr, kind) in enumerate(
            (
                ("POSITION", "VEC3"),
                ("NORMAL", "VEC3"),
                ("TEXCOORD_0", "VEC2"),
                ("TANGENT", "VEC4"),
            )
        ):
            data = np.concatenate([c[i] for c in chunks]).astype(np.float32)
            attrs[attr] = bb.add(data, 5126, kind, 34962, bounds=i == 0)
        offset, indices = 0, []
        for points, _, _, _, ix in chunks:
            indices.append(ix + offset)
            offset += len(points)
        primitives.append(
            {
                "attributes": attrs,
                "indices": bb.add(np.concatenate(indices), 5125, "SCALAR", 34963),
                "material": len(materials),
            }
        )
        materials.append(mat)
    if decals.groups:
        texture = _embed_png(out, bb, markings.atlas())
        for ink, (color, roughness), pos, normal, uv, indices in decals.batches():
            primitives.append(
                {
                    "material": len(materials),
                    "attributes": {
                        "POSITION": bb.add(
                            pos.astype(np.float32), 5126, "VEC3", 34962, bounds=True
                        ),
                        "NORMAL": bb.add(
                            normal.astype(np.float32), 5126, "VEC3", 34962
                        ),
                        "TEXCOORD_0": bb.add(
                            uv.astype(np.float32), 5126, "VEC2", 34962
                        ),
                    },
                    "indices": bb.add(indices.astype(np.uint32), 5125, "SCALAR", 34963),
                }
            )
            materials.append(
                {
                    "name": "marking_" + ink,
                    "alphaMode": "BLEND",
                    "pbrMetallicRoughness": {
                        "baseColorFactor": color,
                        "baseColorTexture": texture,
                        "metallicFactor": 0.0,
                        "roughnessFactor": roughness,
                    },
                }
            )
    if extensions:
        out["extensionsUsed"] = sorted(extensions)
    if not primitives:
        write_glb(out_glb, {"asset": out["asset"], "scene": 0, "scenes": [{}]}, b"")
        return 0
    out["buffers"] = [{"byteLength": len(bb.buf)}]
    write_glb(out_glb, out, bytes(bb.buf))
    return len(primitives)


def write_mesh_glb(
    out_glb: Path,
    positions: np.ndarray,
    normals: np.ndarray,
    indices: np.ndarray,
    material: dict[str, Any],
    node_name: str = "solder_joints",
    *,
    uv: np.ndarray | None = None,
    tangents: np.ndarray | None = None,
    maps: tuple[np.ndarray, np.ndarray] | None = None,
) -> None:
    """Write a single indexed triangle mesh into a standalone glTF 2.0 GLB."""
    bb = _BinBuilder()
    pos_acc = bb.add(positions.astype(np.float32), 5126, "VEC3", target=34962, bounds=True)
    nrm_acc = bb.add(normals.astype(np.float32), 5126, "VEC3", target=34962)
    idx_acc = bb.add(indices.astype(np.uint32), 5125, "SCALAR", target=34963)

    gltf = {
        "asset": {"version": "2.0", "generator": "sexcrandr-solder"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": node_name, "mesh": 0}],
        "meshes": [
            {
                "name": node_name,
                "primitives": [
                    {
                        "attributes": {"POSITION": pos_acc, "NORMAL": nrm_acc},
                        "indices": idx_acc,
                        "material": 0,
                    }
                ],
            }
        ],
        "materials": [material],
        "accessors": bb.accessors,
        "bufferViews": bb.buffer_views,
        "buffers": [{"byteLength": len(bb.buf)}],
    }
    if uv is not None:
        attrs = gltf["meshes"][0]["primitives"][0]["attributes"]
        attrs["TEXCOORD_0"] = bb.add(uv.astype(np.float32), 5126, "VEC2", 34962)
        if tangents is not None:
            attrs["TANGENT"] = bb.add(tangents.astype(np.float32), 5126, "VEC4", 34962)
        if maps:
            material["normalTexture"] = _embed_png(gltf, bb, maps[0])
            material["pbrMetallicRoughness"]["metallicRoughnessTexture"] = _embed_png(gltf, bb, maps[1])
    gltf["buffers"][0]["byteLength"] = len(bb.buf)
    write_glb(out_glb, gltf, bytes(bb.buf))


def component_triangles(path: Path) -> np.ndarray:
    """Read the board-space batches emitted by upgrade_components_glb."""
    doc, blob = read_glb(path)
    triangles = []
    for mesh in doc.get("meshes", []):
        for prim, p, idx in _triangle_primitives(doc, blob, mesh):
            if "material" in prim and doc["materials"][prim["material"]].get("name", "").startswith("marking_"):
                continue
            triangles.append(p[idx.reshape(-1, 3)])
    return np.concatenate(triangles) if triangles else np.empty((0, 3, 3))
