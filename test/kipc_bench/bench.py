#!/usr/bin/env python3
"""The KiCad-IPC token benchmark (docs/kicad-ipc-bench.md), on a hub started by hub.mjs with WORK:
  bench.py ref WORK                              the reference result of every task (its oracle, no model), kept in WORK/ref
  bench.py e2e WORK                              every task as one kicad_edit call (edit_e2e.py, no model) must give the reference result
  bench.py run WORK VARIANT [--tasks a,b] [--runs N] [--par N]   real turns; one line per run in WORK/results.jsonl
  bench.py table WORK [VARIANT ...]              per task and variant: passes, tokens, tool calls, seconds (medians)"""
import concurrent.futures, json, os, shutil, statistics, subprocess, sys, time
HERE = os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, HERE)
import norm
TASKS = json.load(open(os.environ.get("KIPC_BENCH_TASKS", HERE + "/tasks.json")))  # tasks2.json: the design tasks, checked by rules (checks.py)
def env(work): return json.load(open(work + "/bench.json"))
def turn(work, d, text, ms=int(os.environ.get("KIPC_BENCH_TURN_MS", "600000"))):  # a turn that hangs is a failed run, never a stalled benchmark
    r = subprocess.run(["bun", HERE + "/turn.mjs", work, d, text], capture_output=True, text=True, env={**os.environ, "TURN_MS": str(ms)})
    try: return json.loads(r.stdout.strip().splitlines()[-1])
    except Exception: return {"state": "driver-failed", "err": (r.stdout + r.stderr)[-300:]}
def fresh(work, name, fixture):
    d = f"{work}/runs/{name}"; shutil.rmtree(d, ignore_errors=True); shutil.copytree(f"{env(work)['fixtures']}/{fixture}", d); return d
# what a provider charges per million tokens (input, cached input, output), for a CLI that does not say its cost itself: xAI's list price
# for requests under 200k prompt tokens (docs.x.ai/docs/models, read 2026-11-16)
PRICE = {"grok-4.7": (2.00, 0.50, 6.00), "grok-4.6": (2.00, 0.50, 6.00), "grok-4.5": (2.00, 0.30, 6.00)}
def usage_acp(log):
    """Grok's turn from its ACP lines (the `grok` wrapper's log): tool calls by title, tokens from the prompt's answer (the whole turn's), the
    cost at the list price."""
    o = {"tools": {}, "calls": 0, "tool_result_chars": 0}; seen = set()
    for l in open(log):
        try: _, j = l.split("\t", 1); j = json.loads(j)
        except ValueError: continue
        m = j.get("msg"); m = m if isinstance(m, dict) else {}
        u = (m.get("params") or {}).get("update") or {}
        if j.get("dir") == "from" and u.get("sessionUpdate") == "tool_call" and u.get("toolCallId") not in seen:
            seen.add(u.get("toolCallId")); raw = u.get("rawInput") or {}; n = str(u.get("title") or u.get("kind") or "tool")
            n = "kicad_edit" if "kicad_edit" in n else "kicad_ipc" if "kicad_ipc" in n else n.split(" ")[0].split("(")[0][:24]
            o["tools"][n] = o["tools"].get(n, 0) + 1; o["calls"] += 1
        if j.get("dir") == "from" and u.get("sessionUpdate") == "tool_call_update": o["tool_result_chars"] += len(json.dumps(u.get("content") or u.get("rawOutput") or ""))
        r = m.get("result") if j.get("dir") == "from" and m.get("id") == 3 else None
        if isinstance(r, dict):
            meta = r.get("_meta") or {}; us = r.get("usage") or meta.get("usage") or {}; g = lambda *ks: next((us[k] for k in ks if isinstance(us.get(k), (int, float))), 0)
            inp, cached, outp = g("inputTokens"), g("cachedReadTokens"), g("outputTokens"); model = meta.get("modelId") or ""
            pi, pc, po = PRICE.get(model, PRICE["grok-4.7"])
            o.update(input=inp - cached, cache_write=0, cache_read=cached, output=outp, context=inp, cost=((inp - cached) * pi + cached * pc + outp * po) / 1e6, api_turns=0, models=[model], is_error=r.get("stopReason") not in (None, "end_turn"), stop=r.get("stopReason"))
    return o
def agy_tool(u):
    """an Antigravity tool step's name: the MCP tool it called (kicad_ipc with its command), else agy's own tool"""
    info = u.get("tool_info") or {}; p = info.get("parameters") or {}; n = str(p.get("ToolName") or u.get("tool_name") or info.get("name") or "tool")
    n = n.rsplit("__", 1)[-1]
    if n == "kicad_ipc":
        a = p.get("Arguments") or p.get("arguments") or {}
        if isinstance(a, str):
            try: a = json.loads(a)
            except ValueError: a = {}
        n = "kicad_ipc:" + str(a.get("type", "")).rsplit(".", 1)[-1]
    return n[:40]
