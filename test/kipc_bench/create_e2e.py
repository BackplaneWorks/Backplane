#!/usr/bin/env python3
"""kicad_edit's `create` and new sheets against a real KiCad, no model (docs/kicad-edit.md, "New files"). Run as an oracle on a benchmark
hub (hub.mjs): create_e2e.py MCP_URL CWD, CWD an empty project folder under WORK/runs; `bench.py create WORK` does that and reads the
last line: "PASS n checks" or "FAIL ...".

What it holds the tool to:
  1. a brand-new project in ONE call: the root schematic and its .kicad_pro made, a part, a hierarchical sheet with its pins, the wires
     between them and the sheet's own contents added, saved; the hub's schematic lint and KiCad's own ERC (kicad-cli sch erc) then say
     nothing is wrong;
  2. a second sheet in a folder of its own, with its paper and title block, added to the schematic that now exists;
  3. a brand-new board of that project (four layers, an outline), edited in the call that makes it; kicad-cli pcb drc reads it;
  4. nothing that exists is ever overwritten: create on an existing file, a new sheet on an existing file and a second project in the
     folder are refused with every file byte for byte as it was; a path that is not there, without create, says how to make it;
  5. create with no ops makes the files and nothing else.
"""
import hashlib, json, os, re, subprocess, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from mcp import Mcp

m = Mcp(sys.argv[1]); cwd = sys.argv[2]
cli = json.load(open(os.path.join(cwd, "..", "..", "bench.json")))["cli"]
n = 0
def ok(cond, what, detail=""):
    global n
    if not cond: print("FAIL", what, "|", str(detail)[:1500]); sys.exit(1)
    n += 1; print("ok", what, flush=True)
def sha(p): return hashlib.sha256(open(p, "rb").read()).hexdigest()
def refused(args):
    try: r = m.call("kicad_edit", args)
    except RuntimeError as e: return str(e)
    return "NOT REFUSED: " + json.dumps(r)[:600]
def erc(sch):
    out = sch + ".erc.json"; subprocess.run([cli, "sch", "erc", "--format", "json", "--severity-all", "-o", out, sch], capture_output=True, text=True, timeout=120)
    d = json.load(open(out)); os.remove(out)
    return [(v["severity"], v["type"], v.get("description", "")) for s in d.get("sheets", []) for v in s.get("violations", [])]
def drc(pcb):
    out = pcb + ".drc.json"; subprocess.run([cli, "pcb", "drc", "--format", "json", "--severity-all", "-o", out, pcb], capture_output=True, text=True, timeout=120)
    d = json.load(open(out)); os.remove(out)
    return [(v["severity"], v["type"]) for v in d.get("violations", []) + d.get("unconnected_items", [])]
def version(p): return int(re.search(r"\(version (\d+)\)", open(p).read()).group(1))

proj = cwd + "/boards/demo"; sch = proj + "/demo.kicad_sch"; pro = proj + "/demo.kicad_pro"; pcb = proj + "/demo.kicad_pcb"
ok(not os.path.exists(proj), "the project folder is not there yet")

# 4a. a path that is not there, without create: nothing is made, and the answer says how
e = refused({"path": sch, "ops": [{"find": {"kind": "symbol"}}]})
ok("does not exist" in e and "create: true" in e and not os.path.exists(proj), "a missing schematic without create is refused with the way to make it", e)

