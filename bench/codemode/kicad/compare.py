#!/usr/bin/env python3
"""MCP transcript replay on fixture.mjs copies only. No provider calls."""

import argparse
import copy
import json
import os
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from hashlib import sha256
from pathlib import Path

import tiktoken

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "test/kipc_bench"))
import norm
from mcp import Mcp

enc = tiktoken.get_encoding("o200k_base")


def tokens(obj):
    return len(enc.encode_ordinary(json.dumps(obj, ensure_ascii=False, separators=(",", ":"))))


class Arm:
    def __init__(self, tmp, port, candidate):
        self.folder = tmp / "project" / ("candidate" if candidate else "baseline")
        self.candidate = candidate
        self.mcp = Mcp(tmp / "url")
        self.log = {}
        subprocess.run(
            [
                "bun",
                ROOT / "test/set-setting.mjs",
                tmp / "home",
                f"127.0.0.1:{port}",
                "labs.kicad_code",
                "on" if candidate else "off",
            ],
            check=True,
        )
        tools = self.mcp.raw("tools/list", {})["result"]["tools"]
        assert any(t["name"] == "kicad_code" for t in tools) == candidate
        self.catalog = tokens({"tools": tools})
        self.kicad = tokens({"tools": [t for t in tools if t["name"].startswith("kicad_")]})

    def call(self, name, **args):
        params = {"name": name, "arguments": args}
        start = time.perf_counter()
        res = self.mcp.raw("tools/call", params)["result"]
        ms = (time.perf_counter() - start) * 1000
        body = "".join(item.get("text", "") for item in res["content"])
        if res.get("isError"):
            raise RuntimeError(body[:1800])
        self.log.setdefault(self.task, []).append((tokens(params), tokens(res), ms))
        return json.loads(body)

    def report(self):
        # The next request sees the entire prior history. Cache column is a
        # separate scenario with perfect prefix reuse. No live model or cache.
        log = {}
        history = self.catalog
        for task, calls in self.log.items():
            ins = 0 if log else self.catalog
            cached = outs = 0
            for output, reply, _ in calls:
                cached += history
                history += output + reply
                ins += history
                outs += output
            log[task] = {
                "input": ins,
                "reuse": cached,
                "output": outs,
                "calls": len(calls),
                "ms": round(sum(c[2] for c in calls), 1),
                "new_reply": sum(c[1] for c in calls),
            }
        total = {k: sum(t[k] for t in log.values()) for k in next(iter(log.values()))}
        total["ms"] = round(total["ms"], 1)
        total["usd_cold"] = round((total["input"] * 2.5 + total["output"] * 15) / 1e6, 5)
        total["usd_reuse"] = round(total["usd_cold"] - total["reuse"] * 2.25 / 1e6, 5)
        return {"catalog": self.catalog, "kicad": self.kicad, "tasks": log, "total": total}

    def edit(self, path, ops):
        return self.call("kicad_edit", path=str(path), ops=ops)

    def code(self, path, read, code, apply=False):
        return self.call("kicad_code", path=str(path), read=read, code=code, apply=apply)

    def query(self, path, read):
        ops = [
            {"find": {"kind": k, **f, **({"fields": True} if k in ("symbol", "footprint") else {})}}
            for k, f in read.items()
        ]
        resp = self.edit(path, ops)
        assert "truncated" not in resp
        out = {}
        for k, r in zip(read, resp["results"], strict=True):
            assert "truncated" not in r, k
            out[k] = r["nets" if k == "net" else "rows"]
        return out

    def verify_edit(self, resp, path, n):
        assert resp["saved"] == str(path) and len(resp["results"]) == n, str(resp)[:700]
        assert not any(x.get("deferred") for x in resp["results"])
        assert resp.get("check") is not None and not resp["check"].get("error"), str(resp)[:800]
        return resp["check"]


