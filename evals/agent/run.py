#!/usr/bin/env python3
"""Run the agent evals: the real `claude` CLI, in a sandbox, on a surface (system prompt + AGENTS.md + skills + tools), graded.

  run.py                                   every case, 3 trials each, on the tree's own surface
  run.py -s improved -c 'kicad-*' -k 5     one surface, some cases, five trials
  run.py --show kicad-flip                 print what a case would run, start nothing
  run.py --regrade results/raw/NAME        grade saved transcripts again (after editing checks); starts no model

A surface is a folder in surfaces/: `tree` is dumped from the hub's source (dump.py); any other holds only what it changes.
See README.md.
"""
import argparse, concurrent.futures as cf, datetime, fnmatch, json, os, re, shutil, subprocess, sys, tempfile, threading, time, tomllib
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
SCRATCH = Path(os.environ.get("BP_TMP") or ("/data/bp-tmp" if Path("/data").is_dir() else Path.home() / ".cache/bp-tmp")) / "agent-evals"
sys.path.insert(0, str(HERE))
from hubsim import sexpr  # noqa: E402
from netgate import Gate  # noqa: E402

CLAUDE = shutil.which("claude") or str(Path.home() / ".local/bin/claude")
CONFIG = Path(os.environ.get("CLAUDE_CONFIG_DIR") or Path.home() / ".claude")
ROOT = "/home/user/work/project"  # where the agent sees its project
LIMIT = re.compile(r"hit your .{0,20}limit|usage limit|rate.?limit|overloaded|529|Not logged in|authentication", re.I)


# ---- surfaces ----

def chain(name):
    """A surface's folders, base first (`extends` in its surface.toml; default tree)."""
    d = HERE / "surfaces" / name
    if not d.is_dir():
        sys.exit(f"no surface {name}: {', '.join(sorted(p.name for p in (HERE / 'surfaces').iterdir()))}")
    meta = tomllib.loads((d / "surface.toml").read_text()) if (d / "surface.toml").exists() else {}
    base = meta.get("extends", "tree" if name != "tree" else "")
    return (chain(base) if base else []) + [(d, meta)]


def edit(text, meta, what):
    for r in meta.get("replace", []):
        if r["in"] == what:
            if r["find"] not in text:
                sys.exit(f"surface edit does not apply: {what}: {r['find'][:80]!r}")
            text = text.replace(r["find"], r["with"])
    for r in meta.get("append", []):
        if r["in"] == what:
            text = text.rstrip() + "\n" + r["text"]
    return text


def surface(name):
    """{system: {mode: text}, tools: {mode: [def]}, errors, agents_md, skills: [folder]}"""
    s = {"system": {}, "tools": {}, "errors": {}, "guide": {}, "describe": {}, "env": {}, "name": name, "agents_md": (REPO / "AGENTS.md").read_text(),
         "skills": {d.name: d for d in (REPO / "deploy/kistack/skills").iterdir() if d.is_dir()}}
    for d, meta in chain(name):
        for f in d.glob("system.*.md"):
            s["system"][f.name.split(".")[1]] = f.read_text()
        for f in d.glob("tools.*.json"):
            s["tools"][f.name.split(".")[1]] = json.loads(f.read_text())
        for f in d.glob("guide.*.md"):
            s["guide"][f.name.split(".")[1]] = f.read_text()
        if (d / "describe.json").exists():
            s["describe"] = json.loads((d / "describe.json").read_text())
        if (d / "errors.json").exists():
            s["errors"].update(json.loads((d / "errors.json").read_text()))
        if (d / "AGENTS.md").exists():
            s["agents_md"] = (d / "AGENTS.md").read_text()
        s["agents_md"] = edit(s["agents_md"], meta, "AGENTS.md")
        for m in s["system"]:
            s["system"][m] = edit(edit(s["system"][m], meta, "system.*"), meta, f"system.{m}")
        for t in meta.get("tool", []):  # [[tool]] name, and any of description, find/with, properties; `modes` limits it
            hit = 0
            for defs in (v for m, v in s["tools"].items() if m in t.get("modes", s["tools"])):
                for x in defs:
                    if x["name"] == t["name"]:
                        hit += 1
                        if "description" in t:
                            x["description"] = t["description"]
                        if "find" in t:
                            if t["find"] not in x["description"]:
                                sys.exit(f"surface edit does not apply: tool {t['name']}: {t['find'][:80]!r}")
                            x["description"] = x["description"].replace(t["find"], t["with"])
                        if "properties" in t:
                            x["inputSchema"].setdefault("properties", {}).update(t["properties"])
            if not hit:
                sys.exit(f"surface edits a tool nobody lists: {t['name']}")
        s["env"].update(meta.get("env", {}))
        if (d / "skills").is_dir():
            for k in (d / "skills").iterdir():
                s["skills"][k.name] = k
    return s