# 1. the whole project in one call
r = m.call("kicad_edit", {"path": sch, "create": {"paper": "A3", "title": "Demo divider", "rev": "A", "company": "Example Co", "comments": ["made by kicad_edit"]}, "message": "new project", "show": False, "ops": [
    {"add": [
        {"sheet": {"name": "Divider", "file": "divider.kicad_sch", "at": [50.8, 50.8], "size": [25.4, 10.16], "pins": [
            {"name": "VIN", "side": "right", "type": "input"}, {"name": "OUT", "side": "right", "type": "output"}, {"name": "GND", "side": "right", "type": "passive"}]}},
        {"symbol": {"lib": "Connector_Generic:Conn_01x03", "ref": "J1", "value": "IO", "at": [93.98, 55.88], "footprint": "Connector_PinHeader_2.54mm:PinHeader_1x03_P2.54mm_Vertical"}},
        {"wire": [[76.2, 53.34], "J1.1"]}, {"wire": [[76.2, 55.88], "J1.2"]}, {"wire": [[76.2, 58.42], "J1.3"]}]},
    {"sheet": "Divider", "add": [
        {"symbol": {"lib": "Device:R", "ref": "R1", "value": "10k", "at": [76.2, 60.96], "footprint": "Resistor_SMD:R_0603_1608Metric", "fields": {"MPN": "RC0603FR-0710KL"}}},
        {"symbol": {"lib": "Device:R", "ref": "R2", "value": "10k", "at": [76.2, 76.2], "footprint": "Resistor_SMD:R_0603_1608Metric", "fields": {"MPN": "RC0603FR-0710KL"}}},
        {"wire": ["R1.2", [76.2, 68.58]]}, {"wire": [[76.2, 68.58], "R2.1"]}, {"wire": [[76.2, 68.58], [88.9, 68.58]]}, {"junction": [76.2, 68.58]},
        {"wire": ["R1.1", [76.2, 50.8]]}, {"wire": ["R2.2", [76.2, 86.36]]},
        {"label": {"text": "VIN", "at": [76.2, 50.8], "type": "hier"}}, {"label": {"text": "OUT", "at": [88.9, 68.58], "type": "hier"}}, {"label": {"text": "GND", "at": [76.2, 86.36], "type": "hier"}}]}]})
print("answer:", json.dumps(r)[:1800], flush=True)
ok([os.path.basename(p) for p in r.get("created", [])] == ["demo.kicad_pro", "demo.kicad_sch"], "the call made the project file and the root schematic", r.get("created"))
ok(r.get("saved") == sch and r.get("served_by") == "headless", "the edit was saved by the headless KiCad", (r.get("saved"), r.get("not_saved"), r.get("served_by")))
p = json.load(open(pro)); root = open(sch).read(); sub = proj + "/divider.kicad_sch"
ok(p["meta"]["filename"] == "demo.kicad_pro" and any(c["name"] == "Default" for c in p["net_settings"]["classes"]), "the project file is KiCad's own JSON, with its Default class")
ok('(paper "A3")' in root and '(title "Demo divider")' in root and '(company "Example Co")' in root and '(comment 1 "made by kicad_edit")' in root, "the root schematic has its paper and title block", root[:400])
ok(version(sch) >= 20260306, "the root schematic is in KiCad 10's format or the running KiCad's", version(sch))
ok(os.path.exists(sub), "KiCad wrote the new sheet's file", os.listdir(proj))
subt = open(sub).read()
ok('(sheet' in root and '"divider.kicad_sch"' in root and root.count("(pin ") >= 3 and '"Divider"' in root, "the root schematic has the sheet symbol, its file and its three pins")
ok(all(('(hierarchical_label "%s"' % t) in subt for t in ("VIN", "OUT", "GND")) and all(('(property "Reference" "%s"' % x) in subt for x in ("R1", "R2")) and "RC0603FR-0710KL" in subt, "the sheet's file has the two resistors and the three hierarchical labels", subt[:300])
ok('(property "Reference" "J1"' in root and '(property "Reference" "R1"' not in root, "J1 is on the root sheet and the resistors are not")
sheet_row = [c for c in r["results"][0]["created"] if c.get("name") == "Divider"]
ok(sheet_row and sheet_row[0]["pins"] == {"VIN": [76.2, 53.34], "OUT": [76.2, 55.88], "GND": [76.2, 58.42]} and sheet_row[0]["file"] == "divider.kicad_sch", "the answer gives the new sheet's pins where a wire joins them", r["results"][0])
nets = r.get("nets", {})
ok(nets.get("R1", {}).get("1") == nets.get("J1", {}).get("1") and nets.get("R2", {}).get("2") == nets.get("J1", {}).get("3") and nets.get("R1", {}).get("2") == nets.get("R2", {}).get("1") == nets.get("J1", {}).get("2") and len({nets["J1"][k] for k in "123"}) == 3,
   "the saved netlist joins J1 through the sheet's pins to the divider inside it", nets)
