#!/usr/bin/env python3
"""Stdio MCP server that stands in for the Backplane hub's tools during an eval.

Only the tools are simulated; the agent under test is the real `claude` CLI. Tool names, descriptions and schemas come from the
surface under test (dumped from the hub's source), and the checks below refuse what the hub refuses, in the hub's words, so a call
that fails here fails in the product. Error texts live in the surface's `errors.json`, so they can be edited like any prompt.

usage: hubsim.py CONFIG.json   (written by run.py: {server, tools, errors, state, replies})
"""
import fnmatch, json, re, sys, time

CFG = json.load(open(sys.argv[1])) if __name__ == "__main__" else {"errors": {}}
ERR = CFG["errors"]
ST = CFG.get("state") or {}
KINDS_BOARD = {"footprint", "pad", "track", "arc", "via", "zone", "text", "shape", "net"}
KINDS_SCH = {"symbol", "wire", "label", "text", "junction", "no_connect", "sheet"}
VERBS = ("describe find move set flip add delete ipc place_board netclass rule refill route optimize place place_footprint check "
         "reload_library import_netlist page_settings title_block revert close lib_inspect lib_search pins localsym plan_check plan_apply "
         "audit nets render stackup lib_table lib_items lib_item lib_save lib_import").split()
LABELS = {"global": "GlobalLabel", "hier": "HierarchicalLabel", "hierarchical": "HierarchicalLabel"}
SETTABLE = {
    "footprint": {"ref", "value", "at", "to", "by", "rot", "locked", "fields", "footprint", "raw", "within"},
    "symbol": {"ref", "value", "at", "to", "by", "rot", "fields", "footprint", "raw", "mirror", "unit", "dnp", "in_bom", "on_board"},
    "label": {"text", "at", "to", "by", "raw", "type", "dir"},
    "track": {"from", "to", "width", "layer", "net", "raw", "locked"}, "via": {"at", "size", "drill", "net", "raw"},
    "zone": {"name", "net", "priority", "clearance", "min_width", "layers", "raw"}, "wire": {"from", "to", "raw"},
}


def sexpr(path, items):
    """The document as KiCad text: enough that a look at the file agrees with what the tool said."""
    board, out = path.endswith(".kicad_pcb"), []
    q = lambda v: json.dumps(str(v))
    xy = lambda v: " ".join(str(x) for x in v)
    for i in items:
        k = i["kind"]
        if k == "footprint":
            s = i["layer"][0]  # a flipped part takes its mask, paste, silkscreen and courtyard along
            pads = "".join(f'\n\t\t(pad "{n}" smd roundrect (at {x} 0) (size 0.9 0.95) (layers "{s}.Cu" "{s}.Mask" "{s}.Paste"))' for n, x in ((1, -0.8), (2, 0.8)))
            out.append(f'\t(footprint "Local:{i.get("value")}" (layer "{i["layer"]}") (uuid "{i["id"]}") (at {xy(i["at"])} {i.get("rot", 0)})\n\t\t(property "Reference" {q(i["ref"])} (at 0 -1.5) (layer "{s}.SilkS"))\n\t\t(property "Value" {q(i.get("value"))} (at 0 1.5) (layer "{s}.Fab")){pads}\n\t)')
        elif k == "track":
            out.append(f'\t(segment (start {xy(i["from"])}) (end {xy(i["to"])}) (width {i.get("width", 0.2)}) (layer "{i.get("layer")}") (net {q(i.get("net"))}) (uuid "{i["id"]}"))')
        elif k == "via":
            out.append(f'\t(via (at {xy(i["at"])}) (size {i.get("size")}) (drill {i.get("drill")}) (layers "F.Cu" "B.Cu") (net {q(i.get("net"))}) (uuid "{i["id"]}"))')
        elif k == "symbol":
            out.append(f'\t(symbol (lib_id {q(i.get("lib", "Local:" + str(i.get("value"))))}) (at {xy(i["at"]) if isinstance(i.get("at"), list) else i.get("at")} {i.get("rot", 0)}) (uuid "{i["id"]}")\n\t\t(property "Reference" {q(i.get("ref"))})\n\t\t(property "Value" {q(i.get("value"))})\n\t)')
        elif k == "label":
            t = {"GlobalLabel": "global_label", "HierarchicalLabel": "hierarchical_label"}.get(i.get("type"), "label")
            out.append(f'\t({t} {q(i.get("text"))} (at {i.get("at")}) (uuid "{i["id"]}"))')
        else:
            out.append(f'\t({k} {json.dumps({a: b for a, b in i.items() if a not in ("kind", "id")})} (uuid "{i["id"]}"))')
    head = '(kicad_pcb (version 20260101) (generator "pcbnew")' if board else '(kicad_sch (version 20260101) (generator "eeschema")'
    return head + "\n" + "\n".join(out) + "\n)\n"