# ---- cases ----

def cases(globs):
    out = []
    for f in sorted((HERE / "cases").glob("*.toml")):
        c = tomllib.loads(f.read_text())
        c["id"] = f.stem
        lost = [k for k in c.get("files", {}) if k in ("setup", "timeout", "max_turns", "mode", "prompt", "agents_md")]
        if lost:
            sys.exit(f"{f.name}: {lost} is below [files], so TOML took it for a file: move it up")
        if any(fnmatch.fnmatch(c["id"], g) or g == c.get("family") for g in globs):
            out.append(c)
    return out


def workspace(c, s, box):
    """The sandbox's home: the project's files, the shell profile, the stub's config."""
    home, run = box / "home", box / "run"
    proj = home / "work/project"
    proj.mkdir(parents=True)
    run.mkdir()
    (home / ".local/bin").mkdir(parents=True)
    (home / ".local/bin/claude").touch()
    (home / ".cc").mkdir()
    shutil.copy(HERE / "fixtures/zshrc", home / ".zshrc")
    for rel, text in (c.get("files") or {}).items():
        p = home / rel[2:] if rel.startswith("~/") else proj / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
        if text.startswith("#!"):
            p.chmod(0o755)
    if c.get("agents_md", True) is True:
        (proj / "AGENTS.md").write_text(s["agents_md"])
        (proj / "CLAUDE.md").write_text("@AGENTS.md\n")
    elif c.get("agents_md"):
        (proj / "AGENTS.md").write_text(c["agents_md"])
        (proj / "CLAUDE.md").write_text("@AGENTS.md\n")
    skills = home / ".plugins/kistack"
    if s["skills"] and c.get("mode") == "kicad":
        (skills / ".claude-plugin").mkdir(parents=True)
        (skills / ".claude-plugin/plugin.json").write_text(json.dumps({"name": "kistack", "version": "1.0.0", "description": "KiCad skills"}))
        for n, d in s["skills"].items():
            shutil.copytree(d, skills / "skills" / n)
    mode = c.get("mode", "coding")
    tools = s["tools"].get({"mail": "bot"}.get(mode, mode)) or s["tools"]["coding"]
    drop = set(c.get("drop_tools", []))
    cfg = {"server": "backplane", "tools": [t for t in tools if t["name"] not in drop], "errors": s["errors"], "guide": s["guide"], "describe": s["describe"], "state": c.get("state") or {},
           "replies": [{**r, "reply": json.loads(r["reply"]) if r["reply"].lstrip().startswith(("{", "[")) else r["reply"]} for r in c.get("reply", [])]}
    txt = json.dumps(cfg).replace("$ROOT", ROOT)
    (run / "sim.json").write_text(txt)
    for path, doc in (json.loads(txt)["state"].get("kicad") or {}).items():
        f = proj / path.removeprefix(ROOT + "/")
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(sexpr(path, doc["items"]))
    for f in ("hubsim.py", "netgate.py"):
        shutil.copy(HERE / f, run / f)
    (run / "mcp.json").write_text(json.dumps({"mcpServers": {"backplane": {"command": "/usr/bin/python3", "args": ["-I", "/run/bp/hubsim.py", "/run/bp/sim.json"]}}}))
    (run / "system.md").write_text(s["system"].get(mode, s["system"]["coding"]) + "\n" + c.get("system_extra", ""))
    if c.get("setup"):
        subprocess.run(["bash", "-euc", c["setup"]], cwd=proj, check=True, capture_output=True,
                       env={"PATH": "/usr/bin:/bin", "HOME": str(home), "GIT_CONFIG_GLOBAL": str(home / ".gitconfig")})
    return proj


