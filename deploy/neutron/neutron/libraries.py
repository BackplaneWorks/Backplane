"""KiCad 10 symbol & footprint library search, inspection, and custom library creation."""
from __future__ import annotations

import hashlib
import json
import os
import re
from pathlib import Path
from typing import Any

from . import __version__, safety, sexpr
from .errors import NeutronError, close, unknown
from .sexpr import Sym
from .shape import paginate, strip_empty

KICAD_SHARED_CANDIDATES = [
    Path("C:/Program Files/KiCad/10.0/share/kicad"),
    Path("C:/Program Files/KiCad/9.0/share/kicad"),
    Path("/Applications/KiCad/KiCad.app/Contents/SharedSupport"),
    Path("/usr/share/kicad"),
    Path("/usr/local/share/kicad"),
]


def find_system_dirs() -> tuple[Path | None, Path | None]:
    """Locate KiCad 10 system symbols/ and footprints/ directories."""
    env_sym = os.environ.get("KICAD10_SYMBOL_DIR") or os.environ.get("KICAD9_SYMBOL_DIR") or os.environ.get("KICAD_SYMBOL_DIR")
    env_fp = os.environ.get("KICAD10_FOOTPRINT_DIR") or os.environ.get("KICAD9_FOOTPRINT_DIR") or os.environ.get("KICAD_FOOTPRINT_DIR")
    sym_dir = Path(env_sym) if env_sym and Path(env_sym).is_dir() else None
    fp_dir = Path(env_fp) if env_fp and Path(env_fp).is_dir() else None
    for base in KICAD_SHARED_CANDIDATES:
        if sym_dir is None and (base / "symbols").is_dir():
            sym_dir = base / "symbols"
        if fp_dir is None and (base / "footprints").is_dir():
            fp_dir = base / "footprints"
    return sym_dir, fp_dir


def _project_sym_libs(project_dir: Path | None) -> dict[str, Path]:
    libs: dict[str, Path] = {}
    if project_dir is None:
        return libs
    tbl = project_dir / "sym-lib-table"
    if tbl.is_file():
        try:
            ast = sexpr.parse(tbl.read_text(encoding="utf-8"))
            for lib in sexpr.find(ast, "lib"):
                name = str(sexpr.scalar(lib, "name", ""))
                uri = str(sexpr.scalar(lib, "uri", ""))
                uri = uri.replace("${KIPRJMOD}", str(project_dir))
                p = Path(uri)
                if name and p.is_file():
                    libs[name] = p
        except Exception:
            pass
    for p in sorted(project_dir.glob("*.kicad_sym")):
        libs.setdefault(p.stem, p)
    return libs


def _project_fp_libs(project_dir: Path | None) -> dict[str, Path]:
    libs: dict[str, Path] = {}
    if project_dir is None:
        return libs
    tbl = project_dir / "fp-lib-table"
    if tbl.is_file():
        try:
            ast = sexpr.parse(tbl.read_text(encoding="utf-8"))
            for lib in sexpr.find(ast, "lib"):
                name = str(sexpr.scalar(lib, "name", ""))
                uri = str(sexpr.scalar(lib, "uri", ""))
                uri = uri.replace("${KIPRJMOD}", str(project_dir))
                p = Path(uri)
                if name and p.is_dir():
                    libs[name] = p
        except Exception:
            pass
    for p in sorted(project_dir.glob("*.pretty")):
        if p.is_dir():
            libs.setdefault(p.stem, p)
    return libs


def ensure_lib_table_entry(project_dir: Path, kind: str, name: str, rel_uri: str) -> None:
    """Register a custom symbol or footprint library in the project's sym-lib-table / fp-lib-table."""
    is_sym = kind == "sym"
    tbl_path = project_dir / ("sym-lib-table" if is_sym else "fp-lib-table")
    root_tag = "sym_lib_table" if is_sym else "fp_lib_table"
    uri = f"${{KIPRJMOD}}/{rel_uri}"
    if tbl_path.is_file():
        ast = sexpr.parse(tbl_path.read_text(encoding="utf-8"))
        for lib in sexpr.find(ast, "lib"):
            if str(sexpr.scalar(lib, "name", "")) == name:
                return
    else:
        ast = [Sym(root_tag), [Sym("version"), 7]]
    ast.append([
        Sym("lib"),
        [Sym("name"), name],
        [Sym("type"), "KiCad"],
        [Sym("uri"), uri],
        [Sym("options"), ""],
        [Sym("descr"), "Project custom library"],
    ])
    safety.atomic_write_text(tbl_path, sexpr.dump(ast) + "\n")


