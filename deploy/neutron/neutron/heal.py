"""Turn nearly-right arguments into right ones, and the rest into an error that lists what is valid."""
from __future__ import annotations

import re
from typing import Any, Iterable

from . import board, sexpr
from .errors import NeutronError, close, unknown
from .ops import KEY_ALIASES, OP_ALIASES, Op

TECH_LAYERS = {
    "F.SilkS": "F.Silkscreen", "B.SilkS": "B.Silkscreen", "F.CrtYd": "F.Courtyard", "B.CrtYd": "B.Courtyard",
    "F.Adhes": "F.Adhesive", "B.Adhes": "B.Adhesive", "Dwgs.User": "User.Drawings", "Cmts.User": "User.Comments",
    "Eco1.User": "User.Eco1", "Eco2.User": "User.Eco2",
}
LIST_KEYS = frozenset(("nets", "refs", "layers", "types", "pts", "start_layers", "end_layers", "clear_layers", "exclude_refs", "high_speed_nets", "prefer_dirs", "sides", "radii"))
POINT_KEYS = frozenset(("start_p", "start_n", "end_p", "end_n"))


def as_list(v: Any) -> list[Any]:
    """A scalar becomes a one-item list; "A, B" becomes two items."""
    if v is None:
        return []
    if isinstance(v, str):
        return [s.strip() for s in v.split(",") if s.strip()]
    if isinstance(v, (list, tuple, set, frozenset)):
        return sorted(v) if isinstance(v, (set, frozenset)) else list(v)
    return [v]


def number(v: Any, what: str) -> float:
    """1.5, "1.5", "1.5mm" and "60mil" are all lengths in mm."""
    if isinstance(v, bool):
        raise NeutronError(f"{what} must be a number, not {v}")
    if isinstance(v, (int, float)):
        f = float(v)
    else:
        m = re.fullmatch(r"\s*([-+]?[0-9]*\.?[0-9]+(?:[eE][-+]?\d+)?)\s*(mm|mil|um|in|inch|deg)?\s*", str(v))
        if not m:
            raise NeutronError(f"{what} must be a number in mm, got {v!r}")
        f = float(m[1]) * {"mil": 0.0254, "um": 0.001, "in": 25.4, "inch": 25.4}.get(m[2] or "", 1.0)
    if f != f or f in (float("inf"), float("-inf")):
        raise NeutronError(f"{what} must be a finite number")
    return f


# ------------------------------------------------------------------ Names on a document

def refs_of(ast: list[Any]) -> list[str]:
    tag = "footprint" if ast[0] == "kicad_pcb" else "symbol"
    return [r for r in (sexpr.get_property(n, "Reference") for n in sexpr.find(ast, tag)) if r]


def ref(ast: list[Any], name: Any) -> str:
    """An existing reference, whatever its case."""
    r, have = str(name).strip(), refs_of(ast)
    if r in have:
        return r
    same = [h for h in have if h.lower() == r.lower()]
    if len(same) == 1:
        return same[0]
    raise unknown("reference", r, have)


def _norm_net(n: str) -> str:
    return re.sub(r"[\s_\-]+", "_", n.strip().lstrip("/+")).lower()


def net(names: Iterable[str], name: Any, must_exist: bool = True) -> str:
    """An existing net: exact, with or without its leading "/" or "+", or in another case."""
    n, have = str(name).strip(), {x for x in names if x}
    hit = board.resolve(have, n)
    if hit in have:
        return hit
    same = sorted(h for h in have if h.lower() == n.lower()) or sorted(h for h in have if _norm_net(h) == _norm_net(n))
    if len(same) == 1:
        return same[0]
    if len(same) > 1:
        raise NeutronError(f"Net {n!r} is ambiguous: {', '.join(same[:6])}")
    if must_exist:
        raise unknown("net", n, have)
    return n


def layers_on(ast: list[Any]) -> list[str]:
    table = sexpr.first(ast, "layers") or []
    names = [str(row[1]) for row in table[1:] if isinstance(row, list) and len(row) > 1]
    return names or [*board.copper_layers(ast), "F.SilkS", "B.SilkS", "F.Mask", "B.Mask", "Edge.Cuts"]


def layer(have: Iterable[str], name: Any) -> str:
    """"top", "L2", "f.cu", "In1" and "F.Silkscreen" are all layers the board may have."""
    from .pcb import norm_layer
    raw, have = str(name).strip(), list(have)
    if raw in ("*.Cu", "F&B.Cu", "*.Mask", "*.Paste", "*.SilkS"):
        return raw
    copper = [h for h in have if h.endswith(".Cu")]
    # "L2" counts copper from the top of this board, so the last one is always B.Cu.
    m = re.fullmatch(r"[lL](\d+)", raw)
    if m and copper:
        i = int(m[1])
        if 1 <= i <= len(copper):
            return copper[i - 1]
        raise unknown("layer", raw, copper)
    cand = norm_layer(raw)
    low = {h.lower(): h for h in have}
    for short, long in TECH_LAYERS.items():
        if short in have:
            low.setdefault(long.lower(), short)
    hit = low.get(cand.lower())
    if hit:
        return hit
    raise unknown("layer", raw, have)