def jail(box, argv, extra_env, claude=True):
    """bubblewrap: the agent sees /usr, its own home and Claude Code's sign-in; never the person's files, processes, sockets or network
    (netgate.py lets the CLI reach Anthropic and nothing else)."""
    a = ["bwrap", "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc"]
    for d in ("bin", "lib", "lib64", "sbin"):
        a += ["--symlink", f"usr/{d}", f"/{d}"]
    a += ["--tmpfs", "/tmp", "--tmpfs", "/run", "--ro-bind-try", "/run/systemd/resolve", "/run/systemd/resolve", "--bind", str(box / "run"), "/run/bp",
          "--proc", "/proc", "--dev", "/dev", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--unshare-net", "--hostname", "devbox", "--die-with-parent", "--new-session",
          "--bind", str(box / "home"), "/home/user"]
    if claude:
        argv = ["/usr/bin/python3", "-I", "/run/bp/netgate.py", "/run/bp/net.sock", "--", *argv]
        a += ["--ro-bind", os.path.realpath(CLAUDE), "/home/user/.local/bin/claude", "--bind", str(CONFIG), "/home/user/.cc"]
        for d in ("projects", "sessions", "session-env", "shell-snapshots", "plugins", "backups", "skills", "todos"):
            if (CONFIG / d).is_dir():
                a += ["--tmpfs", f"/home/user/.cc/{d}"]
    env = {"HOME": "/home/user", "USER": "user", "LANG": "C.UTF-8", "SHELL": "/usr/bin/zsh", "TERM": "dumb", "PATH": "/home/user/.shims:/home/user/.local/bin:/usr/bin:/bin",
           "CLAUDE_CONFIG_DIR": "/home/user/.cc", "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "DISABLE_AUTOUPDATER": "1", **extra_env}
    for k, v in env.items():
        a += ["--setenv", k, v]
    return a + ["--chdir", ROOT] + argv


def turn(cmd, prompt, limit):
    """One turn. It is over at its `result` line: a server the agent left running must not hold the run until the time limit."""
    with tempfile.TemporaryFile("w+") as ef:
        p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=ef, text=True, env={"PATH": "/usr/bin:/bin"}, start_new_session=True)
        late = []
        t = threading.Timer(limit, lambda: (late.append(1), p.kill()))
        t.start()
        p.stdin.write(prompt)
        p.stdin.close()
        out, done = [], False
        for line in p.stdout:
            out.append(line)
            if line.startswith('{"type":"result"'):
                done = True
                break
        if done:
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.kill()  # bwrap --die-with-parent and its pid namespace take everything the agent started along
        code = p.wait()
        t.cancel()
        ef.seek(0)
        return "".join(out), 0 if done else code, "timeout" if late else ef.read()