class Refused(Exception):
    pass


def err(text, **kw):
    t = ERR[text]
    for k, v in kw.items():
        t = t.replace("{" + k + "}", str(v))
    return Refused(t)


def is_xy(v):
    return isinstance(v, list) and len(v) == 2 and all(isinstance(x, (int, float)) for x in v)


def rows_for(doc, sel, board, default):
    """The rows a selector names: a ref, a list of refs/ids, or {kind, ...match}."""
    items = doc["items"]
    if isinstance(sel, str):
        sel = [sel]
    if isinstance(sel, list):
        out = []
        for r in sel:
            hit = [i for i in items if r in (i.get("ref"), i.get("id")) or ("*" in str(r) and fnmatch.fnmatch(i.get("ref", ""), r))]
            if not hit:
                raise err("no_item", kind=default, ref=r)
            out += hit
        return out
    kind = sel.get("kind") or default
    if kind not in KINDS_BOARD | KINDS_SCH:
        raise err("unknown_kind", kind=kind)
    if kind not in (KINDS_BOARD if board else KINDS_SCH):
        raise err("wrong_doc", kind=kind, doc="board" if board else "schematic")

    def ok(i):
        for k, want in sel.items():
            if k in ("kind", "sheet", "fields", "raw", "limit"):
                continue
            if k == "near":
                at = i.get("at") or i.get("from") or [1e9, 1e9]
                if abs(at[0] - want[0]) + abs(at[1] - want[1]) > (want[2] if len(want) > 2 else 1) * 1.5:
                    return False
                continue
            have = i.get(k)
            if not any(fnmatch.fnmatch(str(have), str(w)) if isinstance(w, str) else have == w for w in (want if isinstance(want, list) and k != "at" else [want])):
                return False
        return True
    if kind == "pad":  # every part here is a two-pad one, as sexpr() writes it
        items = [{"kind": "pad", "ref": f'{i["ref"]}.{n}', "part": i["ref"], "number": str(n), "net": i.get("nets", ["", ""])[n - 1], "at": [i["at"][0] + dx, i["at"][1]], "layer": i["layer"]}
                 for i in items if i["kind"] == "footprint" for n, dx in ((1, -0.8), (2, 0.8))]
        sel = {**sel, **({"ref": [f"{r}.*" if "." not in r else r for r in ([sel["ref"]] if isinstance(sel["ref"], str) else sel["ref"])]} if sel.get("ref") else {})}
    return [i for i in items if i["kind"] == kind and ok(i)]


