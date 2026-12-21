"""Response shaping: compact JSON, pagination, signature formatting, ERC/DRC summaries."""
from __future__ import annotations

import json
import re
from collections import Counter, defaultdict
from typing import Any


def strip_empty(obj: Any) -> Any:
    """Recursively drop None, empty lists/dicts, and empty strings to save tokens."""
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            v2 = strip_empty(v)
            if v2 is None or v2 == "" or v2 == [] or v2 == {}:
                continue
            out[k] = v2
        return out
    if isinstance(obj, list):
        return [strip_empty(x) for x in obj]
    return obj


def compact_json(obj: Any) -> str:
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False, default=str)


def estimate_tokens(obj: Any) -> int:
    text = obj if isinstance(obj, str) else compact_json(obj)
    return max(1, (len(text) + 3) // 4)


def paginate(items: list[Any], offset: int = 0, limit: int = 50, filter_str: str | None = None, key_fn=None) -> dict[str, Any]:
    """Filter + paginate any list response with compact metadata."""
    filtered = items
    if filter_str:
        pat = filter_str.strip().lower()
        try:
            rx = re.compile(pat, re.IGNORECASE)
            def _match(x: Any) -> bool:
                s = key_fn(x) if key_fn else (x if isinstance(x, str) else compact_json(x))
                return bool(rx.search(str(s)))
        except re.error:
            def _match(x: Any) -> bool:
                s = key_fn(x) if key_fn else (x if isinstance(x, str) else compact_json(x))
                return pat in str(s).lower()
        filtered = [x for x in items if _match(x)]

    total = len(filtered)
    off = max(0, int(offset or 0))
    lim = max(1, min(200, int(limit or 50)))
    page = filtered[off : off + lim]
    res: dict[str, Any] = {"total": total, "shown": len(page), "items": page}
    if off:
        res["offset"] = off
    if off + len(page) < total:
        res["next_offset"] = off + len(page)
    return res


def _type_short(spec: Any) -> str:
    if not isinstance(spec, dict):
        return "any"
    if spec.get("enum"):
        vals = [str(v) for v in spec["enum"]]
        return "|".join(vals[:4]) + ("|..." if len(vals) > 4 else "")
    t = spec.get("type")
    if isinstance(t, list):
        t = "/".join(str(x) for x in t if x != "null")
    if t == "array":
        return _type_short(spec.get("items")) + "[]"
    return str(t or ("object" if spec.get("properties") else "any"))


def one_line_sig(name: str, schema: dict[str, Any] | None, desc: str, cap: int = 110) -> str:
    """Format `tool(req*, opt?) - short summary`."""
    props = (schema or {}).get("properties") or {}
    req = [k for k in ((schema or {}).get("required") or []) if k in props]
    opt = [k for k in props if k not in req]
    args = [f"{k}*:{_type_short(props[k])}" for k in req] + [f"{k}?" for k in opt]
    if len(args) > 8:
        args = args[:8] + [f"+{len(args) - 8}"]
    first = " ".join((desc or "").split())
    dot = first.find(". ")
    if 0 < dot < cap:
        first = first[: dot + 1]
    elif len(first) > cap:
        first = first[: cap - 3].rstrip() + "..."
    return f"{name}({', '.join(args)}) - {first}"


def summarize_erc(report: dict[str, Any], limit: int = 30, severity_filter: str | None = None, per_cat: int = 3) -> dict[str, Any]:
    """Compress kicad-cli JSON ERC report into category counts + concise locations."""
    by_sev: Counter[str] = Counter()
    by_type: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for sheet in report.get("sheets") or []:
        spath = sheet.get("path") or "/"
        for v in sheet.get("violations") or []:
            sev = str(v.get("severity") or "error")
            if severity_filter and sev != severity_filter:
                continue
            by_sev[sev] += 1
            vtype = str(v.get("type") or "unknown")
            items = []
            for it in (v.get("items") or [])[:2]:
                pos = it.get("pos") or {}
                items.append({
                    "desc": it.get("description", ""),
                    "at": [round(pos.get("x", 0), 2), round(pos.get("y", 0), 2)] if pos else None,
                })
            by_type[f"{sev}:{vtype}"].append({
                "sheet": spath,
                "desc": v.get("description", ""),
                "items": strip_empty(items),
            })

    categories = []
    shown = 0
    for key, rows in sorted(by_type.items(), key=lambda kv: (-len(kv[1]), kv[0])):
        sev, vtype = key.split(":", 1)
        take = max(0, min(len(rows), per_cat, max(1, limit - shown))) if shown < limit else 0
        sample = rows[:take]
        shown += len(sample)
        categories.append({
            "severity": sev,
            "type": vtype,
            "count": len(rows),
            "samples": sample,
        })
    return strip_empty({
        "ok": by_sev.get("error", 0) == 0,
        "errors": by_sev.get("error", 0),
        "warnings": by_sev.get("warning", 0),
        "categories": categories,
    })


def summarize_drc(report: dict[str, Any], limit: int = 30, severity_filter: str | None = None, per_cat: int = 3) -> dict[str, Any]:
    """Compress kicad-cli JSON DRC report into category counts + compact locations."""
    by_sev: Counter[str] = Counter()
    by_type: dict[str, list[dict[str, Any]]] = defaultdict(list)

    for v in report.get("violations") or []:
        sev = str(v.get("severity") or "error")
        if severity_filter and sev != severity_filter:
            continue
        by_sev[sev] += 1
        vtype = str(v.get("type") or "unknown")
        locs = []
        for it in (v.get("items") or [])[:2]:
            pos = it.get("pos") or {}
            locs.append({
                "item": it.get("description", ""),
                "at": [round(pos.get("x", 0), 2), round(pos.get("y", 0), 2)] if pos else None,
            })
        by_type[f"{sev}:{vtype}"].append({
            "desc": v.get("description", ""),
            "locs": strip_empty(locs),
        })

    unconn = report.get("unconnected_items") or []
    unconn_samples = []
    for u in unconn[:15]:
        items = [it.get("description", "") for it in (u.get("items") or [])[:2]]
        unconn_samples.append({"desc": u.get("description", ""), "between": items})

    parity = report.get("schematic_parity") or []
    parity_samples = [{"type": p.get("type"), "desc": p.get("description")} for p in parity[:15]]

    categories = []
    shown = 0
    for key, rows in sorted(by_type.items(), key=lambda kv: (-len(kv[1]), kv[0])):
        sev, vtype = key.split(":", 1)
        take = max(0, min(len(rows), per_cat, max(1, limit - shown))) if shown < limit else 0
        sample = rows[:take]
        shown += len(sample)
        categories.append({
            "severity": sev,
            "type": vtype,
            "count": len(rows),
            "samples": sample,
        })

    ok = by_sev.get("error", 0) == 0 and len(unconn) == 0 and len(parity) == 0
    return strip_empty({
        "ok": ok,
        "errors": by_sev.get("error", 0),
        "warnings": by_sev.get("warning", 0),
        "unconnected_count": len(unconn),
        "unconnected": unconn_samples,
        "schematic_parity_count": len(parity),
        "schematic_parity": parity_samples,
        "categories": categories,
    })
