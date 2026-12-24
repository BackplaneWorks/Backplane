"""Response shaping: compact JSON, pagination, signature formatting, ERC/DRC summaries."""
from __future__ import annotations

import json
import math
import os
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


def jsonable(obj: Any, depth: int = 0) -> Any:
    """Any value a script returns, as plain JSON data."""
    if obj is None or isinstance(obj, (bool, int)):
        return obj
    if isinstance(obj, float):
        return round(obj, 6) if math.isfinite(obj) else None
    if isinstance(obj, str):
        return str(obj)
    if depth > 24:
        return "..."
    if isinstance(obj, dict):
        return {str(k): jsonable(v, depth + 1) for k, v in obj.items()}
    if isinstance(obj, (set, frozenset)):
        return sorted((jsonable(x, depth + 1) for x in obj), key=str)
    if hasattr(obj, "tolist") and not isinstance(obj, (list, tuple)):  # numpy
        return jsonable(obj.tolist(), depth + 1)
    if isinstance(obj, (list, tuple)) or hasattr(obj, "__next__"):
        return [jsonable(x, depth + 1) for x in obj]
    if isinstance(obj, os.PathLike):
        return os.fspath(obj)
    return str(obj)[:400]


def _trim(obj: Any, items: int, chars: int) -> Any:
    if isinstance(obj, str):
        return obj if len(obj) <= chars else f"{obj[:chars]}... (+{len(obj) - chars} chars)"
    if isinstance(obj, list):
        out = [_trim(x, items, chars) for x in obj[:items]]
        return out + [f"+{len(obj) - items} more"] if len(obj) > items else out
    if isinstance(obj, dict):
        out = {k: _trim(v, items, chars) for k, v in list(obj.items())[:items]}
        if len(obj) > items:
            out["..."] = f"+{len(obj) - items} more"
        return out
    return obj


def bound(obj: Any, limit: int) -> tuple[Any, bool]:
    """`obj`, cut so that its JSON fits `limit` characters. The cuts are marked and the result is still valid JSON."""
    if len(compact_json(obj)) <= limit:
        return obj, False
    for items, chars in ((200, 4000), (100, 2000), (50, 1000), (25, 500), (12, 240), (6, 120), (3, 80)):
        cut = _trim(obj, items, chars)
        if len(compact_json(cut)) <= limit:
            return cut, True
    return compact_json(obj)[: max(0, limit - 40)] + "...", True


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
