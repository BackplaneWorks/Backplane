#!/usr/bin/env python3
"""A bot's presence (docs/PHONE-DATA.md, Presence) end to end on two temp-home hubs. Nothing of the person's is touched.

  states.py HUB_BIN WORK [hold STATE]

A plays the desktop, B a second machine, on 127.0.0.1 with --no-tailscale and stand-in agents. Checked from what each hub says in its hello
(the object every client draws), never from the driver's own say-so: one machine (Bub awake at home, nothing to press); two machines (the
other is where it works); the home moved to B (seen from A: lives on hub-b, works on hub-a, Move here offered; seen from B: lives here);
a press with an old revision does nothing and gets the fresh state; B stopped (asleep with since as a time value, nothing offered: no
takeover); a message sent meanwhile is counted as waiting; B back (awake again). The catalogs have words for every key seen.
`hold STATE`: stop in one state (awake1, prompt, awake2, awake3, cloud, moving, failed, behind, draining, asleep, unreachable), leave hub A up, print one JSON line
(`base`, `port`, `token`, `token_file`, `presence`) and wait until stdin closes: the clients take their screenshots from A meanwhile. `failed`
is a real refusal (hub-b's agent is not signed in); `moving` is the record a move writes while it copies, written and left; `cloud` and `unreachable` name hub-b as
the person's always-on Cloud VM by the setting the hub writes when it makes one.
Exit 1 when a check failed. Python 3.9, standard library only.
"""
import json, os, sys, time
HOLD = sys.argv[4] if len(sys.argv) > 4 and sys.argv[3] == "hold" else ""
sys.argv = sys.argv[:3]
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "../homemove"))
import move as m  # noqa: E402
from proto import Socket, check, finish  # noqa: E402

m.PORTS.update({"A": int(os.environ.get("PRESENCE_PORT_A", "3921")), "B": int(os.environ.get("PRESENCE_PORT_B", "3922"))})
ROOT = os.path.abspath(os.path.join(HERE, "../../.."))
SEEN = set()


def catalog(lang):
    out = {}
    for line in open(os.path.join(ROOT, "i18n", lang + ".msg"), encoding="utf8"):
        k, sep, v = line.rstrip("\n").partition(" = ")
        if sep and not k.startswith("#"):
            out[k] = v
    return out


def presence(hub):
    s = Socket(hub, hub.root)
    try:
        h = s.hello() or {}
    finally:
        s.close()
    p = h.get("presence")
    if isinstance(p, dict):
        SEEN.add(p.get("label_key", ""))
        SEEN.update(a.get("label_key", "") for a in p.get("allowed_actions", []))
    return p, h


def fleet(hub):
    """The fleet bar as this hub says it in its hello (null for one machine)."""
    s = Socket(hub, hub.root)
    try:
        h = s.hello() or {}
    finally:
        s.close()
    f = h.get("fleet")
    if isinstance(f, dict):
        SEEN.add(f.get("label_key", ""))
        SEEN.update(x.get("label_key", "") for x in f.get("machines", []))
    return f


def prompt(hub):
    """The second-machine prompt as this hub says it in its hello (null when there is none)."""
    s = Socket(hub, hub.root)
    try:
        h = s.hello() or {}
    finally:
        s.close()
    q = h.get("secondMachinePrompt")
    if isinstance(q, dict):
        SEEN.add(q.get("label_key", "")); SEEN.add(q.get("settings_hint_key", ""))
        SEEN.update(x.get("label_key", "") for x in q.get("allowed_actions", []))
    return q


def args_of(p):
    return {a["k"]: a for a in p.get("args", [])}


def start_with(name, *extra):
    """`m.start(name)` with more arguments for that hub (an older `--version-string` for a machine that is behind)."""
    real = m.subprocess.Popen
    m.subprocess.Popen = lambda argv, **kw: real(list(argv) + list(extra), **kw)
    try:
        return m.start(name)
    finally:
        m.subprocess.Popen = real


def link(A, B):
    """Pair two hubs as a person does: a code made on B, entered on A, approved on B."""
    code = m.rpc(B, "machines.code")
    m.rpc(A, "machines.pair", {"address": B.base, "code": code.get("code", "")})
    req = m.wait(lambda: (m.rpc(B, "machines.requests") or {}).get("requests"))
    m.rpc(B, "machines.approve", {"request": req[0]["id"]})


