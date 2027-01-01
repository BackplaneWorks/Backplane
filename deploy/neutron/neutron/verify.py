"""Datasheet pinout & land-pattern verification ledger (first-class datasheet discipline)."""
from __future__ import annotations

import json
import time
from pathlib import Path
from typing import Any

from . import safety
from .shape import paginate, strip_empty

LEDGER_FILENAME = "datasheet-verification.json"


def _ledger_path(project_dir: Path) -> Path:
    return project_dir / LEDGER_FILENAME


def _load(project_dir: Path) -> dict[str, Any]:
    p = _ledger_path(project_dir)
    if not p.is_file():
        return {"version": 1, "parts": {}}
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        if isinstance(data, dict) and isinstance(data.get("parts"), dict):
            return data
    except (OSError, ValueError):
        pass
    return {"version": 1, "parts": {}}


def _save(project_dir: Path, data: dict[str, Any]) -> None:
    safety.atomic_write_text(_ledger_path(project_dir), json.dumps(data, indent=2, sort_keys=True) + "\n")


def record_verification(
    project_dir: Path,
    part_key: str,
    mpn: str,
    datasheet_url: str = "",
    document_number: str = "",
    pinout_pages: str = "",
    land_pattern_pages: str = "",
    pin_count: int | None = None,
    status: str = "verified",
    notes: str = "",
    symbol_id: str = "",
    footprint_id: str = "",
    lcsc: str = "",
) -> dict[str, Any]:
    """Record (or update) datasheet verification for a symbol/footprint/MPN."""
    if status not in ("verified", "partial", "unverified", "assumed"):
        raise ValueError("status must be one of: verified, partial, unverified, assumed")
    data = _load(project_dir)
    rec = strip_empty({
        "mpn": mpn,
        "symbol_id": symbol_id,
        "footprint_id": footprint_id,
        "lcsc": lcsc,
        "datasheet_url": datasheet_url,
        "document_number": document_number,
        "pinout_pages": pinout_pages,
        "land_pattern_pages": land_pattern_pages,
        "pin_count": pin_count,
        "status": status,
        "notes": notes,
        "checked_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    })
    data["parts"][part_key] = rec
    _save(project_dir, data)
    return {"ok": True, "part_key": part_key, "record": rec, "ledger": str(_ledger_path(project_dir))}


def list_verifications(
    project_dir: Path,
    status: str | None = None,
    filter_str: str | None = None,
    offset: int = 0,
    limit: int = 50,
) -> dict[str, Any]:
    data = _load(project_dir)
    rows = []
    for k, rec in sorted(data["parts"].items()):
        if status and rec.get("status") != status:
            continue
        rows.append({"key": k, **rec})
    return paginate(rows, offset=offset, limit=limit, filter_str=filter_str)


def audit_against_symbols(project_dir: Path, schematic_symbols: list[dict[str, Any]], verbose: bool = False) -> dict[str, Any]:
    """Cross-check all placed schematic symbols against the datasheet verification ledger."""
    data = _load(project_dir)
    parts = data["parts"]

    # Index records by key, symbol_id, footprint_id, mpn
    by_sym: dict[str, str] = {}
    by_fp: dict[str, str] = {}
    by_mpn: dict[str, str] = {}
    for k, rec in parts.items():
        if rec.get("symbol_id"):
            by_sym[rec["symbol_id"]] = k
        if rec.get("footprint_id"):
            by_fp[rec["footprint_id"]] = k
        if rec.get("mpn"):
            by_mpn[rec["mpn"]] = k

    verified: list[dict[str, Any]] = []
    partial: list[dict[str, Any]] = []
    unverified: list[dict[str, Any]] = []

    # Group identical parts (by lib_id + value + footprint + mpn) so 60 decoupling caps appear once
    groups: dict[tuple[str, str, str, str], list[str]] = {}
    for sym in schematic_symbols:
        ref = sym.get("ref", "")
        if ref.startswith("#"):
            continue
        key = (sym.get("lib_id", ""), sym.get("value", ""), sym.get("footprint", ""), sym.get("mpn", ""))
        groups.setdefault(key, []).append(ref)

    for (lib_id, val, fp, mpn), refs in sorted(groups.items()):
        rec_key = None
        for cand in (mpn, lib_id, fp, val):
            if cand and cand in parts:
                rec_key = cand
                break
        if rec_key is None and mpn and mpn in by_mpn:
            rec_key = by_mpn[mpn]
        if rec_key is None and lib_id in by_sym:
            rec_key = by_sym[lib_id]
        if rec_key is None and fp in by_fp:
            rec_key = by_fp[fp]

        item = strip_empty({
            "refs": refs if len(refs) <= 6 else refs[:5] + [f"+{len(refs) - 5} more"],
            "count": len(refs),
            "lib_id": lib_id,
            "value": val,
            "footprint": fp,
            "mpn": mpn,
        })
        if rec_key is None:
            item["reason"] = "no datasheet verification record"
            unverified.append(item)
            continue
        rec = parts[rec_key]
        st = rec.get("status", "unverified")
        item["record_key"] = rec_key
        item["doc"] = rec.get("document_number") or rec.get("datasheet_url")
        item["pinout_pages"] = rec.get("pinout_pages")
        item["land_pattern_pages"] = rec.get("land_pattern_pages")
        if st == "verified":
            verified.append(item)
        elif st == "partial":
            partial.append(item)
        else:
            item["reason"] = f"status={st}"
            unverified.append(item)

    return strip_empty({
        "ok": len(unverified) == 0 and len(partial) == 0,
        "verified_groups": len(verified),
        "partial_groups": len(partial),
        "unverified_groups": len(unverified),
        "unverified": unverified,
        "partial": partial,
        "verified": verified if verbose else None,
    })