def usage_agy(log):
    """Antigravity's turn from its print-mode lines (the `agy` wrapper's log): a tool call per tool step, tokens from the `result` line (the whole
    turn's, the sum of its requests; input_tokens are the ones not read from the cache). The person's sign-in is not billed by the token: cost 0."""
    o = {"tools": {}, "calls": 0, "tool_result_chars": 0}; seen = set()
    for l in open(log):
        try: _, j = l.split("\t", 1); j = json.loads(j)
        except ValueError: continue
        e = j.get("ev"); e = e if isinstance(e, dict) else {}
        if j.get("agy") != "from": continue
        u = e.get("step_update") or {}
        if e.get("event") == "step_update" and u.get("step_type") == "tool":
            if u.get("step_index") not in seen and u.get("state") == "ACTIVE":
                seen.add(u.get("step_index")); n = agy_tool(u); o["tools"][n] = o["tools"].get(n, 0) + 1; o["calls"] += 1
            if u.get("state") == "DONE": o["tool_result_chars"] += len(json.dumps((u.get("tool_info") or {}).get("result") or u.get("output") or ""))
        if e.get("event") == "result":
            r = e.get("result") or {}; us = r.get("usage") or {}; g = lambda k: us.get(k) if isinstance(us.get(k), (int, float)) else 0
            inp, cached = g("input_tokens"), g("cache_read_tokens")
            o.update(input=inp, cache_write=0, cache_read=cached, output=g("output_tokens"), thinking=g("thinking_tokens"), context=inp + cached, cost=0, api_turns=0,
                models=[str(r.get("model") or os.environ.get("KIPC_BENCH_THREAD_MODEL") or "")], is_error=r.get("status") != "SUCCESS", stop=r.get("status"), raw_usage=us)
    return o
def usage(log):
    first = open(log).readline()
    if '"dir": "' in first: return usage_acp(log)
    if '"agy": "' in first: return usage_agy(log)
    """Tokens, tool calls and time from the CLI's stream: its `result` line's totals, and each tool call by name."""
    o = {"tools": {}, "calls": 0, "tool_result_chars": 0}; seen = set()
    for l in open(log):
        try: t, j = l.split("\t", 1); j = json.loads(j)
        except ValueError: continue
        if j.get("type") == "assistant":
            for b in j["message"].get("content", []):
                if b.get("type") == "tool_use" and b["id"] not in seen:
                    seen.add(b["id"]); n = b["name"]
                    if n == "mcp__backplane__kicad_ipc": n = "kicad_ipc:" + str(b["input"].get("type", "")).rsplit(".", 1)[-1]
                    o["tools"][n] = o["tools"].get(n, 0) + 1; o["calls"] += 1
        if j.get("type") == "user":
            c = j["message"].get("content", [])
            for b in c if isinstance(c, list) else []:
                if b.get("type") == "tool_result": o["tool_result_chars"] += len(json.dumps(b.get("content", "")))
        if j.get("type") == "result":
            u = j.get("usage", {}); o.update(input=u.get("input_tokens", 0), cache_write=u.get("cache_creation_input_tokens", 0), cache_read=u.get("cache_read_input_tokens", 0), output=u.get("output_tokens", 0),
                cost=j.get("total_cost_usd", 0), api_turns=j.get("num_turns", 0), cli_ms=j.get("duration_ms", 0), api_ms=j.get("duration_api_ms", 0), is_error=j.get("is_error", False), models=sorted(j.get("modelUsage", {}).keys()))
            o["context"] = o["input"] + o["cache_write"] + o["cache_read"]
    return o
def one(work, variant, task, n):
    name = f"{variant}-{task['id']}-{n}"; d = fresh(work, name, task["fixture"]); t0 = time.time()
    log = f"{work}/out/{name}.jsonl"
    if os.path.exists(log): os.remove(log)
    r = turn(work, d, task["prompt"])
    o = {"variant": variant, "task": task["id"], "run": n, "state": r.get("state"), "wall_s": round(time.time() - t0, 1), "at": int(t0)}
    if os.path.exists(log): o.update(usage(log))
    if "check" in task:
        import checks; df = checks.check(task["check"], d, env(work)["fixtures"], env(work)["cli"])
    else: df = norm.diff(json.load(open(f"{work}/ref/{task['id']}.json")), norm.norm(d, env(work)["cli"]))
    o["pass"] = not df and r.get("state") == "completed"; o["diff"] = df[:6]
    # KIPC_BENCH_SEAL: a finished run's folder is closed (mode 0), so a later run of an agent that searches the disk for an answer (Grok greps
    # its way round the benchmark's own folders) does not find this one's board; chmod it back to score or look at it
    if os.environ.get("KIPC_BENCH_SEAL"): os.chmod(d, 0)
    open(work + "/results.jsonl", "a").write(json.dumps(o) + "\n")
    print(f"{name}: {'PASS' if o['pass'] else 'FAIL'} ctx={o.get('context')} out={o.get('output')} calls={o.get('calls')} wall={o['wall_s']}s ${o.get('cost', 0):.2f} {o['diff'][:2] if df else ''}", flush=True)
    return o