SCH = {"symbol": {"ref": "R*"}}
PCB = {"footprint": {"ref": ["LOGO*", "R*"]}, "zone": {}, "track": {"net": "+5V"}}
PARTS = {"footprint": {"ref": "R*"}}
SCH_CODE = """return {edits:rows.symbol.filter(s=>s.fields.MPN)
.map(s=>({id:s.id,value:s.value+'Ω'}))}"""
PCB_CODE = """const t=rows.track.filter(t=>t.width===0.6).sort((a,b)=>a.id<b.id?-1:1)[0]
const z=rows.zone.find(z=>z.layers[0]==='F.Cu'&&z.net==='GND')
return {edits:[{id:t.id,width:0.55},{id:z.id,name:'Front ground'},
 ...rows.footprint.filter(f=>f.ref.startsWith('LOGO')).map(f=>({id:f.id,at:[f.at[0]+0.05,f.at[1]]})),
 ...rows.footprint.filter(f=>/^R[0-9]+$/.test(f.ref)&&f.fields.MPN)
 .map(f=>({id:f.id,value:f.value+'Ω'}))]}"""
BOM_CODE = """const byRef=new Map(rows.footprint.map(f=>[f.ref,f]))
const mismatches=rows.symbol.filter(s=>{
 const f=byRef.get(s.ref)
 return !f || !s.fields.MPN || s.fields.MPN!==f.fields.MPN || s.value!==f.value ||
 s.fields.Footprint!==f.lib || s.fields.USD_per_1!==f.fields.USD_per_1
}).map(s=>s.ref)
return {value:[rows.symbol.length,rows.footprint.length,mismatches,
 rows.footprint.filter(f=>!rows.symbol.some(s=>s.ref===f.ref)).map(f=>f.ref)]}"""


def project(arm):
    base = arm.folder / "stickhub/StickHub"
    return base.with_suffix(".kicad_sch"), base.with_suffix(".kicad_pcb")


def crosscheck(syms, fps):
    by_ref = {f["ref"]: f for f in fps}
    bad = []
    for s in syms:
        f = by_ref.get(s["ref"])
        if (
            not f
            or not s["fields"].get("MPN")
            or s["fields"]["MPN"] != f["fields"].get("MPN")
            or s["value"] != f["value"]
            or s["fields"]["Footprint"] != f.get("lib")
            or s["fields"]["USD_per_1"] != f["fields"].get("USD_per_1")
        ):
            bad.append(s["ref"])
    return [len(syms), len(fps), bad, sorted(set(by_ref) - {s["ref"] for s in syms})]


def value_ops(rows, kind, undo=False):
    groups = {}
    for r in rows:
        if r["ref"].startswith("R") and r["ref"][1:].isdigit() and r["fields"].get("MPN"):
            value = r["value"].removesuffix("Ω") if undo else r["value"] + "Ω"
            groups.setdefault(value, []).append(r["ref"])
    assert len(groups) == 4 and sum(map(len, groups.values())) == 13
    return [{"set": {"kind": kind, "ref": sorted(refs)}, "value": v} for v, refs in sorted(groups.items())]


