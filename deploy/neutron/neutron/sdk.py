"""`nt`: the one object a script or a recipe works with.

Every method checks and repairs its arguments, does one thing, and returns a small plain result. A method that
could not do its job raises NeutronError, so a script stops there and its transaction is rolled back. An audit that
found problems is not a failure: it returns them.
"""
from __future__ import annotations

import base64
import contextlib
import inspect
import io
import math
from pathlib import Path
from typing import Any, Callable, Iterator

from . import __version__, audits, board, cli_tools, diff, heal, ipc, kicli, libraries, obstacles, pcb, place, recipes, rf, router, safety, schematic, sexpr, shape, signoff, timing, verify, zones
from .errors import NeutronError, close, unknown
from .ops import OP_ALIASES, PCB_OPS, SCH_OPS, Op

MAX_IMAGE_BYTES = 1_500_000
MAX_IMAGES = 6
PRIMS: dict[str, tuple[str, str]] = {}


def prim(group: str, tags: str = "") -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Make a method known to the planner and to `nt.help`."""
    def add(fn: Callable[..., Any]) -> Callable[..., Any]:
        PRIMS[fn.__name__] = (group, tags)
        return fn
    return add


def _ok(res: Any) -> Any:
    """Raise when a call failed; else drop the fields the run's own summary carries anyway."""
    if not isinstance(res, dict):
        return res
    if res.get("ok") is False:
        if res.get("errors") and isinstance(res["errors"], list) and "total_ops" in res:
            raise heal.batch_error(res["errors"], res["total_ops"])
        if res.get("missing_footprints"):
            rows = res["missing_footprints"]
            raise NeutronError("Parts without a usable footprint: " + "; ".join(f"{r['ref']} ({r['error']})" for r in rows[:6]), missing=rows[6:12])
        if res.get("error"):
            raise NeutronError(str(res["error"]).strip()[:600], **{k: v for k, v in res.items() if k not in ("ok", "error", "applied")})
        return res
    out = {k: v for k, v in res.items() if k not in ("ok", "applied", "file", "checkpoint", "dry_run")}
    if res.get("applied") is False and not res.get("dry_run"):
        out["applied"] = False  # nothing needed changing
    delta = out.pop("delta", None)
    return {**delta, **out} if isinstance(delta, dict) else out


class Batch:
    """Operations collected by `with nt.batch() as b:` and applied together at the end."""

    def __init__(self, nt: "Neutron", sheet: str | None) -> None:
        self._nt, self._sheet = nt, sheet
        self.pcb: list[dict[str, Any]] = []
        self.sch: list[dict[str, Any]] = []
        self.result: dict[str, Any] = {}

    def __enter__(self) -> "Batch":
        return self

    def __exit__(self, kind: Any, exc: Any, tb: Any) -> bool:
        if kind is None:
            if self.sch:
                self.result["schematic"] = self._nt.sch_edit(self.sch, sheet=self._sheet)
            if self.pcb:
                self.result["pcb"] = self._nt.pcb_edit(self.pcb)
        return False

    def __getattr__(self, name: str) -> Callable[..., None]:
        name = OP_ALIASES.get(name, name)
        spec = PCB_OPS.get(name) or SCH_OPS.get(name)
        if spec is None:
            raise AttributeError(str(unknown("operation", name, [*PCB_OPS, *SCH_OPS])))
        rows = self.pcb if name in PCB_OPS else self.sch
        return lambda *a, **kw: rows.append(_op_dict(spec, a, kw))


def _op_dict(spec: Op, args: tuple[Any, ...], kw: dict[str, Any]) -> dict[str, Any]:
    names = list(spec.params)
    if len(args) > len(names):
        raise NeutronError(f"{spec.name} takes at most {len(names)} arguments. Signature: {spec.sig}")
    out = dict(zip(names, args))
    twice = out.keys() & kw.keys()
    if twice:
        raise NeutronError(f"{spec.name} got {sorted(twice)[0]} twice. Signature: {spec.sig}")
    return {"op": spec.name, **out, **kw}