def med(xs): return statistics.median(xs) if xs else 0
def main():
    cmd, work = sys.argv[1], sys.argv[2]; a = sys.argv[3:]
    opt = lambda k, d: a[a.index(k) + 1] if k in a else d
    tasks = [t for t in TASKS if opt("--tasks", "") in ("", None) or t["id"] in opt("--tasks", "").split(",")]
    if cmd == "ref":
        os.makedirs(work + "/ref", exist_ok=True)
        for t in tasks:
            d = fresh(work, "ref-" + t["id"], t["fixture"]); r = turn(work, d, f"ORACLE {HERE}/oracles/{t.get('oracle', t['id'])}.py", 120000)
            n = norm.norm(d, env(work)["cli"]); json.dump(n, open(f"{work}/ref/{t['id']}.json", "w"))
            base = norm.diff(norm.norm(f"{env(work)['fixtures']}/{t['fixture']}", env(work)["cli"]), n)
            print(t["id"], r.get("state"), open(f"{work}/out/ref-{t['id']}.oracle.log").read().strip().splitlines()[-1:], "| vs fixture:", len(base), "differences", base[:3], flush=True)
    elif cmd == "create":  # kicad_edit's create and new sheets against a real KiCad (create_e2e.py): a new project from an empty folder
        d = f"{work}/runs/create-new"; shutil.rmtree(d, ignore_errors=True); os.makedirs(d)
        # (a hub's first turn can start before it has found its agent, and then never reaches the oracle: asked once more)
        lf = f"{work}/out/create-new.oracle.log"; r = turn(work, d, f"ORACLE {HERE}/create_e2e.py", 60000)
        if not os.path.exists(lf): r = turn(work, d, f"ORACLE {HERE}/create_e2e.py", 300000)
        if not os.path.exists(lf): print("no oracle log; the turn:", r, flush=True); sys.exit(1)
        log = open(lf).read().strip()
        print(log, flush=True); print("turn:", r.get("state"), flush=True)
        sys.exit(0 if log.splitlines()[-1:] and log.splitlines()[-1].startswith("PASS") else 1)
    elif cmd == "e2e":  # kicad_edit against a real KiCad: each task as one call must give the reference result
        bad = 0
        for t in tasks:
            d = fresh(work, "e2e-" + t["id"], t["fixture"]); r = turn(work, d, f"ORACLE {HERE}/edit_e2e.py", 300000)
            if "check" in t: import checks; df = checks.check(t["check"], d, env(work)["fixtures"], env(work)["cli"])
            else: df = norm.diff(json.load(open(f"{work}/ref/{t['id']}.json")), norm.norm(d, env(work)["cli"]))
            if "misspelt field refused" not in open(f"{work}/out/e2e-{t['id']}.oracle.log").read(): df.append("kicad_ipc took a misspelt field")
            bad += bool(df)
            print(t["id"], "same as the reference" if not df else df[:4], "|", open(f"{work}/out/e2e-{t['id']}.oracle.log").read().strip()[-400:].replace("\n", " | "), flush=True)
        sys.exit(1 if bad else 0)
    elif cmd == "run":
        variant = a[0]; runs = int(opt("--runs", "3")); par = int(opt("--par", "2"))
        first = int(os.environ.get("KIPC_BENCH_FIRST", "1")); jobs = [(t, n) for n in range(first, first + runs) for t in tasks]  # KIPC_BENCH_FIRST: more runs of a variant later, numbered on
        with concurrent.futures.ThreadPoolExecutor(par) as ex: list(ex.map(lambda j: one(work, variant, j[0], j[1]), jobs))
    elif cmd == "table":
        rs = [json.loads(l) for l in open(work + "/results.jsonl")]; vs = a or sorted({r["variant"] for r in rs}, key=lambda v: min(r["at"] for r in rs if r["variant"] == v))
        print("| task | variant | pass | context tok | output tok | tool calls | wall s | cost $ |\n|---|---|---|---|---|---|---|---|")
        tot = {v: [0, 0, 0, 0, 0, 0, 0] for v in vs}
        for t in TASKS:
            for v in vs:
                x = [r for r in rs if r["variant"] == v and r["task"] == t["id"] and "context" in r]
                if not x: continue
                row = [med([r["context"] for r in x]), med([r["output"] for r in x]), med([r["calls"] for r in x]), med([r["wall_s"] for r in x]), med([r["cost"] for r in x])]
                print(f"| {t['id']} | {v} | {sum(r['pass'] for r in x)}/{len(x)} | {row[0]:,.0f} | {row[1]:,.0f} | {row[2]:.0f} | {row[3]:.0f} | {row[4]:.2f} |")
                for i, c in enumerate(row): tot[v][i] += c
                tot[v][5] += sum(r["pass"] for r in x); tot[v][6] += len(x)
        for v in vs: c = tot[v]; print(f"| **all (sum of medians)** | {v} | {c[5]}/{c[6]} | {c[0]:,.0f} | {c[1]:,.0f} | {c[2]:.0f} | {c[3]:.0f} | {c[4]:.2f} |")
main()
