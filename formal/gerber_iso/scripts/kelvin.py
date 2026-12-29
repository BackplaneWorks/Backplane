"""Plot two KiCad boards differing only in the length of the sense spur and check their copper."""
import argparse
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

# Both boards have an intentional bridge inside NT1. A second piece of its copper
# touches pad 1. In just one export that piece reaches a remote FORCE track.
KELVIN = """(property "Reference" "NT1" (at 0 -1.2) (layer "F.SilkS"))
    (property "Value" "NetTie" (at 0 -2.2) (layer "F.Fab"))
    (attr exclude_from_pos_files exclude_from_bom allow_missing_courtyard)
    (net_tie_pad_groups "1, 2")
    (fp_poly (pts (xy -0.5 -0.10) (xy 0.5 -0.10) (xy 0.5 0.10) (xy -0.5 0.10))
        (stroke (width 0) (type solid)) (fill yes) (layer "F.Cu"))
    (fp_poly (pts (xy -0.6 0.20) (xy -0.4 0.20) (xy -0.4 {end}) (xy -0.6 {end}))
        (stroke (width 0) (type solid)) (fill yes) (layer "F.Cu"))
    (pad "1" smd circle (at -0.5 0) (size 0.5 0.5) (layers "F.Cu") {sense})
    (pad "2" smd circle (at 0.5 0) (size 0.5 0.5) (layers "F.Cu") {force})"""
SOURCE = """(property "Reference" "J1" (at -1 1.2) (layer "F.SilkS"))
    (property "Value" "Current" (at -1 2) (layer "F.Fab"))
    (attr smd exclude_from_pos_files exclude_from_bom)
    (pad "1" smd circle (at 0 0) (size 0.5 0.5) (layers "F.Cu") {force})"""
BOARD = """(kicad_pcb (version 20241229) (generator "pcbnew")
  (general (thickness 1.6))
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen")
          (25 "Edge.Cuts" user) (35 "F.Fab" user))
  (net 0 "") (net 1 "SENSE") (net 2 "FORCE")
  (gr_rect (start 45 45) (end 55 65) (stroke (width 0.05) (type default)) (fill no) (layer "Edge.Cuts"))
  (footprint "Test:Kelvin" (layer "F.Cu") (at 50 50) {kelvin})
  (footprint "Test:Source" (layer "F.Cu") (at 48.5 53) {source})
  (segment (start 50.5 50) (end 50.5 53) (width 0.2) (layer "F.Cu") (net 2))
  (segment (start 50.5 53) (end 48.5 53) (width 0.2) (layer "F.Cu") (net 2)))
"""


def plot(folder, end):
    folder.mkdir()
    lib = folder / "Test.pretty"
    lib.mkdir()
    (folder / "fp-lib-table").write_text(
        '(fp_lib_table (version 7) (lib (name "Test")(type "KiCad")'
        '(uri "${KIPRJMOD}/Test.pretty")(options "")(descr "Test coupons")))\n')
    (folder / "link.kicad_pro").write_text("{}\n")
    placed = {}
    for name, body in [("Kelvin", KELVIN), ("Source", SOURCE)]:
        header = f'(footprint "{name}" (version 20241229) (generator "pcbnew") (layer "F.Cu")'
        (lib / f"{name}.kicad_mod").write_text(header + "\n" + body.format(end=end, sense="", force="") + ")\n")
        placed[name.lower()] = body.format(end=end, sense='(net 1 "SENSE")', force='(net 2 "FORCE")')
    (folder / "link.kicad_pcb").write_text(BOARD.format(**placed))
    (folder / "expected.net").write_text("SENSE: NT1.1\nFORCE: NT1.2 J1.1\n")
    for cmd in [["drc", "--format", "json", "-o", "drc.json"],
                ["export", "gerbers", "-l", "F.Cu,B.Cu", "--no-protel-ext", "-o", "fab/"]]:
        run = subprocess.run(["kicad-cli", "pcb", *cmd, "link.kicad_pcb"], cwd=folder, capture_output=True, text=True)
        if run.returncode:
            raise SystemExit(run.stderr or run.stdout)
    report = json.loads((folder / "drc.json").read_text())
    print(folder.name, "KiCad", report.get("kicad_version"), "violations", len(report["violations"]),
          "unconnected", len(report["unconnected_items"]))


def check(root, checker):
    for case, end, expected in [("clean", "2.6", 0), ("bypass", "3.1", 1)]:
        folder = root / case
        plot(folder, end)
        for args in [["expected.net"], []]:
            run = subprocess.run([checker, "fab", *args, "--audit"], cwd=folder, text=True, capture_output=True)
            print(" ", "netlist" if args else "X2", run.stdout.splitlines()[:1])
            if run.returncode != expected or (expected and "chain checked, bypasses the net tie" not in run.stdout):
                raise SystemExit(run.stderr or run.stdout or f"checker exited {run.returncode}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checker", type=Path, help="path to the gerber-iso executable")
    parser.add_argument("--keep", type=Path, help="create a new directory with both projects and their plots")
    opts = parser.parse_args()
    if opts.keep:
        opts.keep.mkdir(parents=True)
        check(opts.keep, opts.checker.resolve())
    else:
        with TemporaryDirectory() as tmp:
            check(Path(tmp), opts.checker.resolve())