def write_lib_tables(project_dir: Path, kicad_version: int) -> list[str]:
    """Give a project library tables that name KiCad's own libraries through KiCad's own path variables.

    Without them kicad-cli (which has no global table until KiCad was opened once) reports every symbol and footprint as
    coming from an unknown library. Entries that are already there are kept. Returns the tables that were written.
    """
    written = []
    for kind, root, pattern in zip(("sym", "fp"), find_system_dirs(), ("*.kicad_sym", "*.pretty")):
        names = sorted(p.stem for p in root.glob(pattern)) if root else []
        path = project_dir / f"{kind}-lib-table"
        ast = sexpr.parse(path.read_text(encoding="utf-8")) if path.is_file() else [Sym(f"{kind}_lib_table"), [Sym("version"), 7]]
        have = {str(sexpr.scalar(lib, "name", "")) for lib in sexpr.find(ast, "lib")}
        var, end = f"KICAD{kicad_version}_{'SYMBOL' if kind == 'sym' else 'FOOTPRINT'}_DIR", pattern[1:]
        own = [[Sym("lib"), [Sym("name"), n], [Sym("type"), "KiCad"], [Sym("uri"), f"${{{var}}}/{n}{end}"], [Sym("options"), ""], [Sym("descr"), ""]] for n in names if n not in have]
        if own:
            head = sexpr.dump(ast).rstrip()
            safety.atomic_write_text(path, head[:-1].rstrip() + "\n" + "".join(f"  {_one_line(lib)}\n" for lib in own) + ")\n")
            written.append(path.name)
    return written


def _one_line(node: Any) -> str:
    return re.sub(r"\s*\n\s*", " ", sexpr.dump(node)).replace(" )", ")")


_SYM_NAME_RE = re.compile(r'^\s*\(symbol\s+"([^"]+)"', re.MULTILINE)
_MEM_CATALOG: dict[str, dict[str, list[str]]] = {}


def _catalog_cache_dir() -> Path:
    env_dir = os.environ.get("NEUTRON_CACHE_DIR")
    if env_dir:
        return Path(env_dir).expanduser()
    return Path.home() / ".cache" / "neutron"


def _dir_fingerprint(root: Path, glob_pat: str) -> str:
    h = hashlib.sha256()
    h.update(f"{__version__}|{root}|".encode("utf-8"))
    try:
        entries = sorted(root.glob(glob_pat))
        h.update(f"n={len(entries)}|".encode("utf-8"))
        for p in entries:
            try:
                st = p.stat()
                h.update(f"{p.name}:{int(st.st_mtime)}:{st.st_size};".encode("utf-8"))
            except OSError:
                continue
    except OSError:
        pass
    return h.hexdigest()[:16]