def split_pad(v: Any) -> dict[str, str] | None:
    """"U1.5" -> a pad."""
    m = re.fullmatch(r"\s*([A-Za-z_#][\w\-/+]*)[.:]([\w+\-]+)\s*", v) if isinstance(v, str) else None
    return {"ref": m[1], "pad": m[2]} if m else None


def point(v: Any, what: str = "point") -> Any:
    """[x, y], {"x":…, "y":…}, "U1.5" or {"ref":…, "pad":…}."""
    pad = split_pad(v)
    if pad:
        return pad
    if isinstance(v, dict):
        if "ref" in v and "pad" in v:
            return {"ref": str(v["ref"]), "pad": str(v["pad"])}
        if "x" in v and "y" in v:
            return [number(v["x"], "x"), number(v["y"], "y")]
    if isinstance(v, (list, tuple)):
        if len(v) == 3 and v[0] in ("s", "d"):
            return [v[0], number(v[1], "x"), number(v[2], "y")]
        if len(v) >= 2 and not isinstance(v[0], (list, tuple, dict)):
            return [number(v[0], "x"), number(v[1], "y")]
    raise NeutronError(f"{what} must be [x, y] or a pad like 'U1.5', got {v!r}")


# ------------------------------------------------------------------ Batch operations

def _pad_exists(ast: list[Any], r: str, pad: str) -> None:
    for fp in sexpr.find(ast, "footprint"):
        if sexpr.get_property(fp, "Reference") == r:
            pads = [str(p[1]) for p in sexpr.find(fp, "pad") if len(p) > 1]
            if pad not in pads:
                raise unknown(f"pad on {r}", pad, [p for p in pads if p])
            return