lint = r.get("schematic_lint")
ok(lint is None or not lint.get("geometry"), "the hub's schematic lint (schlint) finds no overlap, collision or out-of-bounds item", lint)
found = erc(sch)
ok(found == [], "kicad-cli sch erc: no violation on any sheet", found)
ok(r.get("check", {}).get("new") == [] and r["check"].get("left") == 0, "the call's own check says the same", r.get("check"))

# 2. a second sheet, in a folder of its own, with its paper and title block; an unknown key is an error, never passed over
e = refused({"path": sch, "ops": [{"add": [{"sheet": {"name": "Leds", "file": "sheets/leds.kicad_sch", "at": [50.8, 76.2], "colour": "red"}}]}], "show": False})
ok("no `colour`" in e and not os.path.exists(proj + "/sheets"), "a new sheet's unknown key is refused", e)
r2 = m.call("kicad_edit", {"path": sch, "show": False, "message": "leds sheet", "ops": [
    {"add": [{"sheet": {"name": "Leds", "file": "sheets/leds.kicad_sch", "at": [50.8, 76.2], "pins": [{"name": "A", "side": "right", "type": "passive"}, {"name": "K", "side": "right", "type": "passive"}],
                        "paper": "A4", "portrait": True, "title": "LEDs", "rev": "B"}}]},
    {"sheet": "Leds", "add": [
        {"symbol": {"lib": "Device:R", "ref": "R3", "value": "1k", "at": [101.6, 60.96], "footprint": "Resistor_SMD:R_0603_1608Metric"}},
        {"label": {"text": "A", "at": "R3.1", "type": "hier"}}, {"label": {"text": "K", "at": "R3.2", "type": "hier"}}]},
    {"find": {"kind": "sheet"}}]})
print("answer:", json.dumps(r2)[:1500], flush=True)
leds = proj + "/sheets/leds.kicad_sch"
ok(r2.get("saved") == sch and os.path.exists(leds), "the second sheet's file is written in its folder", (r2.get("saved"), r2.get("not_saved")))
lt = open(leds).read()
ok('(paper "A4" portrait)' in lt and '(title "LEDs")' in lt and '(rev "B")' in lt, "the new sheet has its own paper and title block", lt[:500])
ok('"R3"' in lt and '(hierarchical_label "A"' in lt and '(paper "A3")' in open(sch).read(), "its contents are in its file, and the root sheet's paper is as it was")
rows = r2["results"][2].get("rows") or r2["results"][2].get("found") or r2["results"][2]
ok(sorted(x["name"] for x in (rows if isinstance(rows, list) else rows.get("rows", []))) == ["Divider", "Leds"], "find lists both sheets as short rows", r2["results"][2])
ok(not [f for f in erc(sch) if f[0] == "error" and f[1] not in ("pin_not_connected",)] , "kicad-cli sch erc reads the three-sheet schematic (the Leds sheet's two open pins aside)", erc(sch))