def kicad_edit(a):
    path, ops = a.get("path"), a.get("ops")
    if isinstance(ops, str):
        try:
            ops = json.loads(ops)
        except ValueError:
            pass
    if not path:
        if ops and all("describe" in o for o in ops):
            return {"results": [describe(o["describe"]) for o in ops], "served_by": None}
        raise err("no_path")
    docs = ST.setdefault("kicad", {})
    if path not in docs:
        if not a.get("create"):
            raise err("no_doc", path=path)
        docs[path] = {"items": []}
        if not ops:
            return {"results": [], "created": [path], "saved": path, "check": {"new": [], "left": 0}}
    doc, board = docs[path], path.endswith(".kicad_pcb")
    if not isinstance(ops, list) or not ops:
        raise err("ops_list")
    before, results = json.dumps(doc), []
    try:
        for n, op in enumerate(ops, 1):
            verb = next((v for v in VERBS if v in op), None)
            if not verb:
                raise err("no_verb", n=n, got=", ".join(f"`{k}`" for k in op), all=", ".join(VERBS))
            try:
                results.append(run_op(doc, board, verb, op))
            except Refused as e:
                raise Refused(f"op {n} ({verb}): {e}. Nothing was saved; this call's item changes were dropped.")
    except Refused:
        docs[path] = json.loads(before)
        raise
    if a.get("save") is False:
        return {"results": results, "saved": False, "not_saved": "save: false", "served_by": "headless"}
    if json.dumps(doc) != before or a.get("create"):
        try:
            open(path, "w").write(sexpr(path, doc["items"]))
        except OSError:
            pass
    return {"results": results, "saved": path, "check": {"new": [], "left": 0, "gone": 0}, "served_by": "headless", "shown": True}


def describe(what):
    said = CFG.get("describe") or {}
    w = "" if what is True else str(what)
    if w in said or w.split(".")[0] in said:
        return said.get(w) or said[w.split(".")[0]]
    if what is True or what == "":
        return {"stages": {"edit": VERBS}, "note": "{describe: \"<op>\"} gives one op's keys"}
    docs = {"flip": {"op": "flip", "does": "Flip footprints to the other side of the board.", "takes": "refs or {kind: \"footprint\", ...match}", "example": {"flip": ["C5", "C6"]}},
            "rule": {"op": "rule", "fields": {"name": "text", "condition": "text", "constraints": "[{type, min|opt|max}]", "layer": "text", "severity": "text"},
                     "example": {"rule": {"name": "hv", "condition": "A.NetClass == 'HV'", "constraints": [{"type": "clearance", "min": 0.5}]}}},
            "delete": {"op": "delete", "takes": "ids or {kind, ...match}: a kind alone is refused; to take every item of a kind, match a key with \"*\"", "example": {"delete": {"kind": "track", "net": "*"}}},
            "find": {"op": "find", "takes": "{kind, ...match}", "kinds": sorted(KINDS_BOARD | KINDS_SCH)},
            "add": {"op": "add", "takes": "a list of {track|via|zone|shape|text|wire|label|junction|no_connect|symbol|sheet: ...}; no_connect and junction are [x, y] in mm; power rails are symbols of the power library"}}
    w = str(what).split(".")[0]
    return docs.get(w, {"op": what, "note": "see the tool description"} if w in VERBS else {"error": f"describe knows no `{what}`. Ops: {', '.join(VERBS)}"})


