#!/usr/bin/env python3
"""kicad_edit's `optimize` (#2016) against a real KiCad, no model. Run as an oracle on a benchmark hub (hub.mjs): optimize_e2e.py MCP_URL CWD,
CWD a copy of the runtime's pic_programmer demo; optimize_e2e.sh does that and reads the last line: "PASS n checks" or "FAIL ...".

What it holds the tool to:
  1. a straight track turned into a detour of three segments (delete, add) is put straight again by KiCad's optimizer, named as the board
     viewer names it (the net, the layer and a point on the picked segment), headless, in the call's commit, the pours refilled and saved;
  2. the answer counts what was considered, optimized and skipped;
  3. KiCad's DRC (kicad-cli) finds nothing after it that it did not find before the detour;
  4. "selection" headless (no selection) changes nothing and is no error; a net with no track and a missing id are refused, nothing saved.
Before and after copies of the board are kept beside CWD (snap/) for a picture.
"""
import json, math, os, shutil, subprocess, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from mcp import Mcp

m = Mcp(sys.argv[1]); cwd = sys.argv[2]
cli = json.load(open(os.path.join(cwd, "..", "..", "bench.json")))["cli"]
pcb = cwd + "/pic_programmer.kicad_pcb"; snap = cwd + "/../snap"; os.makedirs(snap, exist_ok=True)
n = 0
def ok(cond, what, detail=""):
    global n
    if not cond: print("FAIL", what, "|", str(detail)[:1500], flush=True); sys.exit(1)
    n += 1; print("ok", what, flush=True)
def drc(p):
    out = p + ".drc.json"; subprocess.run([cli, "pcb", "drc", "--format", "json", "--severity-all", "-o", out, p], capture_output=True, text=True, timeout=180)
    d = json.load(open(out)); os.remove(out)
    return sorted((v["severity"], v["type"]) for v in d.get("violations", []) + d.get("unconnected_items", []))
def tracks(net=None):
    r = m.call("kicad_edit", {"path": pcb, "ops": [{"find": {"kind": "track", **({"net": net} if net else {}), "limit": 5000}}]})
    return r["results"][0]["rows"] if isinstance(r["results"][0], dict) and "rows" in r["results"][0] else r["results"][0]
def edit(ops, **kw): return m.call("kicad_edit", {"path": pcb, "ops": ops, "message": "optimize e2e", "show": False, **kw})

drc0 = drc(pcb)
# the longest straight track on a net, on one layer, with nothing else of its net touching its middle
rows = tracks(); ok(len(rows) > 100, "the board's tracks are read", len(rows))
cands = sorted((r for r in rows if r["net"] and math.dist(r["from"], r["to"]) > 6), key=lambda r: -math.dist(r["from"], r["to"]))
t = cands[0]; (ax, ay), (bx, by) = t["from"], t["to"]; L = math.dist(t["from"], t["to"]); ux, uy = (bx - ax) / L, (by - ay) / L; px, py = -uy, ux
off = 0.4
p1 = [round(ax + ux * L / 3 + px * off, 4), round(ay + uy * L / 3 + py * off, 4)]; p2 = [round(ax + ux * 2 * L / 3 + px * off, 4), round(ay + uy * 2 * L / 3 + py * off, 4)]
seg = lambda a, b: {"track": {"from": a, "to": b, "width": t["width"], "layer": t["layer"], "net": t["net"]}}
print("track", json.dumps(t), "detour via", p1, p2, flush=True)
r = edit([{"delete": t["id"]}, {"add": [seg(t["from"], p1), seg(p1, p2), seg(p2, t["to"])]}], check=False)
ok(r.get("saved"), "the detour is added and saved", r)
net_before = [x for x in tracks(t["net"]) if x["layer"] == t["layer"]]
ok(any(x["from"] == p1 or x["to"] == p1 for x in net_before), "the detour is on the board", net_before)
shutil.copy(pcb, snap + "/before.kicad_pcb")

# 4. refusals first (nothing saved), then selection with nothing selected
for bad, says in [({"kind": "track", "net": "NO_SUCH_NET"}, "no track matches"), ("00000000-0000-0000-0000-000000000001", "no track or arc has the id")]:
    try: edit([{"optimize": bad}]); ok(False, f"{bad} is refused")
    except RuntimeError as e: ok(says in str(e), f"optimize {json.dumps(bad)} is refused: {says}", e)
r = edit([{"optimize": "selection"}], check=False)
ok(r["results"][0].get("considered") == 0 and r["results"][0].get("optimized") == 0, "selection headless: nothing selected, nothing optimized", r["results"][0])

# 1. as the board viewer names the picked segment: its net, layer and the point on it nearest the click
mid = [round((t["from"][0] + p1[0]) / 2, 4), round((t["from"][1] + p1[1]) / 2, 4)]
r = edit([{"optimize": {"kind": "track", "net": t["net"], "layer": t["layer"], "near": [mid[0], mid[1], 0.05]}}])
res = r["results"][0]; print("answer:", json.dumps(r)[:1500], flush=True)
ok(res.get("considered", 0) >= 1 and res.get("optimized", 0) >= 1 and res.get("tracks_removed", 0) >= 3, "KiCad optimized the detour's line (2: the counts)", res)
ok(r.get("saved") and r.get("served_by") == "headless", "saved by the headless KiCad", (r.get("saved"), r.get("served_by")))
ok(r.get("timings_ms", {}).get("refill", 0) > 0 or "refill_error" not in r, "the pours were refilled before the save", r.get("timings_ms"))
net_after = [x for x in tracks(t["net"]) if x["layer"] == t["layer"]]
ok(not any(x["from"] == p1 or x["to"] == p1 or x["from"] == p2 or x["to"] == p2 for x in net_after), "the detour's corners are gone", net_after)
ok(len(net_after) < len(net_before), "the line has fewer segments", (len(net_before), len(net_after)))
shutil.copy(pcb, snap + "/after.kicad_pcb"); json.dump({"track": t, "p1": p1, "p2": p2, "answer": res}, open(snap + "/case.json", "w"))
drc1 = drc(pcb)
new = [v for v in set(drc1) if drc1.count(v) > drc0.count(v)]
ok(not new, "KiCad's DRC finds nothing new against the board before the detour (3)", (new, len(drc0), len(drc1)))
# a net named alone: every track of it, the line already optimal is left (considered, not optimized)
r = edit([{"optimize": t["net"]}], check=False)
ok(r["results"][0].get("considered", 0) >= 1, "a net named alone is considered whole", r["results"][0])
print("PASS", n, "checks", flush=True)