def _load_or_build_system_sym_catalog(sym_dir: Path) -> dict[str, list[str]]:
    fp = _dir_fingerprint(sym_dir, "*.kicad_sym")
    cdir = _catalog_cache_dir()
    mem_key = f"sym:{cdir}:{sym_dir}:{fp}"
    if mem_key in _MEM_CATALOG:
        return _MEM_CATALOG[mem_key]
    cache_file = cdir / f"sym_catalog_{__version__}_{fp}.json"
    if cache_file.is_file():
        try:
            data = json.loads(cache_file.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                _MEM_CATALOG[mem_key] = data
                return data
        except Exception:
            pass
    catalog: dict[str, list[str]] = {}
    for p in sorted(sym_dir.glob("*.kicad_sym")):
        try:
            text = p.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        names: list[str] = []
        seen_local: set[str] = set()
        for m in _SYM_NAME_RE.finditer(text):
            sname = m.group(1)
            if re.search(r"_\d+_\d+$", sname) or sname in seen_local:
                continue
            seen_local.add(sname)
            names.append(sname)
        catalog[p.stem] = names
    try:
        cache_file.parent.mkdir(parents=True, exist_ok=True)
        safety._replace(cache_file, json.dumps(catalog, separators=(",", ":")).encode("utf-8"))  # not a design file: no transaction, no checkpoint
    except OSError:
        pass
    _MEM_CATALOG[mem_key] = catalog
    return catalog


def _load_or_build_system_fp_catalog(fp_dir: Path) -> dict[str, list[str]]:
    fp = _dir_fingerprint(fp_dir, "*.pretty")
    cdir = _catalog_cache_dir()
    mem_key = f"fp:{cdir}:{fp_dir}:{fp}"
    if mem_key in _MEM_CATALOG:
        return _MEM_CATALOG[mem_key]
    cache_file = cdir / f"fp_catalog_{__version__}_{fp}.json"
    if cache_file.is_file():
        try:
            data = json.loads(cache_file.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                _MEM_CATALOG[mem_key] = data
                return data
        except Exception:
            pass
    catalog: dict[str, list[str]] = {}
    for dpath in sorted(fp_dir.glob("*.pretty")):
        if not dpath.is_dir():
            continue
        try:
            catalog[dpath.stem] = [p.stem for p in sorted(dpath.glob("*.kicad_mod"))]
        except OSError:
            continue
    try:
        cache_file.parent.mkdir(parents=True, exist_ok=True)
        safety._replace(cache_file, json.dumps(catalog, separators=(",", ":")).encode("utf-8"))  # not a design file: no transaction, no checkpoint
    except OSError:
        pass
    _MEM_CATALOG[mem_key] = catalog
    return catalog


def search_symbols(query: str, project_dir: Path | None = None, library: str | None = None, limit: int = 30, offset: int = 0) -> dict[str, Any]:
    """Disk-cached fast search of project + KiCad 10 system `.kicad_sym` libraries."""
    sym_dir, _ = find_system_dirs()
    q = (query or "").strip().lower()
    lib_q = library.lower() if library else None
    hits: list[str] = []
    seen: set[str] = set()

    # 1. Project custom libraries (always fresh from disk)
    for lib_name, path in sorted(_project_sym_libs(project_dir).items()):
        if lib_q and lib_name.lower() != lib_q:
            continue
        try:
            text = path.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for m in _SYM_NAME_RE.finditer(text):
            sname = m.group(1)
            if re.search(r"_\d+_\d+$", sname):
                continue
            full = f"{lib_name}:{sname}"
            if full not in seen and (not q or q in full.lower()):
                seen.add(full)
                hits.append(full)

    # 2. System libraries (memory + disk-cached catalog)
    if sym_dir and sym_dir.is_dir():
        sys_cat = _load_or_build_system_sym_catalog(sym_dir)
        for lib_name, names in sys_cat.items():
            if lib_q and lib_name.lower() != lib_q:
                continue
            lib_match = bool(q and q in lib_name.lower())
            for sname in names:
                full = f"{lib_name}:{sname}"
                if full not in seen and (not q or lib_match or q in sname.lower() or q in full.lower()):
                    seen.add(full)
                    hits.append(full)

    return paginate(hits, offset=offset, limit=limit)


def search_footprints(query: str, project_dir: Path | None = None, library: str | None = None, limit: int = 30, offset: int = 0) -> dict[str, Any]:
    """Disk-cached fast search of project + KiCad 10 system `.pretty` footprint directories."""
    _, fp_dir = find_system_dirs()
    q = (query or "").strip().lower()
    lib_q = library.lower() if library else None
    hits: list[str] = []
    seen: set[str] = set()

    # 1. Project custom libraries (always fresh from disk)
    for lib_name, dpath in sorted(_project_fp_libs(project_dir).items()):
        if lib_q and lib_name.lower() != lib_q:
            continue
        try:
            for fp in sorted(dpath.glob("*.kicad_mod")):
                full = f"{lib_name}:{fp.stem}"
                if full not in seen and (not q or q in full.lower()):
                    seen.add(full)
                    hits.append(full)
        except OSError:
            continue

    # 2. System libraries (memory + disk-cached catalog)
    if fp_dir and fp_dir.is_dir():
        sys_cat = _load_or_build_system_fp_catalog(fp_dir)
        for lib_name, names in sys_cat.items():
            if lib_q and lib_name.lower() != lib_q:
                continue
            lib_match = bool(q and q in lib_name.lower())
            for fname in names:
                full = f"{lib_name}:{fname}"
                if full not in seen and (not q or lib_match or q in fname.lower() or q in full.lower()):
                    seen.add(full)
                    hits.append(full)

    return paginate(hits, offset=offset, limit=limit)


def _plain(lib_id: str) -> None:
    """A library id names a library and an item, never a folder."""
    if "/" in lib_id.split(":", 1)[0] or "\\" in lib_id or ".." in lib_id:
        raise NeutronError(f"Invalid library id {lib_id!r}")


def _no_library(kind: str, name: str, project: dict[str, Path], system: Path | None, pattern: str) -> NeutronError:
    return unknown(f"{kind} library", name, [*project, *((p.stem for p in system.glob(pattern)) if system else ())])


def _no_item(kind: str, item: str, library: str, names: Any) -> NeutronError:
    near = close(item, names)
    tail = f"Did you mean {' or '.join(near)}?" if near else f"Search with nt.search_{kind}s(...)."
    return NeutronError(f"No {kind} {item!r} in {library}. {tail}", suggestions=near)


def load_symbol_ast(lib_id: str, project_dir: Path | None = None) -> list[Any]:
    """Load a `(symbol "<name>" ...)` AST from project or system library, resolving `(extends ...)` if needed."""
    if ":" not in lib_id:
        raise NeutronError(f"lib_id must be 'Library:Symbol', got {lib_id!r}")
    lib_name, sym_name = lib_id.split(":", 1)
    _plain(lib_id)
    sym_path = _project_sym_libs(project_dir).get(lib_name)
    if sym_path is None:
        sym_dir, _ = find_system_dirs()
        if sym_dir:
            cand = sym_dir / f"{lib_name}.kicad_sym"
            if cand.is_file():
                sym_path = cand
    if sym_path is None or not sym_path.is_file():
        raise _no_library("symbol", lib_name, _project_sym_libs(project_dir), find_system_dirs()[0], "*.kicad_sym")

    lib_ast = sexpr.parse(sym_path.read_text(encoding="utf-8"))
    by_name: dict[str, list[Any]] = {}
    for s in sexpr.find(lib_ast, "symbol"):
        if len(s) >= 2:
            by_name[str(s[1])] = s
    if sym_name not in by_name:
        raise _no_item("symbol", sym_name, lib_name, by_name)

    sym = by_name[sym_name]
    ext = sexpr.scalar(sym, "extends")
    if ext:
        # Flatten inheritance by merging parent graphics/pins into derived copy
        parent_name = str(ext)
        parent = by_name.get(parent_name)
        if parent is not None:
            merged: list[Any] = [Sym("symbol"), lib_id]
            for child in parent[2:]:
                if isinstance(child, list) and child:
                    if child[0] == "symbol":
                        sub = [Sym("symbol"), str(child[1]).replace(parent_name, sym_name, 1)] + list(child[2:])
                        merged.append(sub)
                    elif child[0] != "property":
                        merged.append(child)
            # Merge properties: parent defaults overridden by derived
            props: dict[str, list[Any]] = {}
            for p in sexpr.find(parent, "property"):
                if len(p) >= 3:
                    props[str(p[1])] = p
            for p in sexpr.find(sym, "property"):
                if len(p) >= 3:
                    props[str(p[1])] = p
            for p in props.values():
                merged.append(p)
            return merged

    out = [Sym("symbol"), lib_id] + list(sym[2:])
    return out


def extract_symbol_pins(sym_ast: list[Any]) -> list[dict[str, Any]]:
    """Extract all pins (number, name, type, at, length, angle) from a symbol AST."""
    pins: list[dict[str, Any]] = []

    def _collect(node: list[Any]) -> None:
        for p in sexpr.find(node, "pin"):
            etype = str(p[1]) if len(p) > 1 else "passive"
            at = sexpr.first(p, "at")
            x = sexpr.as_float(at[1]) if at and len(at) > 1 else 0.0
            y = sexpr.as_float(at[2]) if at and len(at) > 2 else 0.0
            ang = sexpr.as_float(at[3]) if at and len(at) > 3 else 0.0
            length = sexpr.as_float(sexpr.scalar(p, "length", 2.54))
            name_node = sexpr.first(p, "name")
            num_node = sexpr.first(p, "number")
            pname = str(name_node[1]) if name_node and len(name_node) > 1 else ""
            pnum = str(num_node[1]) if num_node and len(num_node) > 1 else ""
            pins.append({
                "num": pnum,
                "name": pname,
                "type": etype,
                "at": [round(x, 4), round(y, 4), round(ang, 1)],
                "len": round(length, 4),
            })
        for sub in sexpr.find(node, "symbol"):
            _collect(sub)

    _collect(sym_ast)
    return pins


def inspect_symbol(lib_id: str, project_dir: Path | None = None) -> dict[str, Any]:
    ast = load_symbol_ast(lib_id, project_dir)
    pins = extract_symbol_pins(ast)
    props = {str(p[1]): str(p[2]) for p in sexpr.find(ast, "property") if len(p) >= 3 and str(p[2])}
    return strip_empty({
        "lib_id": lib_id,
        "properties": props,
        "pin_count": len(pins),
        "pins": pins,
    })


def load_footprint_ast(fp_id: str, project_dir: Path | None = None) -> list[Any]:
    """Load a `(footprint ...)` AST from project or system `.pretty` libraries."""
    if ":" not in fp_id:
        raise NeutronError(f"fp_id must be 'Library:Footprint', got {fp_id!r}")
    lib_name, fp_name = fp_id.split(":", 1)
    _plain(fp_id)
    fp_dir = _project_fp_libs(project_dir).get(lib_name)
    if fp_dir is None:
        _, sys_fp = find_system_dirs()
        if sys_fp:
            cand = sys_fp / f"{lib_name}.pretty"
            if cand.is_dir():
                fp_dir = cand
    if fp_dir is None:
        raise _no_library("footprint", lib_name, _project_fp_libs(project_dir), find_system_dirs()[1], "*.pretty")
    mod_path = fp_dir / f"{fp_name}.kicad_mod"
    if not mod_path.is_file():
        raise _no_item("footprint", fp_name, lib_name, [p.stem for p in fp_dir.glob("*.kicad_mod")])
    ast = sexpr.parse(mod_path.read_text(encoding="utf-8"))
    if ast and ast[0] == "module":
        ast[0] = Sym("footprint")
    return ast


def inspect_footprint(fp_id: str, project_dir: Path | None = None) -> dict[str, Any]:
    ast = load_footprint_ast(fp_id, project_dir)
    pads = []
    min_x = min_y = 1e9
    max_x = max_y = -1e9
    for p in sexpr.find(ast, "pad"):
        num = str(p[1]) if len(p) > 1 else ""
        ptype = str(p[2]) if len(p) > 2 else ""
        shape = str(p[3]) if len(p) > 3 else ""
        at = sexpr.first(p, "at")
        sz = sexpr.first(p, "size")
        dr = sexpr.first(p, "drill")
        x = sexpr.as_float(at[1]) if at and len(at) > 1 else 0.0
        y = sexpr.as_float(at[2]) if at and len(at) > 2 else 0.0
        w = sexpr.as_float(sz[1]) if sz and len(sz) > 1 else 0.0
        h = sexpr.as_float(sz[2]) if sz and len(sz) > 2 else 0.0
        min_x, max_x = min(min_x, x - w / 2), max(max_x, x + w / 2)
        min_y, max_y = min(min_y, y - h / 2), max(max_y, y + h / 2)
        row: dict[str, Any] = {
            "num": num,
            "type": ptype,
            "shape": shape,
            "at": [round(x, 4), round(y, 4)],
            "size": [round(w, 4), round(h, 4)],
        }
        if dr and len(dr) > 1:
            row["drill"] = sexpr.as_float(dr[1]) if str(dr[1]) != "oval" else [sexpr.as_float(dr[2]), sexpr.as_float(dr[3])]
        pads.append(row)
    bbox = [round(min_x, 3), round(min_y, 3), round(max_x, 3), round(max_y, 3)] if pads else None
    return {
        "fp_id": fp_id,
        "pad_count": len(pads),
        "named_pads": len({p["num"] for p in pads if p.get("num")}),
        "pad_bbox_mm": bbox,
        "pads": pads,
    }


def is_supply_pin(name: str) -> bool:
    """Recognise conventional IC supply pin names, leaving explicit types untouched."""
    return bool(re.fullmatch(
        r"(?:[ADIPSV]*GND|[ADIP]*V(?:DD|SS|CC)|VIN|VBAT|VEE|VIO|VCORE)"
        r"(?:_?(?:A|D|IO|CORE|USB|RTC|PLL|ANA|DIG|REG|[0-9]+V?)[0-9]*)?"
        r"|[+-]?[0-9]+V[0-9]*",
        name.strip().upper(),
    ))


def create_symbol(
    project_dir: Path,
    library: str,
    name: str,
    ref_prefix: str,
    pins: list[dict[str, Any]],
    value: str | None = None,
    footprint: str = "",
    datasheet: str = "",
    description: str = "",
    pin_spacing: float = 2.54,
    box_width: float | None = None,
    power_symbol: bool = False,
) -> dict[str, Any]:
    """Create or update a clean KiCad 10 schematic symbol in `<project_dir>/<library>.kicad_sym`.

    Each pin dict: {num, name, type? ('passive'|'input'|'output'|'bidirectional'|'tri_state'|'power_in'|'power_out'|'open_collector'|'no_connect'),
                    side? ('L'|'R'|'T'|'B'), group? (optional visual gap between groups)}
    """
    safety.safe_name(library, "library name")
    safety.safe_name(name, "symbol name")
    lib_path = safety.contain(project_dir, f"{library}.kicad_sym")
    if lib_path.is_file():
        lib_ast = sexpr.parse(lib_path.read_text(encoding="utf-8"))
        # Remove existing symbol with same name if updating
        lib_ast = [lib_ast[0]] + [
            c for c in lib_ast[1:] if not (isinstance(c, list) and c and c[0] == "symbol" and len(c) > 1 and str(c[1]) == name)
        ]
    else:
        lib_ast = [
            Sym("kicad_symbol_lib"),
            [Sym("version"), 20241209],
            [Sym("generator"), "neutron"],
            [Sym("generator_version"), "10.0"],
        ]

    # Group pins by side (default: first half Left, second half Right)
    left_pins: list[dict[str, Any]] = []
    right_pins: list[dict[str, Any]] = []
    top_pins: list[dict[str, Any]] = []
    bot_pins: list[dict[str, Any]] = []
    for idx, p in enumerate(pins):
        side = str(p.get("side") or "").upper()
        if side == "L":
            left_pins.append(p)
        elif side == "R":
            right_pins.append(p)
        elif side == "T":
            top_pins.append(p)
        elif side == "B":
            bot_pins.append(p)
        else:
            if idx < (len(pins) + 1) // 2:
                left_pins.append(p)
            else:
                right_pins.append(p)

    def _span(plist: list[dict[str, Any]]) -> list[float]:
        if not plist:
            return []
        coords = []
        pos = 0.0
        prev_grp = plist[0].get("group")
        for p in plist:
            grp = p.get("group")
            if grp != prev_grp:
                pos += pin_spacing
                prev_grp = grp
            coords.append(pos)
            pos += pin_spacing
        # Center on 2.54mm grid
        mid = coords[-1] / 2.0
        mid_grid = round(mid / pin_spacing) * pin_spacing
        return [round(c - mid_grid, 4) for c in coords]

    l_ys = _span(left_pins)
    r_ys = _span(right_pins)
    t_xs = _span(top_pins)
    b_xs = _span(bot_pins)

    max_name = max((len(str(p.get("name", ""))) for p in pins), default=4)
    auto_w = max(10.16, round((max_name * 1.4 + 10.16) / pin_spacing) * pin_spacing)
    if t_xs or b_xs:
        span_x = max(
            (max(t_xs) - min(t_xs) + 2 * pin_spacing) if t_xs else 0.0,
            (max(b_xs) - min(b_xs) + 2 * pin_spacing) if b_xs else 0.0,
        )
        auto_w = max(auto_w, round((span_x + 2 * pin_spacing) / pin_spacing) * pin_spacing)
    bw = box_width if box_width else auto_w
    half_w = round((bw / 2.0) / pin_spacing) * pin_spacing

    max_y_side = max(
        (max(abs(y) for y in l_ys) if l_ys else 0.0),
        (max(abs(y) for y in r_ys) if r_ys else 0.0),
    )
    half_h = max(pin_spacing, round((max_y_side + pin_spacing) / pin_spacing) * pin_spacing)
    pin_len = 2.54

    rect = [
        Sym("rectangle"),
        [Sym("start"), -half_w, half_h],
        [Sym("end"), half_w, -half_h],
        [Sym("stroke"), [Sym("width"), 0.254], [Sym("type"), Sym("default")]],
        [Sym("fill"), [Sym("type"), Sym("background")]],
    ]

    pin_nodes: list[Any] = []

    def _mk_pin(p: dict[str, Any], x: float, y: float, angle: float) -> list[Any]:
        supply = ref_prefix in ("U", "IC") and is_supply_pin(str(p.get("name", "")))
        etype = str(p.get("type") or ("power_in" if supply else "passive"))
        return [
            Sym("pin"),
            Sym(etype),
            Sym("line"),
            [Sym("at"), round(x, 4), round(y, 4), angle],
            [Sym("length"), pin_len],
            [Sym("name"), str(p.get("name", "")), [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]]]],
            [Sym("number"), str(p["num"]), [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]]]],
        ]

    for p, y in zip(left_pins, l_ys):
        pin_nodes.append(_mk_pin(p, -half_w - pin_len, -y, 0))
    for p, y in zip(right_pins, r_ys):
        pin_nodes.append(_mk_pin(p, half_w + pin_len, -y, 180))
    for p, x in zip(top_pins, t_xs):
        pin_nodes.append(_mk_pin(p, x, half_h + pin_len, 270))
    for p, x in zip(bot_pins, b_xs):
        pin_nodes.append(_mk_pin(p, x, -half_h - pin_len, 90))

    sym_ast: list[Any] = [Sym("symbol"), name]
    if power_symbol:
        sym_ast.append([Sym("power")])
    sym_ast.extend([
        [Sym("pin_names"), [Sym("offset"), 1.016]],
        [Sym("exclude_from_sim"), Sym("no")],
        [Sym("in_bom"), Sym("no" if power_symbol else "yes")],
        [Sym("on_board"), Sym("no" if power_symbol else "yes")],
        [
            Sym("property"), "Reference", ref_prefix,
            [Sym("at"), -half_w, half_h + 2.54, 0],
            [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("justify"), Sym("left")]],
        ],
        [
            Sym("property"), "Value", value or name,
            [Sym("at"), half_w, half_h + 2.54, 0],
            [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("justify"), Sym("right")]],
        ],
        [
            Sym("property"), "Footprint", footprint,
            [Sym("at"), 0, -half_h - 2.54, 0],
            [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("hide"), Sym("yes")]],
        ],
        [
            Sym("property"), "Datasheet", datasheet,
            [Sym("at"), 0, -half_h - 5.08, 0],
            [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("hide"), Sym("yes")]],
        ],
        [
            Sym("property"), "Description", description,
            [Sym("at"), 0, -half_h - 7.62, 0],
            [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("hide"), Sym("yes")]],
        ],
        [Sym("symbol"), f"{name}_0_1", rect],
        [Sym("symbol"), f"{name}_1_1", *pin_nodes],
    ])
    lib_ast.append(sym_ast)
    safety.atomic_write_text(lib_path, sexpr.dump(lib_ast) + "\n")
    ensure_lib_table_entry(project_dir, "sym", library, f"{library}.kicad_sym")
    return {
        "ok": True,
        "lib_id": f"{library}:{name}",
        "path": str(lib_path),
        "pin_count": len(pins),
    }