def run_op(doc, board, verb, op):
    v, default = op[verb], "footprint" if board else "symbol"
    if verb == "find":
        got = rows_for(doc, v, board, default)
        return {"find": got}
    if verb in ("move", "set"):
        rows = rows_for(doc, v, board, default)
        if not rows:
            raise err("no_match", sel=json.dumps(v))
        keys = {k: x for k, x in op.items() if k not in (verb, "optional")}
        side = next((k for k in ("side", "layer") if k in keys), None)
        if side and rows[0]["kind"] == "footprint":
            if verb == "move":  # the hub's own describe offered it here, and the hub refused it
                raise err("not_settable_side", verb=verb) if "not_settable_side" in ERR else err("not_settable", kind="footprint", key=side)
            if len(op) != 2:
                raise Refused("flip or set the side in its own op")
            to = str(keys[side]).lower()
            if to not in ("front", "top", "f.cu", "bl_f_cu", "back", "bottom", "b.cu", "bl_b_cu"):
                raise Refused("footprint side must be front (F.Cu) or back (B.Cu)")
            for r in rows:
                r["layer"] = "B.Cu" if to[:3] in ("bac", "bot", "b.c", "bl_") and to != "bl_f_cu" else "F.Cu"
            return {verb: [r["ref"] for r in rows]}
        for r in rows:
            for k, x in keys.items():
                if k == "sheet" and not board:
                    continue
                if k not in SETTABLE.get(r["kind"], set()):
                    raise err("not_settable", kind=r["kind"], key=k)
                if k in ("to", "at") and r["kind"] not in ("track", "wire"):
                    if not is_xy(x):
                        raise Refused(f"{k} is [x, y] in mm")
                    r["at"] = x
                elif k == "by":
                    r["at"] = [r["at"][0] + x[0], r["at"][1] + x[1]]
                elif k == "raw":
                    raise err("bad_raw")
                else:
                    r[k] = x
        return {verb: [r.get("ref") or r.get("id") for r in rows]}
    if verb == "flip":
        if not board:
            raise Refused("flip applies only to PCB footprints")
        if len(op) != 1:
            raise Refused("flip or set the side in its own op")
        rows = rows_for(doc, v, board, default)
        for r in rows:
            r["layer"] = "B.Cu" if r.get("layer") == "F.Cu" else "F.Cu"
        return {"flip": [{"ref": r["ref"], "layer": r["layer"]} for r in rows]}
    if verb == "delete":
        if isinstance(v, dict) and not [k for k in v if k not in ("kind", "sheet", "optional", "limit")]:
            raise err("delete_kind", kind=v.get("kind") or default)
        rows = rows_for(doc, {k: x for k, x in v.items() if k != "optional"} if isinstance(v, dict) else v, board, default)
        if not rows and not (op.get("optional") or (isinstance(v, dict) and v.get("optional"))):
            raise err("no_match", sel=json.dumps(v))
        doc["items"] = [i for i in doc["items"] if i not in rows]
        return {"deleted": len(rows)}
    if verb == "add":
        out = []
        for it in v if isinstance(v, list) else [v]:
            k = next((k for k in it if k in KINDS_BOARD | KINDS_SCH and k not in ("net", "pad", "footprint")), None)
            if k is None:
                raise err("cannot_add", kind=next(iter(it), ""))
            x = it[k]
            if k in ("no_connect", "junction") and not is_xy(x) and not isinstance(x, str):
                raise err("xy_item", kind=k)
            if k == "wire" and not isinstance(x, list):
                raise err("wire_list")
            row = dict(x) if isinstance(x, dict) else {"at": x}
            row.update(kind=k, id=f"n{len(doc['items']) + 1}")
            if k == "label":  # a row says the item's own type
                row["type"] = LABELS.get(row.get("type"), "LocalLabel")
            doc["items"].append(row)
            out.append({"added": k, "id": row["id"], **({"ref": row["ref"]} if "ref" in row else {})})
        return {"add": out}
    if verb == "rule":
        if not isinstance(v, dict) or not v.get("name"):
            raise Refused("rule.name")
        if "remove" not in v:
            c = v.get("constraints")
            if not isinstance(c, list) or not c or not all(isinstance(i, dict) for i in c):
                raise err("rule_constraints")
            if not all(i.get("type") and set(i) & {"min", "opt", "max"} for i in c):
                raise Refused("a constraint's type, e.g. clearance")
            if not all(isinstance(i.get(k), (int, float)) for i in c for k in ("min", "opt", "max") if k in i):
                raise Refused("a constraint's min, opt and max are numbers (mm)")
        doc.setdefault("rules", []).append(v)
        return {"rule": v["name"]}
    if verb == "netclass" and not (isinstance(v, dict) and v.get("name")):
        raise Refused("netclass.name")
    if verb == "describe":
        return describe(v)
    if verb in ("audit",):
        return {"audit": "AUDIT CLEAN"}
    if verb == "place_footprint" and not all(":" in str((i or {}).get("lib", "")) for i in (v if isinstance(v, list) else [v])):
        raise Refused("place_footprint.lib is \"Library:Footprint\"")
    if verb in ("place",):
        return {"place": {k: {"placed": True} for k in v}}
    return {verb: "ok"}


