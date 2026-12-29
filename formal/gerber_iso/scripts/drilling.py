"""Check the same four KiCad drill tools in combined and separate Excellon exports."""
import argparse
import json
import subprocess
from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory

# Each diameter has both a plated and a non-plated tool. Only the last hole moves.
BOARD = """(kicad_pcb (version 20241229) (generator "pcbnew")
  (general (thickness 1.6))
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen")
          (25 "Edge.Cuts" user) (35 "F.Fab" user))
  (net 0 "") (net 1 "SIGNAL")
  (gr_rect (start 45 45) (end 55 65) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts"))
  (footprint "Test:Link" (layer "F.Cu") (at 50 52) {body})
  (segment (start 47 52) (end 53 52) (width 0.2) (layer "F.Cu") (net 1))
  (segment (start 48 58) (end 51 58) (width 0.2) (layer "B.Cu") (net 1))
  (segment (start 48 58) (end 47 52) (width 0.2) (layer "F.Cu") (net 1)))
"""
BODY = """(property "Reference" "J1" (at 0 -3) (layer "F.SilkS"))
    (property "Value" "Link" (at 0 11) (layer "F.Fab"))
    (attr through_hole exclude_from_pos_files exclude_from_bom)
    (pad "1" smd circle (at -3 0) (size 0.6 0.6) (layers "F.Cu") {net})
    (pad "2" smd circle (at 3 0) (size 0.6 0.6) (layers "F.Cu") {net})
    (pad "3" thru_hole circle (at -2 6) (size 1.8 1.8) (drill 1) (layers "*.Cu" "*.Mask") {net})
    (pad "4" thru_hole circle (at 1 6) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask") {net})
    (pad "" np_thru_hole circle (at 3 9) (size 0.8 0.8) (drill 0.8) (layers "*.Cu" "*.Mask"))
    (pad "" np_thru_hole {tool} (layers "*.Cu" "*.Mask"))"""


def check(folder, y, expected, checker, slot=False):
    folder.mkdir()
    (folder / "Test.pretty").mkdir()
    (folder / "fp-lib-table").write_text(
        '(fp_lib_table (version 7) (lib (name "Test")(type "KiCad")'
        '(uri "${KIPRJMOD}/Test.pretty")(options "")(descr "Test coupons")))\n')
    (folder / "link.kicad_pro").write_text("{}\n")
    tool = ("oval (at 0 0) (size 0.4 2.4) (drill oval 0.4 2.4)" if slot else
            f"circle (at 0 {y}) (size 1 1) (drill 1)")
    (folder / "Test.pretty/Link.kicad_mod").write_text(
        '(footprint "Link" (version 20241229) (generator "pcbnew") (layer "F.Cu")\n' +
        BODY.format(tool=tool, net="") + ")\n")
    (folder / "link.kicad_pcb").write_text(BOARD.format(body=BODY.format(tool=tool, net='(net 1 "SIGNAL")')))
    (folder / "expected.net").write_text("SIGNAL: J1.1 J1.2 J1.3 J1.4\n")

    def pcb(*args):
        p = subprocess.run(["kicad-cli", "pcb", *args, "link.kicad_pcb"], cwd=folder, capture_output=True, text=True)
        if p.returncode:
            raise SystemExit(p.stderr or p.stdout)

    pcb("drc", "--format", "json", "-o", "drc.json")
    report = json.loads((folder / "drc.json").read_text())
    print(folder.name, "KiCad", report.get("kicad_version"), [v["type"] for v in report["violations"]])
    formats = product(("mm", "in"), ("decimal", "suppressleading", "suppresstrailing", "keep"),
                      ("route", "alternate")) if slot else [("mm", "decimal", "alternate")]
    for (units, zeros, oval), separate in product(formats, (False, True)):
        layout = "separate" if separate else "combined"
        if slot:
            layout += f"-{units}-{zeros}-{oval}"
        options = ["--excellon-separate-th"] if separate else []
        pcb("export", "gerbers", "-l", "F.Cu,B.Cu", "--no-protel-ext", "-o", layout + "/")
        pcb("export", "drill", "--format", "excellon", "--excellon-units", units,
            "--excellon-zeros-format", zeros, "--excellon-oval-format", oval, *options, "-o", layout + "/")
        for source in [[], ["expected.net"]]:
            p = subprocess.run([checker, layout, *source, "--audit"], cwd=folder, capture_output=True, text=True)
            print(" ", layout, "netlist" if source else "X2", p.stdout.splitlines()[:1])
            if (p.returncode != expected or "2 plated, 2 not" not in p.stdout or "audited" not in p.stdout
                    or (expected == 1 and ("OPEN  net SIGNAL" not in p.stdout or "non-plated tool" not in p.stdout))):
                raise SystemExit(p.stderr or p.stdout or f"checker exited {p.returncode}")


def run(root, checker, slots):
    for name, y, expected in [("clear", 2, 0), ("cut", 0, 1), ("edge", 0.399, 1), ("graze", 0.55, 3)]:
        check(root / name, y, expected, checker)
    if slots:
        check(root / "slot", 0, 1, checker, slot=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checker", type=Path, help="path to the gerber-iso executable")
    parser.add_argument("--keep", type=Path, help="create a new folder with the boards and their exports")
    parser.add_argument("--slots", action="store_true", help="also check routed and G85 slots across units and zero formats")
    opts = parser.parse_args()
    if opts.keep:
        opts.keep.mkdir(parents=True)
        run(opts.keep, opts.checker.resolve(), opts.slots)
    else:
        with TemporaryDirectory() as tmp:
            run(Path(tmp), opts.checker.resolve(), opts.slots)