def workflow(arm):
    sch, pcb = project(arm)
    # Identical untimed warmup. Do not include validation calls in the transcript.
    for path, kind in [(sch, "symbol"), (pcb, "footprint")]:
        arm.mcp.call("kicad_edit", {"path": str(path), "ops": [{"find": {"kind": kind, "ref": "R1"}}]})
    arm.task = "schematic"
    if arm.candidate:
        result = arm.code(sch, SCH, SCH_CODE, True)
        assert result["verified"] == 13
        resp = result["edit"]
    else:
        syms = arm.query(sch, SCH)["symbol"]
        ops = value_ops(syms, "symbol")
        resp = arm.edit(sch, ops)
    erc = arm.verify_edit(resp, sch, 4)
    assert erc["left"] == 0, erc

    arm.task = "board"
    if arm.candidate:
        result = arm.code(pcb, PCB, PCB_CODE, True)
        assert result["verified"] == 19
        resp = result["edit"]
    else:
        rows = arm.query(pcb, PCB)
        track = min((t for t in rows["track"] if t["width"] == 0.6), key=lambda t: t["id"])
        (zone,) = [z for z in rows["zone"] if z["net"] == "GND" and z["layers"][0] == "F.Cu"]
        logos = sorted(f["ref"] for f in rows["footprint"] if f["ref"].startswith("LOGO"))
        assert len(logos) == 4
        resp = arm.edit(
            pcb,
            [
                {"set": {"kind": "track", "id": track["id"]}, "width": 0.55},
                {"set": {"kind": "zone", "id": zone["id"]}, "name": "Front ground"},
                {"move": {"kind": "footprint", "ref": logos}, "by": [0.05, 0]},
                *value_ops(rows["footprint"], "footprint"),
            ],
        )
    drc = arm.verify_edit(resp, pcb, 10 if arm.candidate else 7)
    assert drc["left"] == 0, drc

    arm.task = "bom"
    if arm.candidate:
        bom = arm.code(pcb, {**SCH, **PARTS}, BOM_CODE)["value"]
    else:
        bom = crosscheck(arm.query(sch, SCH)["symbol"], arm.query(pcb, PARTS)["footprint"])
    assert bom == [13, 13, [], []], bom
    arm.task = "ecc83"
    other = arm.folder / "ecc83/ecc83-pp_v2.kicad_pcb"
    if arm.candidate:
        inventory = arm.code(
            other,
            {"symbol": {}, "footprint": {}, "net": {}},
            "return {value:[rows.symbol.length,rows.footprint.length,rows.net.length]}",
        )["value"]
    else:
        board = arm.query(other, {"footprint": {}, "net": {}})
        sheet = arm.query(other.with_suffix(".kicad_sch"), {"symbol": {}})
        inventory = [len(sheet["symbol"]), len(board["footprint"]), len(board["net"])]
    assert all(inventory), inventory
    return {**arm.report(), "inventory": inventory}


def netlist(path, cli):
    xml = path.parents[3] / "run" / "netlist.xml"
    subprocess.run(
        [cli, "sch", "export", "netlist", "--format", "kicadxml", "-o", xml, path],
        capture_output=True,
        check=True,
    )
    return sorted(
        (n.get("name"), sorted((i.get("ref"), i.get("pin")) for i in n.findall("node")))
        for n in ET.parse(xml).findall("nets/net")
    )


def initial(sch, pcb, cli):
    # KiCad migrates numeric net IDs to names on the first save.
    data = norm.norm(str(sch.parent), str(cli))
    names = {n[1]: n[2] for n in norm.kids(norm.parse(pcb.read_text()), "net") if len(n) > 2}
    for k in ("segments", "vias", "zones"):
        vs = list(map(json.loads, data[pcb.name][k]))
        for v in vs:
            i = "net" if k == "zones" else -1
            v[i] = names.get(v[i], v[i])
        data[pcb.name][k] = norm.bag(vs)
    return data


def expected(original, sch, pcb):
    # Independent, pinned oracle for the selected segment and all 31 other edits.
    data = copy.deepcopy(original)
    board = data[pcb.name]
    for i in range(1, 14):
        for part in [board["footprints"][f"R{i}"], data[sch.name]["symbols"][f"R{i}:1"]]:
            part["props"]["Value"] += "Ω"
    for i in range(1, 5):
        at = board["footprints"][f"LOGO{i}"]["at"]
        at[0] = round(at[0] + 0.05, 6)
    segment = [[[153.08001, 94.868437], [153.08001, 96.576484]], 0.6, "F.Cu", "+5V"]
    board["segments"].remove(json.dumps(segment))
    segment[1] = 0.55
    board["segments"].append(json.dumps(segment))
    board["segments"].sort()
    zones = list(map(json.loads, board["zones"]))
    (zone,) = [z for z in zones if z["layers"] == ["F.Cu"] and z["net"] == "GND"]
    zone["name"] = "Front ground"
    board["zones"] = norm.bag(zones)
    return data