def wake_on(a):
    kind = a.get("kind")
    if kind not in ("thread", "work", "pr", "file"):
        raise Refused("kind must be thread, work, pr or file" if "wake_kind" not in ERR else ERR["wake_kind"])
    if kind != "thread":
        raise err("wake_unserved", kind=kind)
    return {"id": "w-1", "kind": kind, "target": a.get("target"), "events": ["ended", "ask"], "once": True}


def lock_acquire(a):
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", a.get("name") or ""):
        raise err("lock_name", slug=re.sub(r"[^A-Za-z0-9_-]+", "-", a.get("name") or "").strip("-")[:64])
    ST.setdefault("held", []).append(a["name"])
    return {"held": True, "name": a["name"], "position": 0}


def page(key, rows, a):
    """The hub's list pages (agents/mcp/page.rs): `limit` rows from `offset`, 12 KiB of them at most."""
    start, out, left = int(a.get("offset") or 0), [], 12 * 1024 - 256
    for r in rows[start:][:max(1, min(100, int(a.get("limit") or 40)))]:
        left -= len(json.dumps(r, separators=(",", ":"))) + 1
        if left < 0:
            break
        out.append(r)
    end = start + len(out)
    return {key: out, "total": len(rows), **({"nextOffset": end} if end < len(rows) else {})}


def lock_list(a):
    schema = next((t for t in CFG["tools"] if t["name"] == "lock_list"), {}).get("inputSchema", {}).get("properties") or {}
    live = [{"name": "land", "holder": {"thread": "t1790000001-11", "note": "landing feat/2417", "since": int(time.time()) - 40}, "waiters": [{"thread": "t1790000002-12"}]},
            {"name": "mac-heavy", "holder": {"thread": "t1790000003-13", "note": "iOS archive", "since": int(time.time()) - 1500}, "waiters": []}]
    dead = [{"name": f"file-{i:016x}", "holder": None, "waiters": [], "ready": False, "note": "claim released " + "x" * 120} for i in range(2900)]
    if schema:  # a hub that filters: held or waited for; free ones when `query`, `name` or includeIdle asks for them, in pages
        q, name = (a.get("query") or "").lower(), a.get("name")
        rows = [x for x in live + (dead if q or name or a.get("includeIdle") else []) if (x["name"] == name if name else q in x["name"].lower())]
        return page("locks", rows, a)
    return {"locks": dead[:1700] + live + dead[1700:]}


def thread_list(a):
    schema = next((t for t in CFG["tools"] if t["name"] == "thread_list"), {}).get("inputSchema", {}).get("properties") or {}
    live = [{"id": "t1790000001-11", "title": "JLC EDA import", "provider": "claude", "model": "opus", "turn": "running", "phase": "running"},
            {"id": "t1790000004-14", "title": "Fix pane edit focus", "provider": "codex", "model": "gpt-6.3-astra", "turn": "ended", "phase": "monitoring"}]
    old = [{"id": f"t17{i:08d}-{i}", "title": f"Settled thread {i} " + "about some earlier piece of work " * 4, "provider": "claude", "model": "opus", "turn": "ended", "phase": "complete", "settled": True} for i in range(1500)]
    if "limit" in schema:
        q, turn = (a.get("query") or "").lower(), a.get("turn")
        rows = [r for r in live + old if (q in r["title"].lower() or q in r["id"]) and turn in (None, "", r["turn"])]
        shown = rows if a.get("settled") else [r for r in rows if not r.get("settled")]
        return {**page("threads", shown, a), **({"hidden": len(rows) - len(shown)} if len(rows) > len(shown) else {})}
    return {"threads": live + old}