def hold(A, state):
    """Leave A up in `state` for the clients' screenshots; the line a driver reads, then wait for stdin to close."""
    m.rpc(A, "setting.set", {"key": "onboard.done", "value": "1"})   # setup is over: a client opens on its sidebar, not on the first-run steps
    p = presence(A)[0]
    print(json.dumps({"hold": state, "base": A.base, "port": m.PORTS["A"], "token": A.root, "token_file": os.path.join(A.home, "token"), "home": A.home, "presence": p}), flush=True)
    sys.stdin.read()


def signed_agents(*names):
    """A `claude` that is signed in only where its HOME has a file `signed` (the move's readiness check reads that): the named hubs are.
    A turn it is asked for is answered by the stand-in agent (test/tools/claude_standin.ts), so no bot's row says a turn failed."""
    import shutil
    d = os.path.join(m.WORK, "agents")
    os.makedirs(d, exist_ok=True)
    bun = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
    with open(os.path.join(d, "claude"), "w") as f:
        f.write("#!/bin/sh\nif [ \"$1\" = auth ]; then if [ -f \"$HOME/signed\" ]; then echo '{\"loggedIn\":true,\"email\":\"standin@example.com\"}'; exit 0; fi; echo '{\"loggedIn\":false}'; exit 1; fi\n"
                "export FAKE_LOG=\"$HOME/standin.log\" BP_STANDIN_MODE=stream BP_STREAM_N=1 BP_STREAM_MS=20 BP_STANDIN_SUMMARY=1\n"
                f"exec {bun} {ROOT}/test/tools/claude_standin.ts \"$@\"\n")
    os.chmod(os.path.join(d, "claude"), 0o755)
    for n in names:
        h = os.path.join(m.WORK, f"home-{n}")
        os.makedirs(h, exist_ok=True)
        open(os.path.join(h, "signed"), "w").close()