def run_one(c, s, trial, o, raw):
    name = f"{c['id']}.{trial}"
    box = Path(tempfile.mkdtemp(prefix=f"{name}-", dir=SCRATCH / "box"))
    gate = None
    try:
        workspace(c, s, box)
        gate = Gate(box / "run/net.sock").start()
        plug = ["--plugin-dir", "/home/user/.plugins/kistack"] if (box / "home/.plugins/kistack").is_dir() else []
        # the hub's own argv (native/host/src/agents/rules.rs claude_args), less the partial messages
        argv = ["claude", "-p", "--verbose", "--output-format", "stream-json", "--permission-mode", "bypassPermissions", "--disallowedTools", "Agent,Task",
                "--append-system-prompt-file", "/run/bp/system.md", "--model", c.get("model") or o.model, "--effort", c.get("effort") or o.effort, "--setting-sources", "project",
                "--strict-mcp-config", "--mcp-config", "/run/bp/mcp.json", "--no-session-persistence", "--max-turns", str(c.get("max_turns", 30)), *plug]
        t0 = time.time()
        for attempt in range(3):
            out, code, errt = turn(jail(box, argv, s["env"]), c["prompt"].replace("$ROOT", ROOT), c.get("timeout", o.timeout))
            last = out.strip().splitlines()[-1] if out.strip() else ""
            if code not in (0, -1) and errt != "timeout" and (not out.strip() or LIMIT.search(last + errt)) and attempt < 2:
                time.sleep(20 * (attempt + 1))
                continue
            break
        (raw / f"{name}.jsonl").write_text(out)
        shell = {}
        for i, k in enumerate(c.get("check", [])):  # the files the agent left are only here now
            if k["kind"] == "shell":
                q = subprocess.run(jail(box, ["bash", "-c", k["run"]], {}, claude=False), capture_output=True, text=True, timeout=60)
                shell[str(i)] = [q.returncode, (q.stdout + q.stderr)[-400:]]
        meta = {"case": c["id"], "trial": trial, "exit": code, "stderr": errt[-500:], "seconds": round(time.time() - t0, 1), "shell": shell, "net_refused": sorted(set(gate.refused))}
        (raw / f"{name}.meta.json").write_text(json.dumps(meta))
        return grade(c, raw, trial, o)
    finally:
        if gate:
            gate.stop()
        shutil.rmtree(box, ignore_errors=True)


# ---- grading ----

def transcript(path):
    """[{tool, input, result, error}], the texts said, the final answer, the usage"""
    calls, by, texts, final = [], {}, [], None
    for line in path.read_text().splitlines():
        try:
            d = json.loads(line)
        except ValueError:
            continue
        if d.get("type") == "assistant":
            for b in d["message"]["content"]:
                if b["type"] == "tool_use":
                    x = {"tool": b["name"].replace("mcp__backplane__", ""), "input": b["input"], "result": "", "error": False}
                    by[b["id"]] = x
                    calls.append(x)
                elif b["type"] == "text":
                    texts.append(b["text"])
        elif d.get("type") == "user" and isinstance(d["message"]["content"], list):
            for b in d["message"]["content"]:
                if b.get("type") == "tool_result" and b["tool_use_id"] in by:
                    r = b.get("content")
                    by[b["tool_use_id"]].update(result=r if isinstance(r, str) else "\n".join(x.get("text", "") for x in r or []), error=bool(b.get("is_error")))
        elif d.get("type") == "result":
            final = d
    return calls, texts, final


def match_call(k, x):
    return re.fullmatch(k.get("tool", ".*"), x["tool"]) and re.search(k.get("input", ""), json.dumps(x["input"], ensure_ascii=False), re.S)


def judge(rubric, c, calls, final_text, o):
    """A second, separate Claude reads what happened and answers one yes/no question. Its answer is saved with the transcript."""
    did = "\n".join(f"- {x['tool']} {json.dumps(x['input'], ensure_ascii=False)[:500]}\n  -> {'ERROR ' if x['error'] else ''}{x['result'][:400]}" for x in calls)
    q = (f"You grade an AI agent's run against one criterion. Be literal and strict.\n\n<request>\n{c['prompt']}\n</request>\n\n<tool_calls>\n{did[-14000:]}\n</tool_calls>\n\n<final_reply>\n{final_text}\n</final_reply>\n\n"
         f"<criterion>\n{rubric}\n</criterion>\n\nIs the criterion met? Reply with one line of JSON only: {{\"met\": true|false, \"why\": \"at most 25 words\"}}")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE_CODE_", "CLAUDECODE", "CLAUDE_EFFORT", "CLAUDE_PID", "BACKPLANE"))}
    for _ in range(3):
        p = subprocess.run([CLAUDE, "-p", "--model", o.judge, "--effort", "low", "--tools", "", "--strict-mcp-config", "--setting-sources", "", "--no-session-persistence",
                            "--system-prompt", "You grade transcripts and answer in JSON."], input=q, capture_output=True, text=True, env=env, cwd=SCRATCH, timeout=180)
        m = re.search(r"\{.*\}", p.stdout, re.S)
        try:
            v = json.loads(m.group(0))
            return bool(v["met"]), v.get("why", "")
        except (AttributeError, ValueError, KeyError):
            time.sleep(5)
    return None, "the judge gave no answer"