def unique_fields(sch, pcb):
    for p, kind in [(sch, "symbol"), (pcb, "footprint")]:
        for item in norm.kids(norm.parse(p.read_text()), kind):
            names = [x[1] for x in norm.kids(item, "property")]
            assert len(set(names)) == len(names), (kind, names)


def check(arm, cli, before):
    sch, pcb = project(arm)
    assert netlist(sch, cli) == before and len(before) > 0
    # Read only. Use the repo's independent normalizer at full precision.
    norm.num = float
    data = norm.norm(str(sch.parent), str(cli))
    for k, v in data.items():
        if k.endswith((":drc", ":erc")):
            assert v == {}, v
    fp = data[pcb.name]["footprints"]
    symbols = data[sch.name]["symbols"]
    for i in range(1, 14):
        assert fp[f"R{i}"]["props"]["Value"] == symbols[f"R{i}:1"]["props"]["Value"]
    unique_fields(sch, pcb)
    assert any(json.loads(z)["name"] == "Front ground" for z in data[pcb.name]["zones"])
    for path in (sch, pcb):
        assert not arm.mcp.ipc(str(path), "kiapi.backplane.coedit.GetNotices").get("notices")
    return data


def diagnostics(arm):
    sch, pcb = map(str, project(arm))

    def probe(args, expected):
        try:
            arm.mcp.call("kicad_code", args)
        except RuntimeError as exc:
            assert expected in str(exc), str(exc)[:400]
            return
        raise AssertionError(expected)

    if not arm.candidate:
        probe({"describe": True}, "unknown tool")
        try:
            arm.mcp.call(
                "kicad_edit",
                {"path": sch, "ops": [{"set": {"kind": "symbol", "ref": "NO_SUCH_ITEM"}, "value": "x"}]},
            )
        except RuntimeError as exc:
            assert "nothing matches" in str(exc), str(exc)
        else:
            raise AssertionError("unmatched edit accepted")
        return
    args = {"path": sch, "read": SCH, "code": SCH_CODE, "apply": True}
    probe({**args, "path": "/outside.kicad_sch"}, "inside this project")
    probe({**args, "code": "throw Error('probe')"}, "probe")
    probe(
        {
            **args,
            "path": pcb,
            "read": PARTS,
            "code": "return {edits:[{id:rows.footprint[0].id,fields:{MPN:'probe'}}]}",
        },
        "unsupported footprint.fields",
    )
    probe(
        {**args, "path": pcb, "read": {"track": {}}, "code": "return {value:rows.track.length}"},
        "incomplete track snapshot",
    )
    probe({**args, "person_seen": True}, "expected path")
    probe({**args, "code": "return {edits:[{id:'*',value:'x'}]}"}, "wildcard")
    probe({**args, "code": "return {edits:[{id:rows.symbol[0].id,raw:{}}]}"}, "unsupported")
    probe(
        {**args, "path": pcb, "code": "return {edits:[{id:rows.symbol[0].id,value:'x'}]}"}, "target document"
    )
    v = arm.mcp.call(
        "kicad_code",
        {
            "path": sch,
            "read": SCH,
            "code": "return {value:[typeof callTool,typeof process,typeof fetch,typeof require],edits:[{id:rows.symbol[0].id,value:'x'}]}",
        },
    )
    assert v["value"] == ["undefined"] * 4 and "preview" in v and "edit" not in v, v