# 4b-d. nothing that exists is overwritten
before = {f: sha(f) for f in (sch, pro, sub, leds)}
e = refused({"path": sch, "create": True, "ops": [{"add": [{"label": {"text": "X", "at": [10, 10]}}]}]})
ok("already exists" in e and "never overwrites" in e and "without create" in e, "create on an existing schematic is refused", e)
e = refused({"path": sch, "create": {"paper": "A4"}})
ok("already exists" in e, "create with no ops on an existing schematic is refused", e)
e = refused({"path": sch, "ops": [{"add": [{"sheet": {"name": "Again", "file": "divider.kicad_sch", "at": [101.6, 101.6]}}]}], "show": False})
ok("already exists" in e and "never pointed at an existing file" in e, "a new sheet on an existing file is refused", e)
e = refused({"path": sch, "ops": [{"add": [{"sheet": {"name": "Up", "file": "../up.kicad_sch", "at": [101.6, 101.6]}}]}], "show": False})
ok("no `..`" in e and not os.path.exists(cwd + "/boards/up.kicad_sch"), "a new sheet's file may not leave the schematic's folder", e)
e = refused({"path": sch, "ops": [{"add": [{"sheet": {"name": "Divider", "file": "other.kicad_sch", "at": [101.6, 101.6]}}]}], "show": False})
ok("already there" in e and not os.path.exists(proj + "/other.kicad_sch"), "a second sheet of the same name beside the first is refused", e)
e = refused({"path": proj + "/power.kicad_sch", "create": True, "ops": [{"find": {"kind": "symbol"}}]})
ok("sheet symbol" in e and "demo.kicad_sch" in e and not os.path.exists(proj + "/power.kicad_sch"), "a second schematic in the project's folder is told the sheet way", e)
e = refused({"path": proj + "/other.kicad_pcb", "create": True})
ok("demo.kicad_pcb" in e and not os.path.exists(proj + "/other.kicad_pcb"), "a board of another name in the project's folder is refused", e)
ok({f: sha(f) for f in before} == before, "every existing file is byte for byte as it was after the refusals")

# 3. the project's board, made and edited in one call
r3 = m.call("kicad_edit", {"path": pcb, "create": {"layers": 4, "thickness": 1.6, "size": [50, 40], "at": [100, 80], "title": "Demo board"}, "show": False, "message": "new board", "ops": [
    {"add": [{"via": {"at": [125, 100], "size": 0.6, "drill": 0.3, "net": ""}}]}, {"find": {"kind": "via"}}, {"find": {"kind": "shape"}}]})
print("answer:", json.dumps(r3)[:1200], flush=True)
ok([os.path.basename(p) for p in r3.get("created", [])] == ["demo.kicad_pcb"], "the call made the board alone (the project file was there)", r3.get("created"))
ok(r3.get("saved") == pcb, "the board edit was saved", (r3.get("saved"), r3.get("not_saved")))
bt = open(pcb).read()
ok(all(('"%s"' % l) in bt for l in ("F.Cu", "In1.Cu", "In2.Cu", "B.Cu", "Edge.Cuts")) and '"In3.Cu"' not in bt and "(via" in bt and "(gr_rect" in bt and '(title "Demo board")' in bt, "the board has four copper layers, its outline, its title and the new via", bt[:300])
found = drc(pcb)
ok(not [f for f in found if f[1] in ("invalid_outline", "malformed_courtyard")], "kicad-cli pcb drc reads the board and its outline is whole", found)
ok(sha(sch) == before[sch] and sha(sub) == before[sub], "the schematic's files are untouched by the board's creation")
e = refused({"path": pcb, "create": {"layers": 2}, "ops": [{"find": {"kind": "via"}}]})
ok("already exists" in e and "(via" in open(pcb).read(), "create on the existing board is refused and the board keeps its via", e)

# 5. files alone
solo = cwd + "/boards/solo/solo.kicad_pcb"
r5 = m.call("kicad_edit", {"path": solo, "create": True, "show": False})
ok([os.path.basename(p) for p in r5.get("created", [])] == ["solo.kicad_pro", "solo.kicad_pcb"] and r5.get("results") == [] and version(solo) == 20260206, "create with no ops makes the board and its project file, in KiCad 10's format", r5)
ok(not [f for f in drc(solo) if f[0] == "error" and f[1] != "invalid_outline"], "kicad-cli pcb drc reads the empty two-layer board", drc(solo))
e = refused({"path": cwd + "/boards/bad/bad.kicad_sch", "create": {"paper": "A7"}})
ok("no paper" in e and not os.path.exists(cwd + "/boards/bad"), "a setting KiCad has no value for is refused before any file or folder is made", e)
print("PASS", n, "checks")