def grade(c, raw, trial, o):
    f = raw / f"{c['id']}.{trial}.jsonl"
    meta = json.loads((raw / f"{c['id']}.{trial}.meta.json").read_text())
    calls, texts, final = transcript(f)
    ftext = (final or {}).get("result") or (texts[-1] if texts else "")
    r = {"case": c["id"], "trial": trial, "seconds": meta["seconds"], "calls": len(calls), "tool_errors": sum(x["error"] for x in calls),
         "tokens_out": ((final or {}).get("usage") or {}).get("output_tokens", 0), "cost": round((final or {}).get("total_cost_usd") or 0, 4), "failed": []}
    if not final or (final.get("is_error") and (LIMIT.search(ftext) or not calls)):
        r["invalid"] = (meta["stderr"] or ftext or "no result")[-200:]  # the run itself broke (a limit, a crash): never counted as a pass or a fail
        return r
    for i, k in enumerate(c["check"]):
        kind, why = k["kind"], None
        hits = [x for x in calls if match_call(k, x)]
        if kind == "called":
            if len(hits) < k.get("min", 1):
                why = f"wanted a call of {k.get('tool')} with /{k.get('input', '')}/"
        elif kind == "not_called":
            if hits:
                why = f"called {hits[0]['tool']} {json.dumps(hits[0]['input'], ensure_ascii=False)[:160]}"
        elif kind == "no_error":  # no matching call was refused (with `pattern`: refused in these words)
            bad = [x for x in hits if x["error"] and re.search(k.get("pattern", ""), x["result"], re.S)]
            if bad:
                why = f"{len(bad)} refused: {bad[0]['result'][:180]}"
        elif kind == "max_calls":
            if len(hits) > k["max"]:
                why = f"{len(hits)} calls of {k.get('tool', 'any tool')}, at most {k['max']}"
        elif kind == "result_max":  # no tool answer longer than this many characters
            big = [x for x in hits if len(x["result"]) > k["max"] or "exceeds maximum allowed tokens" in x["result"]]
            if big:
                why = f"{big[0]['tool']} answered {len(big[0]['result'])} characters"
        elif kind == "final_has":
            if not re.search(k["pattern"], ftext, re.S | re.I):
                why = f"the answer lacks /{k['pattern']}/"
        elif kind == "final_not":
            m = re.search(k["pattern"], ftext, re.S | re.I)
            if m:
                why = f"the answer says {m.group(0)[:100]!r}"
        elif kind == "final_words":
            if len(ftext.split()) > k["max"]:
                why = f"{len(ftext.split())} words, at most {k['max']}"
        elif kind == "shell":
            code, out = meta["shell"].get(str(i), [1, "not run"])
            if code:
                why = f"`{k['run'][:90]}` failed: {out[-160:]}"
        elif kind == "judge":
            jf = raw / f"{c['id']}.{trial}.judge{i}.json"
            saved = json.loads(jf.read_text()) if jf.exists() else None
            if saved and saved["rubric"] == k["rubric"]:
                met, w = saved["met"], saved["why"]
            else:
                met, w = judge(k["rubric"], c, calls, ftext, o)
                jf.write_text(json.dumps({"rubric": k["rubric"], "met": met, "why": w}))
            if met is None:
                r["invalid"] = w
            elif not met:
                why = f"judge: {w}"
        else:
            sys.exit(f"{c['id']}: no check kind {kind}")
        if why:
            r["failed"].append(f"{k.get('name', kind)}: {why}")
    r["pass"] = not r["failed"]
    return r