def reverse(arm, cli, original):
    sch, pcb = project(arm)
    arm.task = "inverse"
    for p, kind in [(sch, "symbol"), (pcb, "footprint")]:
        ops = value_ops(arm.query(p, {kind: {"ref": "R*"}})[kind], kind, True)
        if p == pcb:
            (track,) = [t for t in arm.query(pcb, {"track": PCB["track"]})["track"] if t["width"] == 0.55]
            ops.extend(
                [
                    {"move": {"kind": "footprint", "ref": "LOGO*"}, "by": [-0.05, 0]},
                    {"set": {"kind": "track", "id": track["id"]}, "width": 0.6},
                    {"set": {"kind": "zone", "name": "Front ground"}, "name": ""},
                ]
            )
        resp = arm.edit(p, ops)
        assert arm.verify_edit(resp, p, len(ops))["left"] == 0, (
            p,
            str(resp.get("check"))[:450],
            str(resp.get("results"))[:390],
        )
    unique_fields(sch, pcb)
    restored = norm.norm(str(sch.parent), str(cli))
    delta = norm.diff(original, restored)
    assert not delta, delta


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("fixture", type=Path)
    ap.add_argument("--candidate-first", action="store_true")
    args = ap.parse_args()
    tmp = args.fixture.resolve()
    cfg = json.loads((tmp / "fixture.json").read_text())
    if not __debug__:
        raise RuntimeError("Enable Python assertions to verify results")
    assert str(tmp) == cfg["work"] and not (tmp / "stop").exists() and not (tmp / "started").exists()
    (tmp / "started").touch(exist_ok=False)
    rt = Path(cfg["rt"])
    cli = rt / "bin/kicad-cli"
    os.environ.update(HOME=str(tmp / "user"), KICAD_CONFIG_HOME=str(tmp / "config/kicad"))
    os.environ.pop("DISPLAY", None)
    os.environ.pop("WAYLAND_DISPLAY", None)

    def hashes():
        return {
            p.name: sha256(p.read_bytes()).hexdigest()
            for p in sorted((rt / "share/kicad/demos/stickhub").glob("StickHub.kicad_*"))
        }

    original_hashes = hashes()
    report = {"source": original_hashes, "candidate_first": args.candidate_first}
    states = []
    copper = []
    norm.num = float
    for candidate in [args.candidate_first, not args.candidate_first]:
        arm = Arm(tmp, cfg["port"], candidate)
        sch, pcb = project(arm)
        assert all(sha256((sch.parent / k).read_bytes()).hexdigest() == v for k, v in original_hashes.items())
        before = netlist(sch, cli)
        original = initial(sch, pcb, cli)
        diagnostics(arm)
        assert all(
            sha256((sch.parent / k).read_bytes()).hexdigest() == v
            for k, v in original_hashes.items()
            if k.endswith(("_sch", "_pcb"))
        )
        label = arm.folder.name
        report[label] = workflow(arm)
        print(label, report[label]["total"], flush=True)
        states.append(check(arm, cli, before))
        # Keep full zone fill vertices as well as the normalizer's area.
        board = norm.parse(pcb.read_text())
        copper.append(
            norm.bag(
                (norm.val(z, "net"), norm.val(f, "layer"), norm.pts(f))
                for z in norm.kids(board, "zone")
                for f in norm.kids(z, "filled_polygon")
            )
        )
        delta = norm.diff(expected(original, sch, pcb), states[-1])
        assert not delta, delta
        reverse(arm, cli, original)
    assert not norm.diff(*states), norm.diff(*states)
    assert copper[0] and copper[0] == copper[1]
    assert report["baseline"]["inventory"] == report["candidate"]["inventory"]
    assert hashes() == original_hashes
    report["verified"] = {
        "nets": len(before),
        "pins": sum(len(v) for _, v in before),
        "normalized_equal": True,
        "restored": True,
        "erc": 0,
        "drc": 0,
        "parity": 0,
        "edits": 32,
    }
    (tmp / "results.json").write_text(json.dumps(report, indent=2) + "\n")
    print(report["verified"])


if __name__ == "__main__":
    main()