def op(raw: Any, table: dict[str, Op], ast: list[Any], nets: set[str], layers: list[str], new_refs: set[str]) -> tuple[dict[str, Any], list[str]]:
    """One checked operation and what the caller should know about it (nets it creates)."""
    if not isinstance(raw, dict):
        raise NeutronError(f"Each operation is a dict like {{'op': 'add_via', ...}}, got {type(raw).__name__}")
    kind = str(raw.get("op") or "").strip().lower()
    kind = OP_ALIASES.get(kind, kind)
    spec = table.get(kind)
    if spec is None:
        other = "Schematic operations go to nt.sch_edit." if ast[0] == "kicad_pcb" else "Board operations go to nt.pcb_edit."
        err = unknown("operation", kind or "(none)", table)
        raise NeutronError(f"{err} {other}", **err.data)
    out: dict[str, Any] = {"op": kind}
    given = {k: v for k, v in raw.items() if k != "op"}
    at = given.pop("at", None) if "at" not in spec.params else None
    if at is not None and {"x", "y"} <= spec.params.keys():
        xy = at if isinstance(at, (list, tuple)) else [at.get("x"), at.get("y")] if isinstance(at, dict) else []
        if len(xy) < 2:
            raise NeutronError(f"{kind}: at must be [x, y]")
        given.setdefault("x", xy[0])
        given.setdefault("y", xy[1])
        if len(xy) > 2 and "rot" in spec.params:
            given.setdefault("rot", xy[2])
    bad = []
    for k, v in given.items():
        key = k if k in spec.params else KEY_ALIASES.get(k.lower(), k.lower())
        if key not in spec.params:
            bad.append(k)
        elif v is not None or spec.params[key] is not None or key == "net" and kind in ("connect_pin", "rewire_pin"):  # there None means "not connected"
            out.setdefault(key, v)
    if bad:
        near = [f"{b!r} (did you mean {c[0]!r}?)" if (c := close(b, spec.params)) else repr(b) for b in bad]
        raise NeutronError(f"{kind} does not take {', '.join(near)}. Signature: {spec.sig}")
    missing = [r for r in spec.required if out.get(r) is None]
    if missing:
        raise NeutronError(f"{kind} needs {', '.join(missing)}. Signature: {spec.sig}")

    notes: list[str] = []
    is_pcb = ast[0] == "kicad_pcb"
    for k, v in list(out.items()):
        if k == "op" or v is None:
            continue
        if kind in ("connect_pin", "rewire_pin") and k == "pins" and isinstance(v, (list, tuple)) and v and all(isinstance(x, (list, tuple)) and len(x) == 2 for x in v):
            v = dict(v)
        default = spec.params[k]
        if k in LIST_KEYS and not (k == "radii" and isinstance(v, dict)) and not (k == "layers" and kind == "set_stackup"):
            v = as_list(v)
        if is_pcb and k in ("net", "net_p", "net_n", "nets"):
            many = v if k == "nets" else [v]
            healed = []
            for n in many:
                hit = net(nets, n, must_exist=kind in ("clear_routing", "beautify_routing", "stagger_vias", "add_teardrops"))
                if hit not in nets:
                    swapped = [h for h in nets if sorted(h.lower()) == sorted(hit.lower())]
                    if swapped:  # GDN for GND: never a net of its own
                        raise NeutronError(f"Unknown net {hit!r}. Did you mean {swapped[0]}?", suggestions=swapped[:3])
                    near = close(hit, nets, n=1, cutoff=0.75)
                    notes.append(f"{hit!r} is a new net" + (f" (not {near[0]!r}?)" if near else ""))
                    nets.add(hit)
                healed.append(hit)
            v = healed if k == "nets" else healed[0]
        elif is_pcb and k == "layer":
            v = layer(layers, v)
        elif is_pcb and k in ("layers", "start_layers", "end_layers", "clear_layers") and kind != "set_stackup":
            v = [layer(layers, x) for x in v]
        elif k == "pts":
            v = [point(p, f"{kind} pts") for p in v]
        elif k in POINT_KEYS:
            v = point(v, k)
        elif k in ("start_pads", "end_pads"):
            v = [None if p is None else point(p, k) for p in as_list(v)]
        elif is_pcb and k in ("from_pad", "to_pad"):
            p = split_pad(v)
            if not p:
                raise NeutronError(f"{k} must be a pad like 'U1.5', got {v!r}")
            r = p["ref"] if p["ref"] in new_refs else ref(ast, p["ref"])
            _pad_exists(ast, r, p["pad"])
            v = f"{r}.{p['pad']}"
        elif k in ("ref", "anchor") and kind not in ("add_symbol", "add_power"):
            r = str(v).strip()
            if kind == "place_footprint" and out.get("fp_id"):
                new_refs.add(r)
            elif r not in new_refs:
                v = ref(ast, r)
        elif k == "ref" and kind == "add_symbol":
            new_refs.add(str(v))
        elif k == "refs" and is_pcb:
            v = [r if r in new_refs else ref(ast, r) for r in map(str, v)]
        elif k == "side":
            s = {"f": "F", "front": "F", "top": "F", "f.cu": "F", "b": "B", "back": "B", "bottom": "B", "b.cu": "B"}.get(str(v).lower())
            if s is None:
                raise NeutronError(f"side must be F or B, got {v!r}")
            v = s
        elif isinstance(default, bool):
            if isinstance(v, str):
                v = v.strip().lower() in ("1", "true", "yes", "on")
        elif isinstance(default, (int, float)) or k in ("x", "y", "rot", "x0", "y0", "x1", "y1", "x2", "y2", "width", "height", "pitch", "start_x", "start_y", "pitch_x", "pitch_y"):
            v = number(v, f"{kind} {k}")
            if isinstance(default, int):
                v = int(v)
        out[k] = v
    if is_pcb:
        for p in [*out.get("pts", []), *(out.get(k) for k in POINT_KEYS), *(out.get("start_pads") or []), *(out.get("end_pads") or [])]:
            if isinstance(p, dict):
                if p["ref"] not in new_refs:
                    p["ref"] = ref(ast, p["ref"])
                    _pad_exists(ast, p["ref"], p["pad"])
        if kind in ("stub_via", "place_pad") and out["ref"] not in new_refs:
            out["pad"] = str(out["pad"])
            _pad_exists(ast, out["ref"], out["pad"])
        for size, drill in (("size", "drill"), ("via_size", "via_drill")):
            if out.get(size) is not None or out.get(drill) is not None:
                s, d = out.get(size, spec.params.get(size)), out.get(drill, spec.params.get(drill))
                if s and d and d >= s:
                    raise NeutronError(f"{kind}: {drill} {d} must be smaller than {size} {s}")
    return out, notes


def ops(raw: Any, table: dict[str, Op], ast: list[Any]) -> tuple[list[dict[str, Any]], list[str]]:
    """A whole batch. Every wrong operation is reported, not only the first."""
    if isinstance(raw, dict):
        raw = [raw]
    raw = list(raw or [])
    if not raw:
        raise NeutronError("No operations given")
    is_pcb = ast[0] == "kicad_pcb"
    nets = {n for n in board.all_names(ast) if n} if is_pcb else set()
    layers = layers_on(ast) if is_pcb else []
    # An operation may use a part that an earlier or later one adds.
    new_refs = {str(o.get("ref") or o.get("reference")) for o in raw if isinstance(o, dict) and (o.get("fp_id") or o.get("footprint") or "add_symbol" in str(o.get("op")))}
    out, notes, errors = [], [], []
    for i, o in enumerate(raw):
        try:
            healed, n = op(o, table, ast, nets, layers, new_refs)
            out.append(healed)
            notes += n
        except NeutronError as e:
            errors.append({"index": i, "op": o.get("op") if isinstance(o, dict) else None, "error": str(e)})
    if errors:
        raise batch_error(errors, len(raw))
    return out, list(dict.fromkeys(notes))


def batch_error(errors: list[dict[str, Any]], total: int) -> NeutronError:
    head = errors[0]
    msg = str(head["error"]) if total == 1 else f"op {head['index']} ({head['op']}): {head['error']}"
    if len(errors) > 1:
        msg += f" (+{len(errors) - 1} more)"
    facts = {k: v for k, v in head.items() if k not in ("index", "op", "error", "suggestions")}
    return NeutronError(msg, **facts, errors=errors[1:6])