class Neutron:
    """KiCad projects as Python calls. `nt.help("name")` explains one call, `nt.plan("task")` finds some."""

    def __init__(self, cache: safety.ProjectCache | None = None, library: recipes.Library | None = None, sources: dict[str, str] | None = None) -> None:
        self._cache = cache or safety.ProjectCache()
        self._lib = library or recipes.Library(self._cache)
        self._sources = sources if sources is not None else {}  # the texts of this session's scripts
        self._block: Any = None
        self._images: list[dict[str, Any]] = []
        self._notes: list[str] = []
        self._running: list[str] = []
        self._open: dict[Path, list[Any]] = {}  # documents inside a running `with nt.edit_board()` block

    def __enter__(self) -> "Neutron":
        """`with neutron.open() as nt:` is one step to undo, put back when the block raises."""
        if self._block is not None:
            raise NeutronError("This block is open already")
        self._cache.asked.clear()
        self._block = self._cache.transaction("script block").__enter__()
        return self

    def __exit__(self, kind: Any, exc: Any, tb: Any) -> bool:
        block, self._block = self._block, None
        return bool(block.__exit__(kind, exc, tb))

    def __getattr__(self, name: str) -> Any:
        if name.startswith("_"):
            raise AttributeError(name)
        if name == "add_board_text":
            return self.add_text  # what it is called next to add_label and the other schematic texts
        have = self._lib.all()
        if name in have:
            return self._recipe_call(have[name])
        near = [OP_ALIASES[name]] if name in OP_ALIASES else close(name, [*PRIMS, *PCB_OPS, *SCH_OPS, *have])
        raise AttributeError(f"nt has no {name!r}." + (f" Did you mean {', '.join('nt.' + n for n in near)}?" if near else "") + " Search with nt.plan('...').")

    def _recipe_call(self, rec: recipes.Recipe) -> Callable[..., Any]:
        """A recipe as a method: `nt.fanout("U1", gap=0.5)`."""
        def call(*args: Any, dry_run: bool = False, **params: Any) -> Any:
            names = [p.name for p in rec.params]
            if len(args) > len(names):
                raise NeutronError(f"nt.{rec.signature()} takes at most {len(names)} arguments")
            given = dict(zip(names, args))
            twice = given.keys() & params.keys()
            if twice:
                raise NeutronError(f"nt.{rec.signature()} got {sorted(twice)[0]} twice")
            return self.run_recipe(rec.name, dry_run=dry_run, **given, **params)
        call.__name__, call.__doc__ = rec.name, rec.summary
        return call

    # ------------------------------------------------------------------ Internals

    def _pcb_path(self) -> Path:
        return self._cache.resolve_file(".kicad_pcb")

    def _board(self) -> list[Any]:
        """The cached board, for reading only."""
        return self._cache.load(self._pcb_path()).ast

    def _sheet(self, sheet: str | None) -> Path:
        return self._cache.resolve_file(".kicad_sch", explicit_path=sheet)

    def _net_list(self, nets: Any) -> list[str]:
        have = board.all_names(self._board())
        return [heal.net(have, n) for n in heal.as_list(nets)]

    def _layer_list(self, layers: Any) -> list[str] | None:
        if not layers:
            return None
        have = heal.layers_on(self._board())
        return [heal.layer(have, x) for x in heal.as_list(layers)]

    def _xy(self, v: Any) -> list[float]:
        p = heal.point(v)
        if isinstance(p, dict):
            q = self.pad(f"{p['ref']}.{p['pad']}")
            return [q["x"], q["y"]]
        return [float(p[-2]), float(p[-1])]

    def _note(self, notes: list[str]) -> None:
        self._notes += [n for n in notes if n not in self._notes]

    @contextlib.contextmanager
    def _shared(self, path: Path) -> Iterator[None]:
        """Let a call inside a `with nt.edit_board() as ast:` block see that block's changes, and the block see the call's.

        The block's document is written first and brought up to date after. Nodes the call did not touch stay the same
        objects, so a script may go on using those it holds.
        """
        ast = self._open.get(path.resolve())
        if ast is None:
            yield
            return
        with self._cache.transaction("edit block"):
            self._cache.save(path, _checked(ast, "kicad_pcb" if path.suffix == ".kicad_pcb" else "kicad_sch"))
            yield
        fresh = self._cache.clone_ast(path)
        mine = {str(sexpr.scalar(n, "uuid")): n for n in ast if isinstance(n, list) and sexpr.first(n, "uuid")}
        for i, n in enumerate(fresh):
            old = mine.get(str(sexpr.scalar(n, "uuid"))) if isinstance(n, list) and sexpr.first(n, "uuid") else None
            if old is not None:
                if old != n:
                    old[:] = n
                fresh[i] = old
        ast[:] = fresh
        ast.base_sha = fresh.base_sha  # type: ignore[attr-defined]

    @contextlib.contextmanager
    def _editing(self, path: Path, head: str) -> Iterator[list[Any]]:
        key = path.resolve()
        if key in self._open:  # a block inside a block works on the same document
            yield self._open[key]
            return
        with self._cache.transaction("edit_board" if head == "kicad_pcb" else "edit_schematic"):
            ast = self._open[key] = self._cache.clone_ast(path)
            try:
                yield ast
            finally:
                self._open.pop(key, None)
            self._cache.save(path, _checked(ast, head))

    # ------------------------------------------------------------------ Project

    @prim("project", "health info version checkpoint")
    def status(self) -> dict[str, Any]:
        """Open project, its files, the kicad-cli version and the recipes at hand."""
        out: dict[str, Any] = {"neutron": __version__, "kicad_cli": kicli.cli_version() or "not found"}
        try:
            d = self._cache.project_dir()
        except NeutronError as e:
            return {**out, "project": None, "hint": str(e)}
        cps = safety.CheckpointManager(d).list_checkpoints(1)
        good, bad = self._lib.project()
        return shape.strip_empty({
            **out, **self._cache.status(), "folder": self._cache.show(d),
            "files": [p.relative_to(d).as_posix() for p in safety.design_files(d)][:40],
            "last_checkpoint": cps[0]["id"] if cps else None,
            "project_recipes": sorted(good), "unreadable_recipes": bad,
        })

    @prim("project", "switch load board")
    def open(self, path: str) -> dict[str, Any]:
        """Work on this project: its folder, or a .kicad_pro, .kicad_pcb or .kicad_sch file."""
        p = self._cache.set_project(path)
        return {"project": self._cache.show(p), **{s[1:]: f.name for s, f in self._cache.focus.items()}}

    @prim("project", "new init start blank")
    def create(self, directory: str, name: str, title: str = "", rev: str = "A", copper_layers: int = 2, paper: str = "A3", kicad_version: int | None = None, overwrite: bool = False) -> dict[str, Any]:
        """Make a new project and open it. The file format follows the installed kicad-cli unless kicad_version (9 or 10) is given."""
        if copper_layers < 2 or copper_layers > 32 or copper_layers % 2:
            raise NeutronError("copper_layers must be an even number from 2 to 32")
        ver = kicad_version or (9 if kicli.cli_major() == 9 else 10)
        res = _ok(schematic.create_project(self._cache, directory, name, title=title, rev=rev, paper=paper, copper_layers=int(copper_layers), overwrite=overwrite, kicad_version=int(ver)))
        self._cache.focus = {}
        return {"project": self._cache.show(Path(res["project"])), "copper_layers": copper_layers, "kicad_version": ver}

    @prim("project", "overview parts size counts board schematic")
    def summary(self) -> dict[str, Any]:
        """The board and schematic in a few numbers. Reads files only."""
        self._cache.project_dir()
        out: dict[str, Any] = {}
        for key, fn in (("pcb", lambda: pcb.pcb_summary(self._cache)), ("schematic", lambda: {"symbols": schematic.list_schematic_symbols(self._cache, limit=1)["total"]})):
            try:
                out[key] = fn()
            except NeutronError as e:
                out[key] = str(e)
        return out

    @prim("project", "netclass drc clearance width differential rules")
    def netclasses(self, netclasses: list[dict[str, Any]] | None = None, patterns: list[dict[str, str]] | None = None, rules: dict[str, Any] | None = None, custom_rules: list[dict[str, Any]] | None = None) -> dict[str, Any]:
        """Set net classes ({'name', 'track_width', 'clearance', ...}), patterns ({'pattern', 'netclass'}) and board or custom rules."""
        for n in netclasses or []:
            if "name" not in n:
                raise NeutronError("Each net class needs a 'name'")
        return _ok(schematic.update_project_netclasses(self._cache, netclasses=netclasses, patterns=patterns, rules=rules, custom_rules=custom_rules))

    # ------------------------------------------------------------------ Undo

    @prim("undo", "history list restore points")
    def checkpoints(self, limit: int = 10) -> list[dict[str, Any]]:
        """The newest checkpoints. Every run that changed files made one."""
        return safety.CheckpointManager(self._cache.project_dir()).list_checkpoints(limit)

    @prim("undo", "save point snapshot backup")
    def checkpoint(self, label: str = "manual") -> str:
        """Keep a copy of all design files now, and return its id."""
        d = self._cache.project_dir()
        return safety.CheckpointManager(d).create(label, safety.design_files(d))

    @prim("undo", "revert restore rollback back")
    def undo(self, id: str | None = None) -> dict[str, Any]:
        """Take back the last run that changed files, or go back to a checkpoint id."""
        cm = safety.CheckpointManager(self._cache.project_dir())
        rec, _ = cm.read(id)
        with self._cache.transaction(f"undo {rec['id']}") as txn:
            outer = txn._outer()
            if outer.checkpoint is None:
                outer.label = f"undo {rec['id']}"
            return cm.restore(rec["id"])

    @prim("undo", "compare changes since checkpoint difference")
    def diff(self, id: str | None = None) -> dict[str, Any]:
        """What changed since the last checkpoint, or since a checkpoint id."""
        rec, files = safety.CheckpointManager(self._cache.project_dir()).read(id)
        out: dict[str, Any] = {"since": rec["id"], "label": rec["label"]}
        for p, old in files.items():
            now = p.read_bytes() if p.is_file() else None
            if now != old:
                out[p.name] = _file_diff(p, old, now)
        return out

    # ------------------------------------------------------------------ Schematic

    @prim("schematic", "batch edit symbols wires")
    def sch_edit(self, ops: list[dict[str, Any]], sheet: str | None = None, dry_run: bool = False) -> dict[str, Any]:
        """Apply schematic operations [{'op': 'add_symbol', ...}, ...] together, or none of them."""
        path = self._sheet(sheet)
        with self._shared(path):
            good, notes = heal.ops(ops, SCH_OPS, self._cache.load(path).ast)
            self._note(notes)
            return _ok(schematic.edit_schematic_batch(self._cache, good, sheet=str(path), dry_run=dry_run))

    @prim("schematic", "list parts components values mpn")
    def symbols(self, filter: str | None = None, sheet: str | None = None, include_power: bool = False, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """Schematic symbols with value, footprint and part numbers. Sub-sheets included."""
        return schematic.list_schematic_symbols(self._cache, sheet=sheet and str(self._sheet(sheet)), filter_str=filter, include_power=include_power, offset=offset, limit=limit)

    @prim("schematic", "netlist nets pins connectivity")
    def sch_nets(self, filter: str | None = None, sheet: str | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """The schematic's nets and their pins, from kicad-cli."""
        data = schematic.export_netlist_data(self._sheet(sheet))
        rows = [{"net": n, "pins": pins if len(pins) <= 12 else [*pins[:10], f"+{len(pins) - 10}"]} for n, pins in sorted(data["nets"].items())]
        return shape.paginate(rows, offset=offset, limit=limit, filter_str=filter)

    @prim("schematic", "bill of materials parts grouped quantity lcsc mpn")
    def bom(self, filter: str | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """Parts grouped by value, footprint and part number, from kicad-cli."""
        groups: dict[tuple[str, ...], list[str]] = {}
        for r, p in sorted(schematic.export_netlist_data(self._sheet(None))["parts"].items()):
            groups.setdefault((p.get("value", ""), p.get("footprint", "").split(":", 1)[-1], p.get("mpn", ""), p.get("lcsc", "")), []).append(r)
        rows = [shape.strip_empty({"qty": len(refs), "value": k[0], "footprint": k[1], "mpn": k[2], "lcsc": k[3], "refs": refs[:12]}) for k, refs in sorted(groups.items())]
        return shape.paginate(rows, offset=offset, limit=limit, filter_str=filter)

    @prim("schematic", "update pcb from schematic import netlist footprints parity")
    def sync_to_pcb(self, add_missing: bool = True, remove_extra: bool = False, dry_run: bool = False) -> dict[str, Any]:
        """Bring parts, values, part numbers and nets from the schematic to the board. Placement and routing stay."""
        with self._shared(self._pcb_path()), self._shared(self._sheet(None)):
            return _ok(schematic.sync_schematic_to_pcb(self._cache, add_missing=add_missing, remove_extra=remove_extra, dry_run=dry_run))

    @prim("edit", "net tie kelvin sense star ground agnd pgnd join nets shunt 4-wire")
    def add_net_tie(self, nets: list[str], at: list[float] | str, ref: str | None = None, rot: float | None = None, side: str = "F", size_mm: float = 0.5, through_hole: bool = False, sch_at: list[float] | None = None, sheet: str | None = None) -> dict[str, Any]:
        """Join 2 to 4 nets at one point, on the schematic and the board: a Kelvin tap (nets=['VIN', 'SENSE_P'], at='RS1.1') or a star ground (nets=['PGND', 'AGND'], at=[x, y]).

        at a pad finds the nearest free spot, with the tie's pad of that net towards it. The same call again moves the tie. Returns where its pads are, to route to.
        """
        names = [str(n).strip() for n in heal.as_list(nets)]
        if not 2 <= len(names) <= 4 or len(set(names)) != len(names):
            raise NeutronError("add_net_tie joins 2, 3 or 4 different nets")
        fp_name = f"NetTie:NetTie-{len(names)}_{'THT' if through_hole else 'SMD'}_Pad{float(size_mm):.1f}mm"
        root = self._cache.project_dir()
        footprint = libraries.load_footprint_ast(fp_name, root)
        path, notes = self._pcb_path(), []
        try:
            page: Path | None = self._sheet(sheet)
        except NeutronError:
            page = None
        with self._cache.transaction("add_net_tie"):
            have = {n for n in board.all_names(self._board()) if n}
            names = [heal.net(have, n, must_exist=False) for n in names]
            fresh = [n for n in names if n not in have]
            mine = next((f for f in sexpr.find(self._board(), "footprint") if sexpr.first(f, "net_tie_pad_groups") and (
                sexpr.get_property(f, "Reference") == ref or not ref and {board.net_name(p, board.net_ids(self._board())).lstrip("/") for p in sexpr.find(f, "pad")} == {n.lstrip("/") for n in names})), None)
            taken = set(heal.refs_of(self._board()))
            if page:
                taken |= {r["ref"] for r in self.symbols(limit=100000)["items"]}
            name = ref or (sexpr.get_property(mine, "Reference") if mine else next(f"NT{i}" for i in range(1, 10000) if f"NT{i}" not in taken))
            pin_nets = {str(i): n for i, n in enumerate(names, 1)}
            if page:
                doc = self._cache.load(page).ast
                old = schematic._find_placed_symbol(doc, name)
                where = self._xy(sch_at) if sch_at else list(schematic._pose(old)[:2]) if old else schematic.free_spot(doc)
                rows: list[dict[str, Any]] = [{"op": "add_symbol", "ref": name, "lib_id": f"Device:NetTie_{len(names)}", "x": where[0], "y": where[1], "value": "NetTie", "footprint": fp_name}]
                rows += [{"op": "connect_pin", "ref": name, "pins": {num: n.lstrip("/")}, "label_kind": schematic.label_kind(doc, n)} for num, n in pin_nets.items()]
                self.sch_edit(rows, sheet=str(page))
                if kicli.cli_path():
                    with self._shared(path):  # the board takes the names the netlist gives these nets
                        _ok(schematic.sync_schematic_to_pcb(self._cache, only={name}))
                    pads = next(f for f in sexpr.find(self._board(), "footprint") if sexpr.get_property(f, "Reference") == name)
                    pin_nets = {str(p[1]): board.net_name(p, board.net_ids(self._board())) for p in sexpr.find(pads, "pad")}
                else:
                    notes.append("Without kicad-cli the net names on the board are taken as given")
            else:
                notes.append("This project has no schematic, so the tie is on the board only")
            if fresh:
                notes.append(f"{', '.join(fresh)} {'is' if len(fresh) == 1 else 'are'} new on the board")
            pad = heal.split_pad(at)
            if pad:
                target = self._pad_name(at)
                spot = pcb.spot_near_pad(self._board(), footprint, target, pin_nets) if mine is None or rot is not None else pcb._fp_pose(mine)[:3]
                if isinstance(spot, dict):
                    raise NeutronError(f"No free spot for a net tie within 8 mm of {target}. In the way: {obstacles.sentence(spot['blocking_obstacles'])}", **spot)
                x, y, turn = spot
                host = pcb._find_fp(self._board(), target.rsplit(".", 1)[0])
                side = pcb._fp_pose(host)[3][0] if host else side
            else:
                (x, y), turn = self._xy(at), rot or 0.0
            self.pcb_edit([{"op": "place_footprint", "ref": name, "fp_id": fp_name, "x": x, "y": y, "rot": turn, "side": side, "value": "NetTie", "pad_nets": pin_nets}])
        self._note(notes)
        return {"ref": name, "footprint": fp_name, "at": [x, y], "rot": turn, "pads": {f"{name}.{num}": {"net": n, "at": [self.pad(f"{name}.{num}")[k] for k in ("x", "y")]} for num, n in pin_nets.items()}, **({"schematic": page.name} if page else {})}

    # ------------------------------------------------------------------ Board: reading

    @prim("query", "list components positions placement")
    def footprints(self, filter: str | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """Footprints with value, position and side."""
        return pcb.list_footprints(self._cache, filter_str=filter, offset=offset, limit=limit)

    @prim("query", "position rotation side location")
    def pose(self, ref: str) -> dict[str, Any]:
        """Where one footprint is: x, y, rot, side."""
        ast = self._board()
        r = heal.ref(ast, ref)
        x, y, rot, lay = pcb._fp_pose(pcb._find_fp(ast, r))
        return {"ref": r, "x": round(x, 4), "y": round(y, 4), "rot": round(rot, 2), "side": lay[0]}

    @prim("query", "pin coordinates net size position")
    def pads(self, refs: str | list[str]) -> dict[str, Any]:
        """All pads of some footprints with board position, net and size."""
        ast = self._board()
        return pcb.get_footprint_pads(self._cache, [heal.ref(ast, r) for r in heal.as_list(refs)])["footprints"]

    @prim("query", "pin coordinates one net position")
    def pad(self, pad: str) -> dict[str, Any]:
        """One pad, 'U1.5': x, y, net, size."""
        p = heal.split_pad(pad)
        if not p:
            raise NeutronError(f"A pad is written 'U1.5', got {pad!r}")
        ast = self._board()
        r = heal.ref(ast, p["ref"])
        heal._pad_exists(ast, r, p["pad"])
        row = next(q for q in pcb.get_footprint_pads(self._cache, [r])["footprints"][r]["pads"] if q["num"] == p["pad"])
        return {"pad": f"{r}.{p['pad']}", "x": row["at"][0], "y": row["at"][1], "net": row.get("net", ""), "size": row.get("size")}

    @prim("query", "list nets pads connections pins")
    def nets(self, filter: str | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """The board's nets and the pads on each."""
        ast = self._board()
        ids = board.net_ids(ast)
        rows: dict[str, list[str]] = {n: [] for n in board.all_names(ast) if n}
        for fp in sexpr.find(ast, "footprint"):
            r = sexpr.get_property(fp, "Reference")
            for p in sexpr.find(fp, "pad"):
                n = board.net_name(p, ids)
                if n:
                    rows[n].append(f"{r}.{p[1]}")
        items = [{"net": n, "pads": p if len(p) <= 12 else [*p[:10], f"+{len(p) - 10}"]} for n, p in sorted(rows.items())]
        return shape.paginate(items, offset=offset, limit=limit, filter_str=filter)

    @prim("query", "length skew delay vias layers differential matching")
    def net_stats(self, nets: str | list[str] | None = None, filter: str | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """Routed length, vias, layers and delay per net, and the skew of differential pairs."""
        return _ok(pcb.pcb_net_stats(self._cache, nets=self._net_list(nets) if nets else None, filter_str=filter, offset=offset, limit=limit))

    @prim("query", "tracks vias zones text segments select region find")
    def items(self, kind: str = "track", net: str | None = None, layer: str | None = None, region: list[float] | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """Board items of one kind (track, via, zone, text), by net, layer or region [x0, y0, x1, y1]."""
        kinds = {"track": ("segment", "arc"), "via": ("via",), "zone": ("zone",), "text": ("gr_text",)}
        k = str(kind).lower().rstrip("s")
        if k not in kinds:
            raise unknown("kind", kind, kinds)
        ast = self._board()
        ids, want = board.net_ids(ast), self._net_list(net)
        lay = heal.layer(heal.layers_on(ast), layer) if layer else None
        rows = []
        for tag in kinds[k]:
            for n in sexpr.find(ast, tag):
                name = board.net_name(n, ids)
                on = [str(x) for x in (sexpr.first(n, "layers") or sexpr.first(n, "layer") or [None])[1:]]
                if want and name not in want or lay and lay not in on and not (k == "via" and lay.endswith(".Cu")):
                    continue
                if k == "track":
                    a, b = board.xy(n, "start"), board.xy(n, "end")
                    pts, row = [a, b], {"net": name, "layer": on[0], "from": a, "to": b, "width": sexpr.scalar(n, "width")}
                elif k == "zone":
                    ring = sexpr.first(sexpr.first(n, "polygon") or [], "pts") or []
                    pts = [(float(p[1]), float(p[2])) for p in sexpr.find(ring, "xy")]
                    xs, ys = [p[0] for p in pts] or [0], [p[1] for p in pts] or [0]
                    row = {"net": name, "name": sexpr.scalar(n, "name", ""), "layers": on, "bbox": [min(xs), min(ys), max(xs), max(ys)],
                           "keepout": bool(sexpr.first(n, "keepout")), "filled": bool(sexpr.first(n, "filled_polygon"))}
                else:
                    at = board.xy(n, "at")
                    pts, row = [at], {"net": name, "at": at, "size": sexpr.scalar(n, "size"), "drill": sexpr.scalar(n, "drill")} if k == "via" else {"text": str(n[1]), "at": at, "layer": on[0]}
                if region and not any(region[0] <= x <= region[2] and region[1] <= y <= region[3] for x, y in pts):
                    continue
                rows.append(shape.strip_empty(row))
        return shape.paginate(rows, offset=offset, limit=limit)

    def _pad_name(self, pad: Any) -> str:
        """'u1.5' as the board writes it, checked."""
        p = heal.split_pad(pad) or (pad if isinstance(pad, dict) and {"ref", "pad"} <= pad.keys() else None)
        if not p:
            raise NeutronError(f"A pad is written 'U1.5', got {pad!r}")
        ast = self._board()
        r = heal.ref(ast, p["ref"])
        heal._pad_exists(ast, r, str(p["pad"]))
        return f"{r}.{p['pad']}"

    @prim("query", "block blocks blocked blocking way copper pads tracks vias keepouts pours in region near")
    def obstacles(self, layer: str | None = None, bbox: list[float] | None = None, exclude_nets: str | list[str] | None = None, limit: int = 200) -> dict[str, Any]:
        """Everything a track has to avoid (pads, tracks, vias, pours, keepouts, copper art) on a layer and in [x0, y0, x1, y1], with ref, net and bbox."""
        ast = self._board()
        if bbox is not None and len(bbox) != 4:
            raise NeutronError("bbox is [x0, y0, x1, y1] in mm")
        area = [min(bbox[0], bbox[2]), min(bbox[1], bbox[3]), max(bbox[0], bbox[2]), max(bbox[1], bbox[3])] if bbox else None
        rows = obstacles.listing(ast, heal.layer(heal.layers_on(ast), layer) if layer else None, area, self._net_list(exclude_nets))
        return {"total": len(rows), "items": rows[: max(1, int(limit))]}

    @prim("query", "routed length between two pads pin to pin shortest delay")
    def path_length(self, net: str | None = None, pad_a: str = "", pad_b: str = "", v_outer: float = 0.17, v_inner: float = 0.15) -> dict[str, Any]:
        """Shortest routed copper from pad_a to pad_b ('U1.5', 'J1.A6'): length, vias, layers, delay. Stubs and ties to doubled pads (USB-C A6/B6) do not count. No pours."""
        a, b = self._pad_name(pad_a), self._pad_name(pad_b)
        ast = self._board()
        on = {q: self.pad(q)["net"] for q in (a, b)}
        name = self._net_list(net)[0] if net else on[a]
        for q, n in on.items():
            if n != name:
                raise NeutronError(f"{q} is on {n or 'no net'}, not on {name or 'a net'}")
        got = timing.paths(ast, {name}, v_outer, v_inner, {name: (a, b)}).get(name)
        if not got or got.get("broken"):
            near = min(((math.dist(p, (self.pad(b)["x"], self.pad(b)["y"])), lay, p) for lay, p in (got or {}).get("points", [])), default=None)
            raise NeutronError(
                f"No routed copper joins {a} and {b} (pours are not counted)." + (f" From {a} it gets to {[round(v, 3) for v in near[2]]} on {near[1]}, {near[0]:.2f} mm short." if near else f" Nothing is routed from {a}."),
                closest_point={"at": [round(v, 3) for v in near[2]], "layer": near[1], "mm_to_end": round(near[0], 3)} if near else None, reaches=[r for r in (got or {}).get("reaches", []) if r != a])
        total = sum(board.track_path(t)[1] for t in board.tracks(ast) if board.net_name(t, {}) == name)
        return {"net": name, "from": a, "to": b, "length_mm": round(got["length_mm"], 4), "via_mm": round(got["via_z_mm"], 4), "vias": got["vias"], "layers": got["layers"],
                "delay_ps": round(got["delay_ps"], 3), "off_path_mm": round(max(0.0, total - got["length_mm"]), 3)}

    @prim("query", "clearance free space collision via spot")
    def is_clear(self, x: float, y: float, size: float = 0.45, drill: float = 0.2, net: str = "", clearance: float = 0.2) -> bool:
        """Whether a via of this size fits here without touching other nets, holes or keepouts."""
        name = self._net_list(net)[0] if net else ""
        return bool(pcb._SpatialIndex(self._board()).is_via_clear(float(x), float(y), size, drill, name, clr=clearance))

    @prim("query", "raw ast sexpr custom inspect")
    def board(self) -> list[Any]:
        """A copy of the board as nested lists, to inspect with `sexpr`. Changes to it are not saved: use nt.edit_board()."""
        return self._cache.clone_ast(self._pcb_path())

    @prim("query", "raw ast sexpr custom inspect schematic")
    def schematic(self, sheet: str | None = None) -> list[Any]:
        """A copy of a schematic sheet as nested lists. Changes to it are not saved: use nt.edit_schematic()."""
        return self._cache.clone_ast(self._sheet(sheet))

    # ------------------------------------------------------------------ Board: changing

    @prim("edit", "batch edit place route transaction layout")
    def pcb_edit(self, ops: list[dict[str, Any]], dry_run: bool = False) -> dict[str, Any]:
        """Apply board operations [{'op': 'route_track', ...}, ...] together, or none of them."""
        path = self._pcb_path()
        with self._shared(path):
            good, notes = heal.ops(ops, PCB_OPS, self._cache.load(path).ast)
            self._note(notes)
            return _ok(pcb.edit_pcb_batch(self._cache, good, pcb=str(path), dry_run=dry_run))

    @prim("edit", "place decoupling bypass capacitor resistor crystal part component next to beside near close pin pad free spot clear courtyard bottom side automatic")
    def place_near(self, parts: dict[str, str], side: str | None = None, reach: float = 3.0, clearance: float | None = None, rots: list[float] | None = None, dry_run: bool = False) -> dict[str, Any]:
        """Put parts beside the pads they serve, {'C5': 'U1.26', 'C6': 'U1.31'}: each as close as it fits with its pad of that net towards it, none touching another's courtyard or copper. All parts of one call are fitted together; a part already on the board is only moved. side 'F' or 'B', else the pad's own. reach: farthest pad-to-pad distance in mm. What does not fit is in `failed` with what is in the way."""
        ast = self._board()
        if not isinstance(parts, dict) or not parts:
            raise NeutronError("parts is a dict of part: pad, such as {'C5': 'U1.26'}")
        wants = {heal.ref(ast, r): self._pad_name(t) for r, t in parts.items()}
        for r, t in wants.items():
            if t.rsplit(".", 1)[0] in wants:
                raise NeutronError(f"{r} goes beside {t}, which is being placed in the same call. Place that part first.")
        on = None if side is None else {"f": "F", "front": "F", "top": "F", "f.cu": "F", "b": "B", "back": "B", "bottom": "B", "b.cu": "B"}.get(str(side).lower())
        if side is not None and on is None:
            raise unknown("side", side, ("F", "B"))
        reach = heal.number(reach, "reach")
        if not 0 < reach <= 25:
            raise NeutronError("reach must be between 0 and 25 mm")
        rows, failed = place.near(ast, self._pcb_path(), wants, on, reach, clearance, tuple(float(r) % 360 for r in rots) if rots else place.ROTATIONS)
        if rows and not dry_run:
            self.pcb_edit([{"op": "place_footprint", "ref": r["ref"], "x": r["at"][0], "y": r["at"][1], "rot": r["at"][2], "side": r["side"]} for r in rows])
        return {"placed": rows, **({"failed": failed} if failed else {}), **({"dry_run": True} if dry_run else {})}

    @prim("query", "around near surroundings neighbourhood context region everything parts pads tracks vias courtyard outline free space look at")
    def around(self, what: str | list[str] | list[float], reach: float = 3.0, layers: str | list[str] | None = None) -> dict[str, Any]:
        """Everything round a part 'U1', a pad 'U1.5', several of them, or in a box [x0, y0, x1, y1]: parts with pose, courtyard and pads, tracks, vias, keepouts. One call instead of reading the file."""
        ast = self._board()
        if isinstance(what, (list, tuple)) and len(what) == 4 and all(isinstance(v, (int, float)) for v in what):
            x0, y0, x1, y1 = map(float, what)
            area = [min(x0, x1), min(y0, y1), max(x0, x1), max(y0, y1)]
        else:
            boxes = []
            for w in heal.as_list(what):
                if heal.split_pad(w):
                    q = self.pad(w)
                    boxes.append((q["x"], q["y"], q["x"], q["y"]))
                else:
                    boxes.append(place.courtyard(pcb._find_fp(ast, heal.ref(ast, w))).bounds)
            if not boxes:
                raise NeutronError("Give a part, a pad or a box [x0, y0, x1, y1]")
            area = [min(b[0] for b in boxes) - reach, min(b[1] for b in boxes) - reach, max(b[2] for b in boxes) + reach, max(b[3] for b in boxes) + reach]
        return place.around(ast, area, self._layer_list(layers))

    @prim("edit", "refill pour copper zone plane ground flood unfilled")
    def fill_zones(self, nets: str | list[str] | None = None, method: str = "auto") -> dict[str, Any]:
        """Fill the copper pours and save the board. method: auto (KiCad's own filler, else shapely), kicad-cli, pcbnew or shapely. Empty pours are listed with the reason."""
        path = self._pcb_path()
        with self._shared(path):
            return _ok(zones.fill_zones(self._cache, nets=self._net_list(nets) or None, method=method, pcb=str(path)))

    @prim("edit", "collect many operations at once faster")
    def batch(self, sheet: str | None = None) -> Batch:
        """`with nt.batch() as b: b.add_via(...); b.route_track(...)` writes once at the end. Much faster than single calls."""
        return Batch(self, sheet)

    @prim("edit", "raw ast custom modify sexpr")
    @contextlib.contextmanager
    def edit_board(self) -> Iterator[list[Any]]:
        """`with nt.edit_board() as ast:` change the board's nested lists; saved when the block ends well."""
        with self._editing(self._pcb_path(), "kicad_pcb") as ast:
            yield ast

    @prim("edit", "raw ast custom modify sexpr schematic")
    @contextlib.contextmanager
    def edit_schematic(self, sheet: str | None = None) -> Iterator[list[Any]]:
        """`with nt.edit_schematic() as ast:` change a sheet's nested lists; saved when the block ends well."""
        with self._editing(self._sheet(sheet), "kicad_sch") as ast:
            yield ast

    @prim("edit", "autorouter multilayer astar connect route all")
    def route_nets(self, connections: list[dict[str, Any]], layers: list[str] | None = None, width_mm: float = 0.15, clearance_mm: float = 0.15, grid_mm: float = 0.25, via_size_mm: float = 0.3, via_drill_mm: float = 0.15, max_steps: int = router.MAX_STEPS, pours: str = "auto", via_in_pad: bool = False, atomic: bool = False, dry_run: bool = False) -> dict[str, Any]:
        """Autoroute [{'net', 'start', 'end', 'width'?}] over several layers round obstacles. Ends are [x, y] or 'U1.5'.

        pours: auto (cut a foreign pour only if there is no other way), avoid or cut. Connections that work are kept unless
        atomic=True; each failure has its reason, closest_point and blocking_obstacles.
        """
        names = board.all_names(self._board())
        rows = []
        for c in [connections] if isinstance(connections, dict) else connections:
            c = {{"from": "start", "to": "end", "from_pad": "start", "to_pad": "end"}.get(k, k): v for k, v in dict(c).items()}
            bad = [k for k in ("start", "end") if k not in c]
            if bad:
                raise NeutronError(f"Each connection needs {', '.join(bad)}")
            ends = [heal.point(c[k], k) for k in ("start", "end")]
            if not c.get("net"):
                pad = next((e for e in ends if isinstance(e, dict)), None)
                if pad is None:
                    raise NeutronError("Each connection needs a net, or a pad as its start or end")
                c["net"] = self.pad(f"{pad['ref']}.{pad['pad']}")["net"]
            c["net"] = heal.net(names, c["net"], must_exist=False)
            if all(isinstance(e, dict) for e in ends):
                c["pads"] = [self._pad_name(e) for e in ends]
            c["start"], c["end"] = (self._xy(e if isinstance(e, dict) else list(e)) for e in ends)
            rows.append(c)
        path = self._pcb_path()
        with self._shared(path):
            return _ok(router.route_nets(self._cache, connections=rows, layers=self._layer_list(layers), width_mm=width_mm, clearance_mm=clearance_mm, grid_mm=grid_mm, via_size_mm=via_size_mm, via_drill_mm=via_drill_mm, max_steps=int(max_steps), pours=pours, via_in_pad=via_in_pad, atomic=atomic, dry_run=dry_run, pcb=str(path)))

    @prim("edit", "tune skew meander trombone delay ddr rgmii matching length equal")
    def length_match(self, nets: list[str], target_mm: float | None = None, max_skew_mm: float = 0.1, amp: float | dict[str, float] = 0.7, clearance_mm: float = 0.15, side: str | dict[str, str] | None = None, corridor: list[float] | dict[str, list[float]] | None = None, ends: dict[str, list[str]] | None = None, target_ps: float | None = None, max_skew_ps: float | None = None, partial: bool = True, atomic: bool = False, dry_run: bool = False, amplitude_mm: float | None = None) -> dict[str, Any]:
        """Add meanders until routed nets have one length, or one delay with target_ps / max_skew_ps. Each net comes back matched, unchanged or failed with its reason, room and obstacles.

        Hints, for all nets or {net: ...}: side 'N'/'S'/'E'/'W', corridor [x0, y0, x1, y1], amp (bump height, mm; also amplitude_mm). ends={net: ['U1.5', 'J1.A6']} names
        the two pads to measure between. Matched nets are kept when others fail, unless atomic=True.
        """
        path = self._pcb_path()
        amp = amp if amplitude_mm is None else amplitude_mm

        def per_net(v: Any) -> Any:
            return {k if k == "*" else self._net_list(k)[0]: x for k, x in v.items()} if isinstance(v, dict) else v
        with self._shared(path):
            pairs = {n: [self._pad_name(p) for p in v] for n, v in (per_net(ends) or {}).items()}
            return _ok(router.length_match_group(self._cache, nets=self._net_list(nets), target_mm=target_mm, max_skew_mm=max_skew_mm, amp=per_net(amp), clearance_mm=clearance_mm, side=per_net(side), corridor=per_net(corridor), ends=pairs, target_ps=target_ps, max_skew_ps=max_skew_ps, partial=partial, atomic=atomic, dry_run=dry_run, pcb=str(path)))

    @prim("edit", "theme colour black enig title banner look")
    def style(self, theme: str = "matte_black_enig", title: str | None = None, rev: str = "A", banner_layer: str = "B.SilkS") -> dict[str, Any]:
        """Set mask, silkscreen and finish by theme, with an optional title banner."""
        return _ok(signoff.pcb_style(self._cache, theme=theme, title=title, rev=rev, banner_layer=banner_layer))

    # ------------------------------------------------------------------ Calculators

    @prim("calc", "trace width 50 ohm 100 ohm microstrip stripline differential stackup")
    def impedance(self, mode: str = "microstrip_se", target_ohm: float | None = None, width_mm: float | None = None, gap_mm: float | None = None, preset: str | None = None, h_mm: float | None = None, h2_mm: float | None = None, er: float = 4.05, t_mm: float = 0.035, mask_mm: float = 0.015, mask_er: float = 3.5) -> dict[str, Any]:
        """Impedance of a trace, or the width for target_ohm. mode: microstrip_se, microstrip_diff, stripline_se, stripline_diff. Give a stackup preset or h_mm."""
        modes = ("microstrip_se", "microstrip_diff", "stripline_se", "stripline_diff")
        if mode not in modes:
            raise unknown("mode", mode, modes)
        if preset:
            spec = pcb.STACKUP_PRESETS.get(preset)
            if spec is None:
                raise unknown("preset", preset, pcb.STACKUP_PRESETS)
            diel = [x for x in spec["layers"] if x["type"] in ("prepreg", "core")]
            if mode.startswith("microstrip"):
                h_mm, er, t_mm = h_mm or diel[0]["thickness"], diel[0]["epsilon_r"], spec["layers"][0]["thickness"]
            elif len(diel) >= 3:
                h_mm, h2_mm, er, t_mm = h_mm or diel[1]["thickness"], h2_mm or diel[2]["thickness"], diel[2]["epsilon_r"], 0.0152
        if not h_mm:
            raise NeutronError(f"Give preset ({', '.join(pcb.STACKUP_PRESETS)}) or h_mm")
        if mode.endswith("diff") and not gap_mm:
            raise NeutronError("A differential mode needs gap_mm")
        rest = dict(er=er, t_mm=t_mm, gap_mm=gap_mm, h2_mm=h2_mm, mask_mm=mask_mm, mask_er=mask_er)
        if target_ohm:
            return _ok(pcb.solve_impedance_width(mode, float(target_ohm), float(h_mm), **rest))
        if not width_mm:
            raise NeutronError("Give width_mm, or target_ohm to solve for the width")
        return _ok(pcb.calc_impedance(mode, float(width_mm), float(h_mm), **rest))

    @prim("calc", "coplanar waveguide 50 ohm antenna rf gnss gps sma")
    def cpwg(self, target_ohm: float = 50.0, gap_mm: float = 0.2, h_mm: float = 0.0994, er: float = 4.05, t_mm: float = 0.035, freq_ghz: float = 1.57542) -> dict[str, Any]:
        """Width of a coplanar waveguide with ground, and the via spacing for a frequency."""
        return _ok(rf.calc_cpwg(er=er, h_mm=h_mm, target_ohm=target_ohm, gap_mm=gap_mm, t_mm=t_mm, freq_ghz=freq_ghz))

    @prim("calc", "voltage drop resistance current power loss copper weight thermal ir")
    def dc_drop(self, net: str, current_a: float, copper_oz: float = 1.0, temp_c: float = 75.0) -> dict[str, Any]:
        """Estimated resistance, voltage drop and loss of a routed net at a current. Pours are not counted."""
        return _ok(signoff.dc_drop(self._cache, net=self._net_list(net)[0], current_a=float(current_a), copper_oz=copper_oz, temp_c=temp_c))

    # ------------------------------------------------------------------ RF

    @prim("rf", "ground vias shield coplanar stitching")
    def cpwg_fence(self, net: str, pitch_mm: float = 1.5, offset_mm: float = 0.75, via_size_mm: float = 0.4, via_drill_mm: float = 0.2, gnd_net: str = "GND", clearance_mm: float = 0.25, dry_run: bool = False) -> dict[str, Any]:
        """Ground vias along both sides of a routed RF net."""
        return _ok(rf.add_cpwg_via_fence(self._cache, net=self._net_list(net)[0], pitch_mm=pitch_mm, offset_mm=offset_mm, via_size_mm=via_size_mm, via_drill_mm=via_drill_mm, gnd_net=gnd_net, clearance_mm=clearance_mm, dry_run=dry_run))

    @prim("rf", "connector sma pad capacitance keepout")
    def launch_void(self, ref: str, pad: str = "1", margin_mm: float = 0.25, layers: list[str] | None = None, dry_run: bool = False) -> dict[str, Any]:
        """Cut the plane under a connector's launch pad."""
        r = heal.ref(self._board(), ref)
        return _ok(rf.add_sma_launch_void(self._cache, sma_ref=r, pad_num=str(pad), margin_mm=margin_mm, void_layers=self._layer_list(layers), dry_run=dry_run))

    # ------------------------------------------------------------------ Audits (files only)

    @prim("audit", "separation aggressor noise emi rf")
    def rf_isolation(self, rf_nets: list[str], aggressor_nets: list[str], min_sep_mm: float = 5.0) -> dict[str, Any]:
        """Distance between RF nets and noisy ones."""
        return rf.rf_isolation_audit(self._cache, rf_nets=self._net_list(rf_nets), aggressor_nets=self._net_list(aggressor_nets), min_sep_mm=min_sep_mm)

    @prim("audit", "islands necks plane gate decoupling high voltage clearance tvs")
    def power_audit(self, neck_mm: float = 0.4, gate_limit_mm: float = 15.0, decoupling_mm: float = 3.0, hv_clearance_mm: float = 1.0, tvs_distance_mm: float = 10.0) -> dict[str, Any]:
        """Split planes, thin necks, long gate runs, far decoupling and high-voltage spacing."""
        return audits.pcb_power_audit(self._cache, neck_mm=neck_mm, gate_limit_mm=gate_limit_mm, decoupling_mm=decoupling_mm, hv_clearance_mm=hv_clearance_mm, tvs_distance_mm=tvs_distance_mm)

    @prim("audit", "signal integrity return path plane crossing moat high speed")
    def si_audit(self, nets: list[str] | None = None) -> dict[str, Any]:
        """High-speed nets that cross plane gaps, keepouts or isolation barriers."""
        return audits.pcb_si_audit(self._cache, high_speed_nets=self._net_list(nets) if nets else None)

    @prim("audit", "bends stubs miters angles vias style quality craftsmanship")
    def craftsmanship(self) -> dict[str, Any]:
        """Sharp bends, stubs, stubby corners, loose bundles and far decoupling capacitors."""
        return cli_tools.check_craftsmanship(self._cache)

    @prim("audit", "score beauty routing lint angle")
    def aesthetics(self) -> dict[str, Any]:
        """Score the routing from 0 to 100."""
        return signoff.pcb_aesthetics_lint(self._cache)

    @prim("audit", "hygiene mpn lcsc overlap schematic lint")
    def sch_lint(self, sheet: str | None = None) -> dict[str, Any]:
        """Missing part numbers, overlapping symbols and simple electrical mistakes in the schematic."""
        return signoff.sch_lint(self._cache, schematic=sheet and str(self._sheet(sheet)))

    # ------------------------------------------------------------------ Checks with kicad-cli

    @prim("check", "electrical rules schematic errors")
    def erc(self, sheet: str | None = None, severity: str | None = None, limit: int = 30) -> dict[str, Any]:
        """Run KiCad's electrical rules check. Takes a few seconds."""
        return _ok(cli_tools.run_erc(self._cache, sheet=sheet and str(self._sheet(sheet)), severity=severity, limit=limit))

    @prim("check", "design rules board errors clearance unconnected zones fill")
    def drc(self, refill_zones: bool = True, save_board: bool = False, parity: bool = False, severity: str | None = None, limit: int = 30) -> dict[str, Any]:
        """Run KiCad's design rules check. save_board=True keeps the refilled zones. Takes a few seconds."""
        path = self._pcb_path()
        rest = dict(schematic_parity=parity, severity=severity, limit=limit)
        with self._shared(path):
            if save_board and refill_zones and kicli.cli_major() == 9 and zones.pours(self._board()):
                # KiCad 9's command line checks fills but cannot make them.
                how = self.fill_zones()["method"]
                return {**_ok(cli_tools.run_drc(self._cache, refill_zones=False, **rest)), "zones_refilled": True, "filled_by": how}
            if save_board and refill_zones and kicli.cli_major() != 9:
                with self._cache.transaction("drc: refill zones"), safety.outside_write(path):
                    return _ok(cli_tools.run_drc(self._cache, refill_zones=refill_zones, save_board=True, **rest))
            return _ok(cli_tools.run_drc(self._cache, refill_zones=refill_zones, **rest))

    @prim("check", "schematic board match difference netlist")
    def parity(self) -> dict[str, Any]:
        """Compare the schematic's parts and nets with the board's."""
        return cli_tools.check_parity(self._cache)

    @prim("check", "verify validate review all audit")
    def check(self, kinds: str | list[str] = "craftsmanship") -> dict[str, Any]:
        """Run several checks: craftsmanship, layout, power, si, datasheets, sch_lint, erc, drc, parity. The last three start kicad-cli."""
        table: dict[str, Callable[[], dict[str, Any]]] = {
            "craftsmanship": self.craftsmanship, "layout": lambda: cli_tools.check_layout_rules(self._cache), "power": self.power_audit,
            "si": self.si_audit, "datasheets": self.datasheet_audit, "sch_lint": self.sch_lint, "erc": self.erc, "drc": self.drc, "parity": self.parity,
        }
        want = [str(k).lower() for k in heal.as_list(kinds)]
        for k in want:
            if k not in table:
                raise unknown("check", k, table)
        if len(want) == 1:
            return table[want[0]]()
        return {k: table[k]() for k in want}

    # ------------------------------------------------------------------ Pictures

    @prim("render", "image png picture look view 3d preview screenshot")
    def render(self, output: str | None = None, target: str = "pcb", layers: list[str] | None = None, region: list[float] | None = None, side: str = "top", page: int = 1, dpi: int = 150, show: bool = True) -> dict[str, Any]:
        """Draw the board ('pcb', layers and region [x0, y0, x1, y1] optional), its '3d' view or a 'schematic' page. The picture comes back unless show=False."""
        kinds = {"pcb": "2d", "pcb_2d": "2d", "2d": "2d", "3d": "3d", "pcb_3d": "3d", "schematic": "sch", "sch": "sch"}
        if target not in kinds:
            raise unknown("target", target, ("pcb", "3d", "schematic"))
        if region is not None and (len(region) != 4 or region[0] >= region[2] or region[1] >= region[3]):
            raise NeutronError("region is [x0, y0, x1, y1] in mm with x0 < x1 and y0 < y1")
        side = {"f": "top", "front": "top", "b": "bottom", "back": "bottom"}.get(side.lower(), side.lower())
        if side not in ("top", "bottom"):
            raise unknown("side", side, ("top", "bottom"))
        kind = kinds[target]
        out = output or f"{safety.DATA_DIR}/renders/{kind}-{side}.png"
        if not output:
            safety._private_dir(self._cache.project_dir())
        if not out.lower().endswith(".png"):
            raise NeutronError("output must end in .png")
        if kind == "sch":
            res = cli_tools.render_schematic(self._cache, out, page=page, region=region, dpi=dpi)
        else:
            lays = self._layer_list(layers)
            if kind == "2d" and lays is None and side == "bottom":
                lays = ["B.Cu", "B.SilkS", "B.Mask", "Edge.Cuts"]
            res = cli_tools.render_pcb(self._cache, out, layers=lays, region=region, dpi=dpi, mode=kind, side=side)
        res = _ok(res)
        path = Path(res["path"])
        if show and len(self._images) < MAX_IMAGES:
            self._images.append(_image(path))
        res["path"] = self._cache.show(path)
        return res

    # ------------------------------------------------------------------ Manufacturing

    @prim("fab", "gerber drill zip jlcpcb manufacture")
    def gerbers(self, out_dir: str = "fab", make_zip: bool = True, extra_layers: list[str] | None = None) -> dict[str, Any]:
        """Export Gerbers and drill files, zipped."""
        return self._show_paths(_ok(cli_tools.export_gerbers_and_drill(self._cache, out_dir=out_dir, make_zip=make_zip, extra_layers=self._layer_list(extra_layers))))

    @prim("fab", "gerber bom cpl pick place jlcpcb assembly package release")
    def fab(self, out_dir: str = "fab") -> dict[str, Any]:
        """Gerbers, drill, JLCPCB BOM and placement files in one folder. The recipe fab_release adds checks, a PDF and renders."""
        g = self.gerbers(out_dir)
        b = _ok(cli_tools.export_bom_jlc(self._cache, output_path=f"{out_dir}/bom-jlcpcb.csv"))
        c = _ok(cli_tools.export_cpl_jlc(self._cache, output_path=f"{out_dir}/cpl-jlcpcb.csv"))
        return {"gerbers": g.get("zip"), "files": g.get("file_count"), "bom": self._show_paths(b), "cpl": self._show_paths(c)}

    def _show_paths(self, res: dict[str, Any]) -> dict[str, Any]:
        return {k: self._cache.show(Path(v)) if k in ("path", "zip", "dir", "ledger", "report") and v else v for k, v in res.items()}

    # ------------------------------------------------------------------ Libraries

    @prim("library", "find part symbol lib_id")
    def search_symbols(self, query: str, library: str | None = None, offset: int = 0, limit: int = 20) -> dict[str, Any]:
        """Find schematic symbols in the project's and KiCad's libraries."""
        return libraries.search_symbols(query, project_dir=self._dir(), library=library, limit=limit, offset=offset)

    @prim("library", "find package footprint fp_id")
    def search_footprints(self, query: str, library: str | None = None, offset: int = 0, limit: int = 20) -> dict[str, Any]:
        """Find footprints in the project's and KiCad's libraries."""
        return libraries.search_footprints(query, project_dir=self._dir(), library=library, limit=limit, offset=offset)

    @prim("library", "pins pinout pads details")
    def inspect(self, lib_id: str) -> dict[str, Any]:
        """The pins of a symbol or the pads of a footprint, 'Lib:Name'."""
        errors = []
        for fn in (libraries.inspect_symbol, libraries.inspect_footprint):
            try:
                return _ok(fn(lib_id, project_dir=self._dir()))
            except NeutronError as e:
                errors.append(e)
        # The library's name says which of the two was meant.
        raise errors[1] if "footprint library" not in str(errors[1]) else errors[0]

    @prim("library", "new part symbol pins custom")
    def create_symbol(self, name: str, pins: list[dict[str, Any]], library: str = "custom", ref_prefix: str = "U", value: str | None = None, footprint: str = "", datasheet: str = "", description: str = "", box_width: float | None = None) -> dict[str, Any]:
        """Make a symbol in a project library. A pin is {'num', 'name', 'type'?, 'side'? L/R/T/B, 'group'?}."""
        with self._cache.transaction(f"symbol {name}"):
            return self._show_paths(_ok(libraries.create_symbol(self._cache.project_dir(), library, name, ref_prefix, pins, value=value, footprint=footprint, datasheet=datasheet, description=description, box_width=box_width)))

    @prim("library", "new package footprint pads land pattern custom")
    def create_footprint(self, name: str, pads: list[dict[str, Any]], library: str = "custom", body: list[float] | None = None, courtyard_margin: float = 0.25, silk_lines: list[list[float]] | None = None, descr: str = "", smd: bool = True) -> dict[str, Any]:
        """Make a footprint in a project library. A pad is {'num', 'x', 'y', 'w', 'h', 'type'?, 'shape'?, 'drill'?, 'rot'?}."""
        with self._cache.transaction(f"footprint {name}"):
            return self._show_paths(_ok(libraries.create_footprint(self._cache.project_dir(), library, name, pads, body=body, courtyard_margin=courtyard_margin, silk_lines=silk_lines, descr=descr, smd=smd)))

    @prim("library", "import kicad_mod copy footprint file")
    def copy_footprint(self, source: str, library: str = "custom", name: str | None = None) -> dict[str, Any]:
        """Copy a .kicad_mod file of the project folder into a project library."""
        d = self._cache.project_dir()
        with self._cache.transaction("copy footprint"):
            return self._show_paths(_ok(libraries.copy_footprint(d, str(self._cache.path(source, d)), library, name=name)))

    def _dir(self) -> Path | None:
        try:
            return self._cache.project_dir()
        except NeutronError:
            return None

    # ------------------------------------------------------------------ Datasheet ledger

    @prim("datasheet", "verify pinout land pattern record page")
    def datasheet_record(self, part_key: str, mpn: str, symbol_id: str = "", footprint_id: str = "", lcsc: str = "", datasheet_url: str = "", document_number: str = "", pinout_pages: str = "", land_pattern_pages: str = "", pin_count: int | None = None, status: str = "verified", notes: str = "") -> dict[str, Any]:
        """Note that a part's pinout and land pattern were checked against its datasheet, with the pages."""
        with self._cache.transaction(f"datasheet {part_key}"):
            verify.record_verification(self._cache.project_dir(), part_key, mpn, datasheet_url=datasheet_url, document_number=document_number, pinout_pages=pinout_pages, land_pattern_pages=land_pattern_pages, pin_count=pin_count, status=status, notes=notes, symbol_id=symbol_id, footprint_id=footprint_id, lcsc=lcsc)
        return {"part": part_key, "status": status}

    @prim("datasheet", "ledger list verified parts")
    def datasheets(self, status: str | None = None, filter: str | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
        """The parts recorded as checked against a datasheet."""
        return verify.list_verifications(self._cache.project_dir(), status=status, filter_str=filter, offset=offset, limit=limit)

    @prim("datasheet", "unverified parts audit pinout")
    def datasheet_audit(self) -> dict[str, Any]:
        """Schematic parts whose pinout or land pattern nobody has checked yet."""
        rows = schematic.list_schematic_symbols(self._cache, limit=200)
        items = rows["items"]
        while rows.get("next_offset"):
            rows = schematic.list_schematic_symbols(self._cache, offset=rows["next_offset"], limit=200)
            items += rows["items"]
        return verify.audit_against_symbols(self._cache.project_dir(), items)

    # ------------------------------------------------------------------ KiCad's window (optional)

    @prim("live", "ipc open editor kipy running kicad")
    def live(self, action: str = "status") -> dict[str, Any]:
        """The board open in KiCad through its API: 'status', 'pull' (counts) or 'save'. Needs the kicad-python package."""
        table = {"status": ipc.ipc_status, "pull": ipc.ipc_pull_live, "save": lambda: ipc.ipc_push_live(save=True)}
        if action not in table:
            raise unknown("action", action, table)
        return _ok(table[action]())

    # ------------------------------------------------------------------ Recipes

    @prim("recipe", "run call execute reuse")
    def run_recipe(self, name: str, /, dry_run: bool = False, **params: Any) -> Any:
        """Run a recipe with checked parameters, all or nothing. dry_run=True works on a copy and returns what would change."""
        if dry_run:
            return self._preview(lambda nt: nt.run_recipe(name, **params))
        rec = self._lib.get(name)
        if rec.name in self._running or len(self._running) >= recipes.MAX_DEPTH:
            raise NeutronError(f"Recipe {rec.name} calls itself: {' > '.join([*self._running, rec.name])}")
        args = recipes.bind(rec, params, self)
        self._running.append(rec.name)
        try:
            with self._cache.transaction(f"recipe {rec.name}"):
                return recipes.execute(rec, args, self, namespace)
        finally:
            self._running.pop()

    @prim("recipe", "many repeat list loop atomic")
    def run_recipe_batch(self, name: str, items: list[dict[str, Any]], dry_run: bool = False) -> Any:
        """Run a recipe once per parameter dict. If one fails, none of them is kept."""
        rows = list(items)
        if not rows or not all(isinstance(r, dict) for r in rows):
            raise NeutronError("items is a list of parameter dicts")
        if dry_run:
            return self._preview(lambda nt: nt.run_recipe_batch(name, rows))
        rec, out = self._lib.get(name), []
        with self._cache.transaction(f"recipe {rec.name} x{len(rows)}"):
            for i, params in enumerate(rows):
                try:
                    out.append(self.run_recipe(rec.name, **params))
                except TypeError as e:
                    raise NeutronError(f"items[{i}] of {len(rows)}: {e}") from None
                except NeutronError as e:
                    raise NeutronError(f"items[{i}] of {len(rows)}: {str(e).rstrip('.')}. Nothing was kept.", **e.data) from None
        return out

    @prim("recipe", "save write author keep reuse new")
    def save_recipe(self, name: str, code: Any, params: dict[str, Any] | None = None, summary: str = "", tags: list[str] | None = None, scope: str = "project") -> dict[str, Any]:
        """Make a function a call of its own, nt.<name>(...), for every later thread. code: a function (nt, ...), saved with the helpers, imports and plain values it uses; or source text; or a script that uses the params as variables and sets `result`. scope 'project' or 'session'."""
        entry, taken = None, []
        if callable(code):
            entry = code.__name__
            code, taken = self._bundle(code)
        with self._cache.transaction(f"save recipe {name}"):
            rec, replaced = self._lib.save(name, str(code), params, summary, tags, scope, entry if taken else None)
        return {"recipe": rec.name, "scope": rec.scope, "call": rec.call_line(), **({"includes": taken} if taken else {}), **({"replaced": True} if replaced else {})}

    @prim("recipe", "available list library")
    def list_recipes(self, filter: str | None = None) -> list[str]:
        """One line per recipe: signature, scope and summary."""
        rows = [f"{r.signature()} [{r.scope}] {r.summary}" for _, r in sorted(self._lib.all().items())]
        rows += [f"{n} [unreadable] {why}" for n, why in self._lib.project()[1].items()]
        return [r for r in rows if not filter or filter.lower() in r.lower()]

    @prim("recipe", "parameters schema details source")
    def describe_recipe(self, name: str, source: bool = False) -> dict[str, Any]:
        """A recipe's parameters with types and defaults, and its source with source=True."""
        rec = self._lib.get(name)
        out = rec.describe()
        if source:
            out["source"] = rec.source if rec.source is not None else inspect.getsource(rec.fn) if rec.fn else ""
        return out

    @prim("recipe", "remove delete")
    def delete_recipe(self, name: str) -> dict[str, Any]:
        """Delete a recipe of this session or project."""
        with self._cache.transaction(f"delete recipe {name}"):
            return {"deleted": name, "scope": self._lib.delete(name)}

    def recipe(self, *args: Any, **meta: Any) -> Any:
        """`@recipe(summary=..., params={...}, tags=[...], scope='session')` on a function makes it a recipe."""
        def add(fn: Callable[..., Any]) -> Callable[..., Any]:
            m = dict(meta)
            name = m.pop("name", None) or (args[0] if args and isinstance(args[0], str) else fn.__name__)
            bad = m.keys() - {"summary", "params", "tags", "scope"}
            if bad:
                raise unknown("recipe option", sorted(bad)[0], ("name", "summary", "params", "tags", "scope"))
            self.save_recipe(name, fn, params=m.get("params"), summary=m.get("summary", ""), tags=m.get("tags"), scope=m.get("scope", "session"))
            return fn
        return add(args[0]) if len(args) == 1 and callable(args[0]) else add

    def _source_of(self, fn: Callable[..., Any]) -> str:
        """A function's own text, without its decorators: from this script, an earlier one of the session, or its file."""
        import ast as pyast
        import textwrap
        code = getattr(fn, "__code__", None)
        if code is None or code.co_name == "<lambda>":
            raise NeutronError("Give a function defined with def, or its source as text")
        text = self._sources.get(code.co_filename)
        if text is None:
            try:
                with open(code.co_filename, encoding="utf-8") as f:
                    text = f.read()
            except OSError:
                raise NeutronError(f"The text of {code.co_name}() is not at hand any more. Give its source.") from None
        for n in pyast.walk(pyast.parse(text)):
            if isinstance(n, pyast.FunctionDef) and n.name == code.co_name:
                first = min([d.lineno for d in n.decorator_list] + [n.lineno])
                if code.co_firstlineno in (first, n.lineno):
                    lines = text.splitlines()[n.lineno - 1 : n.end_lineno]
                    return textwrap.dedent("\n".join(lines))
        raise NeutronError("Give a function defined with def, or its source as text")

    def _bundle(self, fn: Callable[..., Any]) -> tuple[str, list[str]]:
        """A function's text with what it uses from the session before it: helpers, imports and plain values. And their names."""
        import types
        source = self._source_of(fn)
        parts: list[str] = []
        seen, taken = {fn.__name__}, []

        def add(text: str, names: dict[str, Any]) -> None:
            for name in recipes.undeclared(text, set()):
                if name in seen or name not in names:
                    continue
                seen.add(name)
                v = names[name]
                if isinstance(v, types.ModuleType):
                    line = f"import {v.__name__} as {name}"
                elif isinstance(v, types.FunctionType) and (v.__code__.co_filename in self._sources or v.__globals__ is names):
                    line = self._source_of(v)
                    add(line, v.__globals__)
                    if v.__name__ != name:
                        line += f"\n{name} = {v.__name__}"
                elif callable(v) and getattr(v, "__module__", None) not in (None, "neutron_script", "__main__") and "." not in getattr(v, "__qualname__", "."):
                    line = f"from {v.__module__} import {v.__qualname__} as {name}"
                elif recipes.is_plain(v):
                    line = f"{name} = {v!r}"
                else:
                    continue  # saving names it as not defined
                parts.append(line)
                taken.append(name)
        add(source, fn.__globals__)
        return "\n\n".join([*parts, source]), taken

    def _preview(self, fn: Callable[["Neutron"], Any]) -> dict[str, Any]:
        """Run on a throw-away copy of the project and report the difference."""
        with preview(self) as (copy, changes):
            value = fn(copy)
            self._note(copy._notes)
            self._images += copy._images
            out: dict[str, Any] = {"dry_run": True, "would_change": changes()}
        if value is not None:
            out["result"] = value
        return out

    # ------------------------------------------------------------------ Help

    @prim("help", "signature explain usage docs")
    def help(self, name: str | None = None) -> str:
        """Explain one call, operation or recipe, or list all calls. 'guide' is how to work with all of them."""
        if name is None:
            groups: dict[str, list[str]] = {}
            for n, (g, _) in PRIMS.items():
                groups.setdefault(g, []).append(n)
            return "\n".join([*(f"{g}: {', '.join(v)}" for g, v in groups.items()), f"board operations: {', '.join(PCB_OPS)}", f"schematic operations: {', '.join(SCH_OPS)}"])
        from . import planner
        n = str(name).removeprefix("nt.").split("(", 1)[0]
        if n == "guide":
            return planner.guide()
        eg = f"\ne.g. {planner.EXAMPLES[n]}" if n in planner.EXAMPLES else ""
        if n in PRIMS:
            return f"nt.{n}{signature(n)}\n{inspect.getdoc(getattr(Neutron, n))}{eg}"
        spec = PCB_OPS.get(n) or SCH_OPS.get(n)
        if spec:
            edit = "pcb_edit" if n in PCB_OPS else "sch_edit"
            return f"nt.{spec.sig}\n{spec.desc}\nIn a batch: nt.{edit}([{{'op': '{n}', ...}}, ...]){eg}"
        if n in self._lib.all():
            return shape.compact_json(self._lib.get(n).describe())
        raise unknown("name", n, [*PRIMS, *PCB_OPS, *SCH_OPS, *self._lib.all()])

    @prim("help", "search find discover")
    def plan(self, query: str = "", limit: int = 8) -> str:
        """Find the calls and recipes for a task."""
        from .planner import plan
        return plan(self._lib, query, limit)


def signature(name: str) -> str:
    """`(net, current_a, copper_oz=1.0)`, without annotations or self."""
    parts = []
    for p in list(inspect.signature(getattr(Neutron, name)).parameters.values())[1:]:
        if p.kind is p.VAR_KEYWORD:
            parts.append(f"**{p.name}")
        else:
            parts.append(p.name if p.default is p.empty else f"{p.name}={p.default!r}")
    return f"({', '.join(parts)})"


def _op_method(spec: Op, edit: str) -> Callable[..., Any]:
    def call(self: Neutron, *args: Any, **kw: Any) -> Any:
        return getattr(self, edit)([_op_dict(spec, args, kw)])
    call.__name__ = spec.name
    call.__doc__ = spec.desc
    return call


for _spec in PCB_OPS.values():
    setattr(Neutron, _spec.name, _op_method(_spec, "pcb_edit"))
for _spec in SCH_OPS.values():
    setattr(Neutron, _spec.name, _op_method(_spec, "sch_edit"))


def namespace(nt: Neutron) -> dict[str, Any]:
    """What a script and a recipe find already imported."""
    import json

    import neutron
    return {"__name__": "neutron_script", "nt": nt, "neutron": neutron, "recipe": nt.recipe, "math": math, "json": json, "sexpr": sexpr, "NeutronError": NeutronError}


@contextlib.contextmanager
def preview(nt: Neutron) -> Iterator[tuple[Neutron, Callable[[], dict[str, Any]]]]:
    """A second Neutron on a temporary copy of the project's design files, and a function that says what it changed."""
    import shutil
    import tempfile
    src = nt._cache.project_dir()
    held, safety._OPEN[:] = safety._OPEN[:], []
    try:
        with tempfile.TemporaryDirectory(prefix="neutron-preview-") as td:
            root = Path(td).resolve() / src.name
            files = safety.design_files(src)
            for p in files:
                to = root / p.relative_to(src)
                to.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(p, to)
            cache = safety.ProjectCache(root)
            active = nt._cache.active_project
            cache.active_project = root / active.relative_to(src) if active and active != src else root
            cache.focus = {k: root / v.relative_to(src) for k, v in nt._cache.focus.items() if v.is_relative_to(src)}
            for p in files:  # the copies have the same content, so what is parsed already stays parsed
                doc = nt._cache._docs.get(p)
                if doc:
                    q = root / p.relative_to(src)
                    st = q.stat()
                    cache._docs[q] = safety.CachedDoc(q, safety.FileStamp(st.st_mtime_ns, st.st_size, doc.stamp.sha256), doc.ast)
            lib = recipes.Library(cache)
            lib.session = dict(nt._lib.session)
            other = Neutron(cache, lib, nt._sources)
            other._running = list(nt._running)
            with cache.transaction("preview") as txn:
                yield other, lambda: changes(txn)
    finally:
        safety._OPEN[:] = held


def _checked(ast: list[Any], head: str) -> list[Any]:
    if not isinstance(ast, list) or not ast or ast[0] != head:
        raise NeutronError(f"The edited document must still start with {head}")
    return ast


def _file_diff(path: Path, old: bytes | None, new: bytes | None, old_ast: list[Any] | None = None, new_ast: list[Any] | None = None, filled: list[Any] | None = None) -> Any:
    """One changed file: item counts for boards and schematics, a word for the others."""
    if new is None:
        return "removed"
    if path.suffix not in (".kicad_pcb", ".kicad_sch"):
        return "created" if old is None else "changed"

    def tree(data: bytes | None) -> list[Any] | None:
        if data is None:
            return None
        t = sexpr.parse(data.decode("utf-8"))
        return board.named_board(t) if t and t[0] == "kicad_pcb" else t
    try:
        d = diff.documents(old_ast if old_ast is not None else tree(old), new_ast if new_ast is not None else tree(new), filled)
    except (ValueError, IndexError):
        return "changed"
    if old is None:
        return {"created": True, **{k: v for k, v in d.items() if k != "settings"}}
    return d or "rewritten, same content"


def changes(txn: safety.Transaction) -> dict[str, Any]:
    """What a transaction has changed so far, per file."""
    out: dict[str, Any] = {}
    for p, old in sorted(txn.changed().items()):
        doc = txn.cache.peek(p)
        new = safety._current(p)
        fresh = doc if doc is not None and new is not None and txn.cache._docs[p].stamp.sha256 == safety._sha(new) else None
        rel = p.name if not any(p.is_relative_to(d) for d in txn.dirs) else p.relative_to(next(d for d in txn.dirs if p.is_relative_to(d))).as_posix()
        out[rel] = _file_diff(p, old, new, txn.docs.get(p), fresh, txn.filled.get(p))
    return out


def _image(path: Path) -> dict[str, Any]:
    """A PNG as an MCP image block, made smaller when it is large."""
    raw = path.read_bytes()
    if len(raw) > MAX_IMAGE_BYTES:
        from PIL import Image
        with Image.open(path) as im:
            scale = math.sqrt(MAX_IMAGE_BYTES / len(raw)) * 0.85
            buf = io.BytesIO()
            im.convert("RGB").resize((max(400, int(im.width * scale)), max(300, int(im.height * scale))), Image.Resampling.LANCZOS).save(buf, format="PNG", optimize=True)
            raw = buf.getvalue()
    return {"type": "image", "data": base64.b64encode(raw).decode("ascii"), "mimeType": "image/png"}