def main():
    # HOLD: "" runs every check; else the state to stop in (awake1, prompt, awake2, awake3, cloud, moving, failed, behind, draining, asleep, unreachable)
    second = os.environ.get("PRESENCE_B_NAME", "")
    # hub-b is not signed in for `failed`: the move's own check refuses, for real
    signed_agents(*(("A",) if HOLD == "failed" else ("A", "B", "C")))
    A = m.start("A")
    p, h = presence(A)
    check("a hub without an uberbot sends no presence, and says the feature", p is None and "presence" in h.get("features", []), json.dumps(p)[:120])
    bub = m.rpc(A, "bots.create", {"name": "Bub"}).get("bot")
    m.rpc(A, "bots.uber", {"bot": bub})
    p = m.wait(lambda: presence(A)[0], 20) or {}
    check("one machine: Bub is awake at home on this computer", (p.get("state"), p.get("label_key"), p.get("attention"), p.get("home", {}).get("here")) == ("awake", "presence.awake.here", False, True), json.dumps(p)[:300])
    check("one machine: nowhere else to work, nothing kept ready, nothing to press", (p.get("worksOn"), p.get("standby"), p.get("allowed_actions")) == ([], [], []))
    check("one bot by its own name and id", (p.get("name"), p.get("bid")) == ("Bub", bub))
    check("one machine: no fleet bar (the hub sends none)", fleet(A) is None, json.dumps(fleet(A))[:160])
    if HOLD == "awake1":
        return hold(A, HOLD)

    # `behind`: hub-b runs an older version than this machine
    B = start_with("B", "--version-string", "0.16.3") if HOLD == "behind" else m.start("B")
    link(A, B)
    if HOLD == "behind":
        fl = m.wait(lambda: (lambda f: f if f and f.get("label_key") == "fleet.rolling" else None)(fleet(A)), 90) or {}
        fa = {x["k"]: x["v"] for x in fl.get("args", [])}
        check("a machine on an older version: the bar says who is next, and it is not calm", (fa.get("current"), fa.get("total"), fa.get("next"), fl.get("calm")) == (1, 2, "hub-b", False), json.dumps(fl)[:300])
        return hold(A, HOLD)
    p = m.wait(lambda: (lambda q: q if q and q.get("worksOn") else None)(presence(A)[0]), 60) or {}
    check("two machines: still one Bub at home here, and hub-b is where it can work", p.get("home", {}).get("here") is True and [w.get("name") for w in p.get("worksOn", [])] == ["hub-b"], json.dumps(p.get("worksOn")))
    check("hub-b answers", p.get("worksOn", [{}])[0].get("online") is True)
    fl = m.wait(lambda: (lambda f: f if f and f.get("label_key") == "fleet.current" else None)(fleet(A)), 90) or {}
    fa = {x["k"]: x["v"] for x in fl.get("args", [])}
    check("the fleet bar names this machine as every other line does", any(x.get("name") == "hub-a" for x in fl.get("machines", [])), json.dumps(fl.get("machines"))[:200])
    check("two machines on one build: the fleet bar says 2 of 2, by key, with the version as a value", (fl.get("label_key"), fa.get("current"), fa.get("total")) == ("fleet.current", 2, 2) and bool(fa.get("version")) and not any("mid" in k for k in fa), json.dumps(fl)[:300])
    # a machine paired after Bub got its home: the person is asked once whether Bub may run tools there
    pq = m.wait(lambda: prompt(A), 30) or {}
    qa = {x["k"]: x["v"] for x in pq.get("args", [])}
    check("a newly paired machine: the phone's hello carries the prompt, by key, naming bot, home and machine", (pq.get("label_key"), qa.get("bot"), qa.get("home"), qa.get("machine")) == ("prompt.second.machine", "Bub", "hub-a", "hub-b") and [x["id"] for x in pq.get("allowed_actions", [])] == ["allow_tools", "not_now"], json.dumps(pq)[:300])
    if HOLD == "prompt":
        return hold(A, HOLD)
    done = m.rpc(A, "prompt.second_machine.act", {"mid": pq.get("target_mid", ""), "action": "allow_tools"}) or {}
    check("allowed: the prompt is answered and gone", done.get("decision") == "allow" and prompt(A) is None, json.dumps(done)[:200])
    # the place the prompt's hint names: Settings, Machines says the answer under the machine and offers the other one
    def tools_row():
        rows = (m.rpc(A, "machines.page") or {}).get("rows") or []
        return next((r for r in rows if "builds and tools on hub-b" in r.get("label", "")), {})
    def press(action):
        r = tools_row()
        b = next((x for x in r.get("buttons", []) if x.get("action") == action), None)
        return m.rpc(A, "machines.page.act", {"action": action, "value": b["value"], "fields": {}}) if b else {"_error": "no such button: " + json.dumps(r)[:200]}
    r = tools_row()
    check("Machines says Bub may run builds and tools on hub-b, and offers to stop it", r.get("label") == "Bub can run builds and tools on hub-b" and [x.get("label") for x in r.get("buttons", [])] == ["Stop allowing"], json.dumps(r)[:300])
    press("machine-tools-stop")
    r = m.wait(lambda: (lambda x: x if x.get("label", "").startswith("Bub cannot") else None)(tools_row()), 10) or tools_row()
    check("stopped on Machines: the row says not allowed and offers Allow, and the person is not asked again", r.get("label") == "Bub cannot run builds and tools on hub-b" and [x.get("label") for x in r.get("buttons", [])] == ["Allow"] and prompt(A) is None, json.dumps(r)[:300])
    press("machine-tools-allow")
    r = m.wait(lambda: (lambda x: x if x.get("label", "").startswith("Bub can ") else None)(tools_row()), 10) or tools_row()
    check("allowed again on Machines", r.get("label") == "Bub can run builds and tools on hub-b" and prompt(A) is None, json.dumps(r)[:300])
    cost = next((x.get("costCard") for x in (m.rpc(A, "machines.page") or {}).get("rows") or [] if x.get("costCard")), {})
    check("the Cloud VM's price reaches the desktop's socket as numbers", all(isinstance(x.get("v"), (int, float)) for x in cost.get("args", []) if x.get("as") == "money") and bool(cost), json.dumps(cost)[:300])
    if HOLD in ("", "draining"):
        # a machine that is not the home ends with its planned-restart announcement: the fleet bar names it as restarting (never away), and Bub,
        # who lives here, is untouched
        gate = os.environ.get("PRESENCE_DRAIN_GATE", "")
        if HOLD == "draining" and gate:
            # the state lasts about 30 seconds: a driver that needs its client up first (the phone, paired and on its list) names a file here
            # and makes it when it is ready
            m.wait(lambda: os.path.exists(gate), 600)
        m.stop("B")
        fd = m.wait(lambda: (lambda f: f if f and f.get("label_key") == "fleet.draining" else None)(fleet(A)), 20) or {}
        check("hub-b ending with its announcement: the fleet bar names it as restarting, never away", {x["k"]: x["v"] for x in fd.get("args", [])}.get("machine") == "hub-b" and fd.get("calm") is False, json.dumps(fd)[:300])
        check("and Bub, who lives here, is simply awake", (presence(A)[0] or {}).get("state") == "awake")
        if HOLD == "draining":
            return hold(A, HOLD)
        B = m.start("B")
        m.wait(lambda: (lambda f: f if f and f.get("label_key") == "fleet.current" else None)(fleet(A)), 90)
    if HOLD in ("awake3", "cloud", "unreachable"):
        m.PORTS["C"] = m.PORTS["B"] + 1
        C = m.start("C")
        link(A, C)
        m.wait(lambda: (lambda q: q if q and len(q.get("worksOn", [])) == 2 else None)(presence(A)[0]), 60)
    if HOLD in ("cloud", "unreachable"):
        # hub-b plays the person's always-on Cloud VM: the setting the hub writes when it makes one names its link
        m.rpc(A, "setting.set", {"key": "alwayson.boat", "value": json.dumps({"link": p["worksOn"][0]["link"]})})

    if HOLD == "moving":
        # a real move is over in seconds (its test pause is capped at 30 s): the record a move writes while it copies is written and left, so the
        # clients can be photographed drawing it. What they draw is the hub's presence from that record.
        m.rpc(A, "setting.set", {"key": "home.moving", "value": json.dumps({"to": "hub-b", "state": "moving", "step": "copying", "at": int(time.time())})})
        pm = m.wait(lambda: (lambda q: q if q and q.get("state") == "moving" else None)(presence(A)[0]), 30) or {}
        check("while it moves: the phase by key", (pm.get("label_key"), pm.get("allowed_actions")) == ("presence.moving.copying", []), json.dumps(pm)[:300])
        return hold(A, HOLD)
    if HOLD == "failed":
        m.rpc(A, "home.move", {"to": "hub-b"})
        pf = m.wait(lambda: (lambda q: q if q and q.get("state") == "move_failed" else None)(presence(A)[0]), 60) or {}
        check("a move the other machine is not ready for fails with a reason code and a line", (pf.get("reason_code"), pf.get("label_key"), pf.get("tone")) == ("presence.move.failed.provider_missing", "presence.move.failed.provider.missing", "bad"), json.dumps(pf)[:300])
        check("the line names the agent to sign in", args_of(pf).get("provider", {}).get("v") == "Claude Code", json.dumps(pf.get("args")))
        return hold(A, HOLD)
    r = m.wait(lambda: (lambda x: x if x.get("started") else None)(m.rpc(A, "home.move", {"to": "hub-b"})), 60) or {}
    check("the home moves to hub-b", r.get("started") is True, json.dumps(r)[:200])
    done = m.wait(lambda: (lambda s: s if s.get("state") in ("done", "failed") else None)(m.rpc(A, "home.status")), 180)
    check("the move is done", (done or {}).get("state") == "done", json.dumps(done))
    pa = m.wait(lambda: (lambda q: q if q and q.get("home", {}).get("here") is False and q.get("state") == "awake" else None)(presence(A)[0]), 60) or {}
    check("seen from A: Bub lives on hub-b and is awake", (pa.get("label_key"), pa.get("home", {}).get("name"), pa.get("attention")) == ("presence.awake", "hub-b", False), json.dumps(pa)[:300])
    # asked to move where it already lives: nothing to do, and nothing recorded as failed
    again = m.rpc(A, "home.move", {"to": "hub-b"}) or {}
    pn = presence(A)[0] or {}
    check("a move to the machine that already holds it is a no-op, not a failure", again.get("already") is True and again.get("reason_code") == "presence.move.already_here" and pn.get("state") == "awake", json.dumps(again)[:160] + " " + str(pn.get("state")))
    if HOLD in ("awake2", "awake3", "cloud"):
        return hold(A, HOLD)
    if not HOLD:
        check("seen from A: this machine is where it works, listed once", [(w.get("name"), w.get("here")) for w in pa.get("worksOn", [])] == [("hub-a", True)], json.dumps(pa.get("worksOn")))
        check("seen from A: the kind is a word a client may draw", pa.get("home", {}).get("kind") in ("cloud", "org", "selfhosted", "desktop"), str(pa.get("home")))
        check("seen from A: Move here is offered, by key", [(a["id"], a["label_key"]) for a in pa.get("allowed_actions", [])] == [("move_here", "presence.act.move.here")])
        pb = m.wait(lambda: presence(B)[0], 30) or {}
        check("seen from B: the same Bub lives here", (pb.get("bid"), pb.get("name"), pb.get("home", {}).get("here"), pb.get("label_key")) == (bub, "Bub", True, "presence.awake.here"), json.dumps(pb)[:300])
        check("seen from B: hub-a is where it works", [w.get("name") for w in pb.get("worksOn", [])] == ["hub-a"])
        # a press on a state that is gone: nothing done, the fresh state back
        stale = m.rpc(A, "presence.act", {"id": "move_here", "revision": "0000000000000000"}) or {}
        check("a press with an old revision does nothing and gets the fresh state", stale.get("stale") is True and stale.get("label_key") == "presence.stale" and stale.get("presence", {}).get("revision") == pa.get("revision"), json.dumps(stale)[:200])
        check("the home did not move on that press", (presence(A)[0] or {}).get("home", {}).get("name") == "hub-b")

    # Bub's conversation as A names it: the thread on hub-b, behind its link
    tb = next((b.get("thread", "") for b in (m.rpc(B, "bots.list") or {}).get("bots", []) if b.get("uber")), "")
    far_thread = (presence(A)[0] or {}).get("bid", "").split("~")[0] + "~" + tb
    check("the calm count is marked calm (a phone draws it in Settings alone)", (fleet(A) or {}).get("calm") is True, json.dumps(fleet(A))[:200])
    # the home goes away
    m.stop("B")
    # it said it was restarting as it went (a planned end): for a while the presence line says restarting, not away, and the fleet bar does
    # not say it a second time (the machine restarting is the one Bub lives on)
    pd = m.wait(lambda: (lambda q: q if q and q.get("state") == "updating" else None)(presence(A)[0]), 20) or {}
    check("the home ending with its announcement: the presence line says restarting, quietly", (pd.get("label_key"), pd.get("tone")) == ("presence.restarting", ""), json.dumps(pd)[:200])
    check("and the fleet bar does not repeat it", fleet(A) is None, json.dumps(fleet(A))[:200])
    ps = m.wait(lambda: (lambda q: q if q and q.get("state") in ("asleep", "unreachable") else None)(presence(A)[0]), 120) or {}
    a = args_of(ps)
    word = "unreachable" if HOLD == "unreachable" else "asleep"
    check("B stopped: Bub is %s, by key, with attention" % word, (ps.get("state"), ps.get("reason_code"), ps.get("attention")) == (word, "home.away", True) and ps.get("label_key", "").startswith("presence." + word), json.dumps(ps)[:300])
    check("since when is a time value the client writes, not words", a.get("time", {}).get("as") == "time" and abs(a.get("time", {}).get("v", 0) / 1000 - time.time()) < 600, json.dumps(ps.get("args")))
    check("no sentence comes from the hub", not any(isinstance(x.get("v"), str) and " " in x["v"] for x in ps.get("args", [])), json.dumps(ps.get("args")))
    check("nothing is offered while the home is away (no takeover)", ps.get("allowed_actions") == [])
    check("while hub-b does not answer the calm count is not said (the presence line says who is away)", fleet(A) is None, json.dumps(fleet(A))[:200])
    refused = m.rpc(A, "presence.act", {"id": "move_here", "revision": ps.get("revision")}) or {}
    check("and a press for it is refused", refused.get("ok") is False or "error" in refused, json.dumps(refused)[:160])
    # a message to Bub meanwhile is kept and counted
    said = m.rpc(A, "turn.start", {"thread": far_thread, "text": "Order the stencil when you are back.", "msg": "mq1"})
    pq = m.wait(lambda: (lambda q: q if q and q.get("queued") else None)(presence(A)[0]), 30) or {}
    check("a message sent meanwhile waits to be sent, and the line counts it", pq.get("queued") == 1 and pq.get("label_key", "").endswith(".queued") and args_of(pq).get("n", {}).get("v") == 1, json.dumps(said)[:160] + " " + json.dumps(pq)[:200])

    cats = {lang: catalog(lang) for lang in ("en", "es", "ja")}
    SEEN.discard("")
    missing = [(lang, k) for lang in cats for k in sorted(SEEN) if k not in cats[lang]]
    check("every key the hubs sent has words in en, es and ja", not missing and len(SEEN) >= 4, json.dumps(missing or sorted(SEEN)))

    if HOLD:
        return hold(A, HOLD)
    B = m.start("B")
    back = m.wait(lambda: (lambda q: q if q and q.get("state") == "awake" else None)(presence(A)[0]), 120) or {}
    check("B back: Bub is awake again", back.get("attention") is False, json.dumps(back)[:300])
    return finish()


if __name__ == "__main__":
    try:
        sys.exit(main())
    finally:
        # a check that threw leaves no hub behind on the rig's ports
        for n in list(m.procs):
            m.stop(n)