def create_footprint(
    project_dir: Path,
    library: str,
    name: str,
    pads: list[dict[str, Any]],
    body: list[float] | None = None,
    courtyard_margin: float = 0.25,
    silk_lines: list[list[float]] | None = None,
    descr: str = "",
    smd: bool = True,
) -> dict[str, Any]:
    """Create a KiCad 10 `.kicad_mod` footprint in `<project_dir>/<library>.pretty/<name>.kicad_mod`.

    Each pad dict: {num, x, y, w, h, type? ('smd'|'thru_hole'|'np_thru_hole'), shape? ('roundrect'|'rect'|'circle'|'oval'),
                    drill?, layers?, rot?, rratio?, zone_connect?}
    `body`: [width, height] centered at (0,0) or [x0, y0, x1, y1] for Fab/CrtYd/SilkS outlines.
    """
    lib_dir = safety.contain(project_dir, f"{safety.safe_name(library, 'library name')}.pretty")
    lib_dir.mkdir(parents=True, exist_ok=True)
    mod_path = lib_dir / f"{safety.safe_name(name, 'footprint name')}.kicad_mod"

    fp: list[Any] = [
        Sym("footprint"),
        name,
        [Sym("version"), 20260206],
        [Sym("generator"), "neutron"],
        [Sym("generator_version"), "10.0"],
        [Sym("layer"), "F.Cu"],
        [Sym("descr"), descr or name],
        [Sym("attr"), Sym("smd" if smd else "through_hole")],
    ]

    # Compute pad bounds for automatic Reference/Value placement and courtyard
    min_x = min_y = 1e9
    max_x = max_y = -1e9
    for p in pads:
        x, y = float(p["x"]), float(p["y"])
        w, h = float(p["w"]), float(p["h"])
        min_x, max_x = min(min_x, x - w / 2), max(max_x, x + w / 2)
        min_y, max_y = min(min_y, y - h / 2), max(max_y, y + h / 2)

    if body:
        if len(body) == 2:
            bx0, by0, bx1, by1 = -body[0] / 2, -body[1] / 2, body[0] / 2, body[1] / 2
        else:
            bx0, by0, bx1, by1 = map(float, body[:4])
        min_x, max_x = min(min_x, bx0), max(max_x, bx1)
        min_y, max_y = min(min_y, by0), max(max_y, by1)
    elif not pads:
        bx0 = by0 = -1.0
        bx1 = by1 = 1.0
        min_x, min_y, max_x, max_y = bx0, by0, bx1, by1
    else:
        bx0, by0, bx1, by1 = min_x, min_y, max_x, max_y

    fp.append([
        Sym("property"), "Reference", "REF**",
        [Sym("at"), 0, round(min_y - 1.2, 3), 0],
        [Sym("layer"), "F.SilkS"],
        [Sym("uuid"), sexpr.new_uuid()],
        [Sym("effects"), [Sym("font"), [Sym("size"), 0.8, 0.8], [Sym("thickness"), 0.15]]],
    ])
    fp.append([
        Sym("property"), "Value", name,
        [Sym("at"), 0, round(max_y + 1.2, 3), 0],
        [Sym("layer"), "F.Fab"],
        [Sym("uuid"), sexpr.new_uuid()],
        [Sym("effects"), [Sym("font"), [Sym("size"), 0.8, 0.8], [Sym("thickness"), 0.15]]],
    ])

    def _rect_lines(x0: float, y0: float, x1: float, y1: float, layer: str, width: float) -> None:
        pts = [(x0, y0, x1, y0), (x1, y0, x1, y1), (x1, y1, x0, y1), (x0, y1, x0, y0)]
        for a, b, c, d in pts:
            fp.append([
                Sym("fp_line"),
                [Sym("start"), round(a, 4), round(b, 4)],
                [Sym("end"), round(c, 4), round(d, 4)],
                [Sym("stroke"), [Sym("width"), width], [Sym("type"), Sym("solid")]],
                [Sym("layer"), layer],
                [Sym("uuid"), sexpr.new_uuid()],
            ])

    # Fab body outline
    _rect_lines(bx0, by0, bx1, by1, "F.Fab", 0.1)
    # Courtyard
    cm = courtyard_margin
    _rect_lines(min_x - cm, min_y - cm, max_x + cm, max_y + cm, "F.CrtYd", 0.05)

    # Custom silkscreen lines (or pin-1 dot)
    if silk_lines:
        for ln in silk_lines:
            fp.append([
                Sym("fp_line"),
                [Sym("start"), round(ln[0], 4), round(ln[1], 4)],
                [Sym("end"), round(ln[2], 4), round(ln[3], 4)],
                [Sym("stroke"), [Sym("width"), 0.12], [Sym("type"), Sym("solid")]],
                [Sym("layer"), "F.SilkS"],
                [Sym("uuid"), sexpr.new_uuid()],
            ])
    elif pads:
        p0 = pads[0]
        fp.append([
            Sym("fp_circle"),
            [Sym("center"), round(bx0 - 0.5, 3), round(by0 - 0.5, 3)],
            [Sym("end"), round(bx0 - 0.35, 3), round(by0 - 0.5, 3)],
            [Sym("stroke"), [Sym("width"), 0.15], [Sym("type"), Sym("solid")]],
            [Sym("fill"), Sym("yes")],
            [Sym("layer"), "F.SilkS"],
            [Sym("uuid"), sexpr.new_uuid()],
        ])

    for p in pads:
        num = str(p.get("num", ""))
        ptype = str(p.get("type", "smd"))
        shape = str(p.get("shape", "roundrect" if ptype == "smd" else "circle"))
        x, y = round(float(p["x"]), 4), round(float(p["y"]), 4)
        rot = float(p.get("rot", 0))
        w, h = round(float(p["w"]), 4), round(float(p["h"]), 4)
        at_node = [Sym("at"), x, y, rot] if rot else [Sym("at"), x, y]
        layers = p.get("layers")
        if not layers:
            if ptype == "smd":
                layers = ["F.Cu", "F.Mask", "F.Paste"]
            elif ptype == "thru_hole":
                layers = ["*.Cu", "*.Mask"]
            else:
                layers = ["*.Cu", "*.Mask"]
        pad_node: list[Any] = [
            Sym("pad"),
            num,
            Sym(ptype),
            Sym(shape),
            at_node,
            [Sym("size"), w, h],
        ]
        if p.get("drill") is not None:
            dr = p["drill"]
            if isinstance(dr, (list, tuple)):
                pad_node.append([Sym("drill"), Sym("oval"), round(float(dr[0]), 4), round(float(dr[1]), 4)])
            else:
                pad_node.append([Sym("drill"), round(float(dr), 4)])
        pad_node.append([Sym("layers"), *layers])
        if shape == "roundrect":
            pad_node.append([Sym("roundrect_rratio"), float(p.get("rratio", 0.25))])
        if p.get("zone_connect") is not None:
            pad_node.append([Sym("zone_connect"), int(p["zone_connect"])])
        pad_node.append([Sym("uuid"), sexpr.new_uuid()])
        fp.append(pad_node)

    safety.atomic_write_text(mod_path, sexpr.dump(fp) + "\n")
    ensure_lib_table_entry(project_dir, "fp", library, f"{library}.pretty")
    return {
        "ok": True,
        "fp_id": f"{library}:{name}",
        "path": str(mod_path),
        "pad_count": len(pads),
    }


def copy_footprint(project_dir: Path, source_path: str, library: str, name: str | None = None) -> dict[str, Any]:
    """Copy an existing `.kicad_mod` file into the project's `<library>.pretty/` and register it."""
    src = Path(source_path)
    if not src.is_file() or src.suffix != ".kicad_mod":
        raise NeutronError(f"Not a .kicad_mod file: {src.name}")
    fp_name = name or src.stem
    lib_dir = safety.contain(project_dir, f"{safety.safe_name(library, 'library name')}.pretty")
    lib_dir.mkdir(parents=True, exist_ok=True)
    dst = lib_dir / f"{safety.safe_name(fp_name, 'footprint name')}.kicad_mod"
    ast = sexpr.parse(src.read_text(encoding="utf-8"))
    if ast and ast[0] in ("footprint", "module"):
        ast[0] = Sym("footprint")
        ast[1] = fp_name
    safety.atomic_write_text(dst, sexpr.dump(ast) + "\n")
    ensure_lib_table_entry(project_dir, "fp", library, f"{library}.pretty")
    return {"ok": True, "fp_id": f"{library}:{fp_name}", "path": str(dst)}
