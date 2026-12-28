#!/usr/bin/env python3
"""kicad_edit's import_netlist takes a schematic only when every sheet of it is there.

  BACKPLANE_KICAD_BLOOD=<runtime> netlist_import_e2e.py ROOT.kicad_sch ...

Takes one sheet away at each level under the root (KiCad's demo vme-wren has three) and puts it back. Each project needs its board
beside the root schematic. Projects are copied, never written."""
import os, re, shutil, sys, tempfile
from pathlib import Path

from blood_edit_e2e import Hub, check, failed, remove_scratch, uses

KEPT = (".kicad_pro", ".kicad_pcb", ".kicad_sch", ".kicad_sym", ".kicad_mod", ".kicad_dru", "lib-table")


def imported(hub, i, pcb, **options):
    """(why it was refused or "", the op's answer)"""
    got = hub.edit(i, pcb, {"import_netlist": options or True})
    row = (got.get("results") or [{}])[0]
    return str(got.get("error") or row.get("error") or ""), row


def footprints(pcb):
    return len(re.findall(r"^\t\(footprint ", pcb.read_text(encoding="utf-8"), re.M))


def project(hub, i, sch):
    name, pcb = sch.stem, sch.with_suffix(".kicad_pcb")
    levels = {}   # {how many levels under the root: a sheet file first used there}
    for f, paths in uses(sch).items():
        levels.setdefault(min(p.count("/") for p in paths) - 1, f)
    before, parts = pcb.read_bytes(), footprints(pcb)

    why, row = imported(hub, i, pcb, dry_run=True)
    check(f"{name}: a whole schematic is accepted (dry run)", not why and row.get("dry_run") is True, why or str(row)[:300])

    for level, f in sorted(levels.items())[1:]:
        away = f.with_name(f.name + ".away")
        f.rename(away)
        for options in ({"dry_run": True}, {}):
            why, row = imported(hub, i, pcb, **options)
            check(f"{name}: {f.name}, {level} level(s) down, is missing: import refused{' (dry run)' if options else ''}", f.name in why and "is missing" in why, why or str(row)[:300])
        check(f"{name}: and the board is unchanged", pcb.read_bytes() == before)
        away.rename(f)

    why, row = imported(hub, i, pcb)
    check(f"{name}: with its sheets back the schematic is imported", not why and bool(row.get("imported")), why or str(row)[:300])
    check(f"{name}: and the board keeps its parts", footprints(pcb) >= parts, f"{parts} before, {footprints(pcb)} after")


def main():
    schematics = [Path(a).resolve() for a in sys.argv[1:]]
    if not schematics:
        sys.exit("name the root schematics: netlist_import_e2e.py ROOT.kicad_sch ...")
    if not os.environ.get("BACKPLANE_KICAD_BLOOD"):
        sys.exit("set BACKPLANE_KICAD_BLOOD to a Blood runtime")
    out = Path(tempfile.mkdtemp(prefix="nimport-", dir=os.environ.get("BP_TMP")))
    dirs = []
    for s in schematics:
        d = out / "projects" / s.stem

        def ignore(folder, names):
            return [n for n in names if n.startswith(".") or n.endswith("-backups") or n == "build" or (Path(folder) / n).is_symlink()
                    or (not (Path(folder) / n).is_dir() and not n.endswith(KEPT))]
        shutil.copytree(s.parent, d, ignore=ignore)
        dirs.append(d)
    hub = Hub(out, dirs)
    try:
        for i, (s, d) in enumerate(zip(schematics, dirs)):
            project(hub, i, d / s.name)
    finally:
        hub.stop()
    if failed:
        sys.exit(f"{len(failed)} failed; the copies and hub.log are in {out}")
    remove_scratch(out)
    print("all passed")


if __name__ == "__main__":
    main()