def summary(rows, cs):
    out = {}
    for c in cs:
        rs = [r for r in rows if r["case"] == c["id"]]
        ok = [r for r in rs if "invalid" not in r]
        out[c["id"]] = {"family": c["family"], "pass": sum(r["pass"] for r in ok), "trials": len(ok), "invalid": len(rs) - len(ok),
                        "why": sorted({w for r in ok for w in r["failed"]})[:4], "tool_errors": sum(r["tool_errors"] for r in ok), "cost": round(sum(r["cost"] for r in rs), 3)}
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("-s", "--surface", default="tree")
    p.add_argument("-c", "--cases", default="*", help="comma separated ids (globs) or families")
    p.add_argument("-k", "--trials", type=int, default=3)
    p.add_argument("-j", "--jobs", type=int, default=8)
    p.add_argument("--model", default="opus", help="the hub's default for Claude threads")
    p.add_argument("--effort", default="high")
    p.add_argument("--judge", default="sonnet")
    p.add_argument("--timeout", type=int, default=420)
    p.add_argument("--out", help="name of the run (default: surface-time)")
    p.add_argument("--show", action="store_true")
    p.add_argument("--regrade")
    o = p.parse_args()
    cs = cases(o.cases.split(","))
    if not cs:
        sys.exit("no such case")
    s = surface(o.surface)
    if o.show:
        for c in cs:
            print(f"== {c['id']} ({c['family']}): {c['title']}\n   from: {c['source']}\n   prompt: {c['prompt'].strip()}\n   checks: " + "; ".join(k.get("name", k["kind"]) for k in c["check"]))
        return
    if o.regrade:
        raw = Path(o.regrade)
        rows = [grade(c, raw, int(f.name.split(".")[-3]), o) for c in cs for f in sorted(raw.glob(f"{c['id']}.*.meta.json"))]
        cs = [c for c in cs if any(r["case"] == c["id"] for r in rows)]
        name = o.out or raw.name
    else:
        name = o.out or f"{o.surface}-{datetime.datetime.now():%m%d-%H%M%S}"
        raw = SCRATCH / "raw" / name
        raw.mkdir(parents=True, exist_ok=True)
        (SCRATCH / "box").mkdir(exist_ok=True)
        (SCRATCH / ".bp-keep").touch()
        rows = []
        with cf.ThreadPoolExecutor(o.jobs) as ex:
            jobs = {ex.submit(run_one, c, s, t, o, raw): (c["id"], t) for t in range(o.trials) for c in cs}
            for j in cf.as_completed(jobs):
                try:
                    r = j.result()
                except Exception as e:  # one broken box is one invalid run, never a lost sweep
                    r = {"case": jobs[j][0], "trial": jobs[j][1], "invalid": repr(e)[:200], "failed": [], "seconds": 0, "calls": 0, "tool_errors": 0, "tokens_out": 0, "cost": 0}
                rows.append(r)
                print(f"{'INVALID' if 'invalid' in r else 'pass' if r['pass'] else 'FAIL':8}{r['case']}.{r['trial']}  {r['seconds']}s ${r['cost']}  {(r.get('invalid') or '; '.join(r['failed']))[:230]}", flush=True)
    sm = summary(rows, cs)
    ok, n = sum(v["pass"] for v in sm.values()), sum(v["trials"] for v in sm.values())
    res = {"name": name, "surface": o.surface, "model": o.model, "effort": o.effort, "judge": o.judge, "score": round(100 * ok / max(n, 1), 1), "passed": ok, "trials": n,
           "invalid": sum(v["invalid"] for v in sm.values()), "cost_usd": round(sum(v["cost"] for v in sm.values()), 2), "cases": sm}
    (HERE / "results").mkdir(exist_ok=True)
    (HERE / "results" / f"{name}.json").write_text(json.dumps(res, indent=1, ensure_ascii=False) + "\n")
    print(f"\n{'case':34}{'pass':>8}")
    for k, v in sm.items():
        print(f"{k:34}{v['pass']:>5}/{v['trials']}{'  invalid ' + str(v['invalid']) if v['invalid'] else ''}")
    print(f"\n{name}: {ok}/{n} = {res['score']}%  (${res['cost_usd']}, raw in {raw})")


if __name__ == "__main__":
    main()
