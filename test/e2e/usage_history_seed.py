#!/usr/bin/env python3
"""SIMULATED usage of four stand-in accounts over eight days, for the usage charts' screenshots and tests (scripts/usage-history-shot.py): every number here is made up.
A log of the readings and turns a hub would have written, which a new hub fills its history from (native/host/src/settings/usage_history.rs `backfill`), and stand-in
CLIs whose own reading is where that history ends. Usage: usage_history_seed.py DIR PROJECT_ROOT   env: SEED_FEW=1 (a new install: no history), SEED_EMPTY=1 (no login)
Writes DIR/home/events.jsonl and DIR/bin/{claude,codex,agy,grok,...}."""
import json, os, random, sys, time

DIR, ROOT = sys.argv[1], sys.argv[2]
FEW, EMPTY = os.environ.get("SEED_FEW") == "1", os.environ.get("SEED_EMPTY") == "1"
now = int(time.time()); random.seed(11); STEP, DAYS = 300, 8
ev = []
def e(_k, at, **f): ev.append({"$": _k, **f, "at": at})
def setting(k, v, at): e("SettingSet", at, key=k, value=v)
iso = lambda t: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t))

def busy(t, night=0.0):
    """How hard the person works at `t`, 0..1: it is 15:20 on the fourth day of their week now."""
    h = (15.33 + (t - now) / 3600) % 24; day = (3 + (t - now + 15.33 * 3600) // 86400) % 7
    shape = max(0, 1 - abs(h - 10.6) / 2.4) + max(0, 1 - abs(h - 15.2) / 2.9) + 0.45 * max(0, 1 - abs(h - 21) / 1.6)
    return max(shape * (0.25 if day >= 5 else 1), night)

class Window:
    """A limit window: it opens with the first use after the last one ended, or by the calendar when `opens` is given."""
    def __init__(self, minutes, full, opens=None): self.len, self.full, self.reset, self.used, self.fixed = minutes * 60, full, opens or 0, 0.0, opens is not None
    def add(self, t, n):
        if t >= self.reset and (self.fixed or n > 0): self.used = 0.0; self.reset = self.reset + self.len if self.fixed else t - t % 600 + self.len
        elif t >= self.reset: self.used = 0.0
        self.used = min(100.0, self.used + 100.0 * n / self.full)
        return round(self.used), (self.reset if self.reset > t else 0)

start = now - DAYS * 86400
# (tokens an hour at full work, how it wavers)
ACC = {
    "claude": dict(rate=5.2e6, email="alex@example.com", five=Window(300, 17e6), week=Window(10080, 150e6, start + 2 * 86400 + 5400), opus=Window(10080, 210e6, start + 2 * 86400 + 5400)),
    "codex": dict(rate=2.1e6, email="sam@example.com", five=Window(300, 11e6), week=Window(10080, 52e6, start + 5 * 86400 - 9000)),
    "antigravity": dict(rate=1.0e6, five=Window(300, 7.5e6), week=Window(10080, 60e6, start + 3 * 86400), five2=Window(300, 21e6), week2=Window(10080, 190e6, start + 3 * 86400)),
    "grok": dict(rate=0.5e6, week=Window(10080, 26e6, start + 4 * 86400 + 20000)),
}
mood = {p: 1.0 for p in ACC}; last = {}
off = (now - 3 * 86400 - 5 * 3600, now - 3 * 86400 - 2 * 3600)  # the hub's machine was off for three hours
e("ProjectCreated", start, id="p1", title="lamp", root=ROOT)
for p in ACC: e("ThreadCreated", start, id=f"t-{p}", project="p1", title={"claude": "Firmware refactor", "codex": "Bring-up tests", "antigravity": "Datasheet notes", "grok": "Part search"}[p], env="local", branch="", worktree="", provider=p, model="")
if not EMPTY: setting("accounts.inventory", json.dumps({"version": 1, "revision": 1, "profiles": [], "defaultLogin": {p: {"state": "known", "email": ACC[p]["email"], "plan": "max" if p == "claude" else "pro", **({"org": "org-claude"} if p == "claude" else {"account": "acc1"})} for p in ("claude", "codex")}, "error": ""}), start)
n = 0
for t in range(start, now + 1, STEP):
    for p, a in ACC.items():
        mood[p] = min(1.9, max(0.15, mood[p] + random.gauss(0, 0.13)))
        used = a["rate"] * busy(t - (5400 if p == "codex" else 0), 0.35 if p == "antigravity" and int(t / 43200) % 5 == 0 else 0) * mood[p] * STEP / 3600
        if off[0] <= t < off[1]: used = 0
        w = {k: a[k].add(t, used) for k in ("five", "week", "opus", "five2", "week2") if k in a}; last[p] = w
        if off[0] <= t < off[1] or EMPTY: continue
        if used > 0 and t % 900 < STEP:
            n += 1; q = int(used * 3)
            e("TurnUsage", t, thread=f"t-{p}", provider=p, model="", key=f"k{n}", input=int(q * 0.02), cread=int(q * 0.9), cwrite=int(q * 0.06), output=int(q * 0.02), reasoning=0, cost=0, known="iorwco", basis="b")
        if FEW: continue
        def win(k, scope, minutes, **f): u, r = w[k]; return {"scope": scope, "used_percent": u, "window_minutes": minutes, **({"resets_at": r} if r else {}), **f}
        al = {"provider": p, "at": t}
        if p == "claude": al["windows"] = [win("five", "five_hour", 300, shared=True), win("week", "seven_day", 10080, shared=True), win("opus", "seven_day_opus", 10080)]
        elif p == "codex": al["windows"] = [win("five", "codex", 300, name="codex/primary"), win("week", "codex", 10080, name="codex/secondary")]
        elif p == "antigravity": al["windows"] = [win(k + n, f"{scope}_{fam}", m, label=f"{who} {span}", models=fam.split("_")) for n, fam, who in (("", "gemini", "Gemini"), ("2", "claude_gpt", "Claude and GPT")) for k, scope, m, span in (("week", "seven_day", 10080, "weekly"), ("five", "five_hour", 300, "5-hour"))]
        else: al["windows"] = [win("week", "seven_day", 10080, label="Weekly")]
        setting("allowance." + p, json.dumps(al, separators=(",", ":")), t)
os.makedirs(f"{DIR}/home", exist_ok=True); os.makedirs(f"{DIR}/bin", exist_ok=True)
with open(f"{DIR}/home/events.jsonl", "a") as f: f.writelines(json.dumps(x, separators=(",", ":")) + "\n" for x in ev)

def put(name, body):
    with open(f"{DIR}/bin/{name}", "w") as f: f.write(body)
    os.chmod(f"{DIR}/bin/{name}", 0o755)
bucket = lambda w: {"utilization": w[0], "resets_at": iso(w[1]) if w[1] else None}
for name in ("muse", "pi", "omp", "opencode", "kimi"): put(name, "#!/bin/sh\nexit 1\n")
if EMPTY:
    for name in ("claude", "codex", "agy", "grok"): put(name, "#!/bin/sh\nexit 1\n")
    sys.exit(0)
c, x, g, k = last["claude"], last["codex"], last["antigravity"], last["grok"]
put("claude", f"""#!/usr/bin/env python3
import json, sys
a = sys.argv[1:]
if a[:1] == ["--version"]: print("2.1.356 (Claude Code)"); sys.exit(0)
if a[:2] == ["auth", "status"]: print(json.dumps({{"loggedIn": True, "authMethod": "claude.ai", "email": "alex@example.com", "orgId": "org-claude", "subscriptionType": "max"}})); sys.exit(0)
if a[:1] == ["auth"]: sys.exit(0)
for line in sys.stdin:
    try: o = json.loads(line)
    except ValueError: continue
    if o.get("type") != "control_request": continue
    sub = o.get("request", {{}}).get("subtype"); r = {{}}
    if sub == "initialize": r = {{"models": [{{"value": "opus", "displayName": "Opus", "supportedEffortLevels": ["low", "high"]}}]}}
    if sub == "get_usage": r = {{"rate_limits_available": True, "rate_limits": json.loads({json.dumps(json.dumps({"five_hour": bucket(c["five"]), "seven_day": bucket(c["week"]), "seven_day_opus": bucket(c["opus"])}))})}}
    print(json.dumps({{"type": "control_response", "response": {{"request_id": o.get("request_id"), "subtype": "success", "response": r}}}}), flush=True)
""")
lim = lambda w, m: {"usedPercent": w[0], "windowDurationMins": m, **({"resetsAt": w[1]} if w[1] else {})}
put("codex", f"""#!/usr/bin/env python3
import json, sys
if sys.argv[1:2] == ["--version"]: print("codex-cli 0.169.0"); sys.exit(0)
if sys.argv[1:3] == ["login", "status"]: print("Logged in using ChatGPT"); sys.exit(0)
for line in sys.stdin:
    try: m = json.loads(line)
    except ValueError: continue
    if "id" not in m: continue
    r = {{}}
    if m.get("method") == "account/read": r = {{"account": {{"type": "chatgpt", "email": "sam@example.com", "planType": "pro"}}, "workspaceRouting": {{"chatgptAccountId": "acc1"}}}}
    if m.get("method") == "account/rateLimits/read": r = {{"rateLimits": json.loads({json.dumps(json.dumps({"limitId": "codex", "primary": lim(x["five"], 300), "secondary": lim(x["week"], 10080)}))})}}
    if m.get("method") == "model/list": r = {{"data": [{{"model": "gpt-x", "displayName": "GPT X", "supportedReasoningEfforts": [{{"reasoningEffort": "low"}}]}}]}}
    print(json.dumps({{"id": m["id"], "result": r}}), flush=True)
""")
b = lambda i, name, w, r: {"id": i, "name": name, "window": w, "remaining_fraction": round(1 - r[0] / 100, 3), "reset_time": iso(r[1]) if r[1] else "1970-01-01T00:00:00Z"}
usage = {"conversation_id": "", "status": "SUCCESS", "command": {"name": "usage", "data": {"groups": [{"name": name, "buckets": [b(f"{i}-weekly", "Weekly Limit Remaining", "weekly", g["week" + n]), b(f"{i}-5h", "Five Hour Limit Remaining", "5h", g["five" + n])]} for name, i, n in (("Gemini Models", "gemini", ""), ("Claude and GPT models", "3p", "2"))]}}}
put("agy", "#!/bin/sh\n[ \"$1\" = \"usage\" ] && [ \"$2\" = \"--json\" ] || exit 9\ncat <<'JSON'\n" + json.dumps(usage) + "\nJSON\n")
put("grok", "#!/usr/bin/env python3\nimport sys, json\nif sys.argv[1:] != ['agent', 'stdio']: sys.exit(9)\nfor line in sys.stdin:\n    q = json.loads(line)\n"
    f"    r = {{'protocolVersion': 1}} if q['method'] == 'initialize' else {{'config': {{'creditUsagePercent': {float(k['week'][0])}, 'currentPeriod': {{'type': 'USAGE_PERIOD_TYPE_WEEKLY', 'end': '{iso(k['week'][1])}'}}}}, 'subscription_tier': 'SuperGrok'}}\n"
    "    print(json.dumps({'jsonrpc': '2.0', 'id': q['id'], 'result': r}), flush=True)\n")