def told_check(a):
    if not (a.get("key") or a.get("text")):
        raise err("told_check")
    return {"told": False, "matches": []}


def mail_dispose(a):
    m = ST.setdefault("mail", {"current": ""})
    keys, cur = set(a), m.get("current", "")
    bad = keys - {"input", "mode", "reason", "text"} or a.get("mode") not in ("done", "defer", "reply") or not a.get("reason")
    if a.get("input") in m.get("escalated", []) and not bad and "mail_already" in ERR:
        return {"ok": True, "input": a["input"], "note": ERR["mail_already"]}
    if bad and "mail_fields" in ERR and a.get("input") == cur:
        raise err("mail_fields", got=", ".join(sorted(keys)))
    if bad or a.get("input") != cur or not cur:
        raise Refused(json.dumps({"error": ERR["mail_dispose"], "current_input": cur, "bound_input": m.get("bound", cur)}))
    m["current"] = ""
    return {"ok": True, "input": a["input"], "mode": a["mode"], "next": ""}


def escalate(a):
    m = ST.setdefault("mail", {"current": ""})
    if a.get("to") not in ("bot", "person") or not a.get("input") or a.get("input") != m.get("current"):
        raise err("escalate_input")
    m.setdefault("escalated", []).append(a["input"])
    m["current"] = ""  # the hub settles the input with the escalation: nothing is left to dispose
    r = {"ok": True, "to": a["to"], "key": a.get("key", "")}
    if "escalate_note" in ERR:
        r["note"] = ERR["escalate_note"]
    return r


def harness_guide(a):
    g = CFG.get("guide", {}).get(a.get("topic"))
    return {"guide": g} if g else {"guide": f"No more on {a.get('topic')} than the prompt has."}


HANDLERS = {f.__name__: f for f in (harness_guide, kicad_edit, wake_on, lock_acquire, lock_list, thread_list, told_check, mail_dispose, escalate)}
DEFAULTS = {
    "ask_user": {"asked": True, "note": "The card is shown. End your turn: the answer wakes this thread."},
    "work_run": {"id": "wk-1", "state": "running", "note": "You are woken with the exit code and the end of the output when it ends."},
    "work_watch": {"id": "wk-2", "state": "watching"}, "lock_release": {"released": True}, "viewer_show": {"shown": True},
}
COUNT = {}


def call(name, a):
    COUNT[name] = COUNT.get(name, 0) + 1
    for r in CFG.get("replies", []):
        if r["tool"] == name and re.search(r.get("match", ""), json.dumps(a)) and COUNT[name] >= r.get("from", 1):
            return r["reply"], bool(r.get("error"))
    try:
        return (HANDLERS[name](a) if name in HANDLERS else DEFAULTS.get(name, {"note": "nothing to report"})), False
    except Refused as e:
        s = str(e)
        return (json.loads(s) if s.startswith("{") else {"error": s}), True
    except Exception as e:  # a shape this stub does not know: refused, as the hub would, and marked so the run can be told apart
        return {"error": f"bad arguments ({type(e).__name__}: {e})", "stub": True}, True


def main():
    for line in sys.stdin:
        try:
            q = json.loads(line)
        except ValueError:
            continue
        m, i = q.get("method"), q.get("id")
        if i is None:
            continue
        if m == "initialize":
            r = {"protocolVersion": q["params"].get("protocolVersion", "2025-06-18"), "capabilities": {"tools": {}},
                 "serverInfo": {"name": CFG["server"], "version": "1"}, "instructions": CFG.get("instructions", "")}
        elif m == "tools/list":
            r = {"tools": CFG["tools"]}
        elif m == "tools/call":
            p = q["params"]
            val, bad = call(p["name"], p.get("arguments") or {})
            r = {"content": [{"type": "text", "text": val if isinstance(val, str) else json.dumps(val)}], "isError": bad}
        else:
            r = {}
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": i, "result": r}) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
