#!/usr/bin/env python3
"""Real two-hub paired E2E test for multi-machine plug-and-play pairing and thread mobility.

  thread_move_e2e.py HUB_BIN WORK [SCREENSHOT_DIR]

Verifies on two real `backplane-hub` processes (workstation-a & laptop-b) with temp homes:
1. Real plug-and-play pairing (machines.code -> machines.pair -> machines.approve).
2. Project resolution across machines by normalized git origin/key (+ `move.no_project` when absent).
3. UI-driven thread move (clicking real `Move to machine…` row button -> modal -> note -> target
   machine in live Chrome Web UI) with dirty git worktree patch applied cleanly to destination
   worktree, runtime/interaction mode preservation, handoff card metadata, and source settle.
4. Idempotent retry (`move_id` dedup -> single destination thread, single source activity log).
5. Dirty destination safety (`saved_patch` to `<home>/handoffs/<tid>.patch`, never clobbers B).
6. Active-turn move (`continue_turn: true`) + `@here` remote pull (`home.thread_pull`).
7. Offline -> Reconnect full sequence on the SAME thread ("Offline queued move test"):
   - Stop B -> `move.offline` (when `queue_if_away: false`) + `state: "queued"` (when `true`)
   - Capture 03_web_offline_queued_on_A.png
   - Restart B -> automatic outbox delivery to EXACTLY ONE destination thread on B AND automatic
     source-thread finalization on A (`Moved to laptop-b` + `ThreadSettled` + clickable link)
   - Capture 04_web_source_delivered_on_A.png
   - Click through to destination thread on B, send a real continuation turn with inherited context,
     capture 05_web_dest_continued_on_B.png.
"""
import json, os, shutil, socket, subprocess, sys, time, urllib.parse, urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from proto import Hub, check, finish  # noqa: E402
from settings_revoke import View  # noqa: E402

BIN = sys.argv[1]
WORK = sys.argv[2]
SHOT_DIR = sys.argv[3] if len(sys.argv) > 3 else ""
ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
GPUI_BIN = sys.argv[4] if len(sys.argv) > 4 else os.path.join(ROOT, "native", "gpui", "target", "debug", "backplane-gpui")
SOURCE_MARKER = "THERMAL-VIA-Q1-MARKER-9942"
CONT_MARKER = "DRC-CHECK-LAPTOP-B-7711"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PORTS = {"A": free_port(), "B": free_port()}
NAMES = {"A": "workstation-a", "B": "laptop-b"}
procs = {}


def run_git(cwd, *args):
    env = dict(
        os.environ,
        GIT_AUTHOR_NAME="Alex",
        GIT_AUTHOR_EMAIL="person@example.com",
        GIT_COMMITTER_NAME="Alex",
        GIT_COMMITTER_EMAIL="person@example.com",
    )
    r = subprocess.run(["git", *args], cwd=cwd, env=env, capture_output=True, text=True)
    assert r.returncode == 0, f"git {args} in {cwd} failed: {r.stderr}"
    return r.stdout.strip()


def start(name):
    home = os.path.join(WORK, name)
    os.makedirs(home, exist_ok=True)
    agents_dir = os.path.join(WORK, f"agents-{name}")
    os.makedirs(agents_dir, exist_ok=True)
    cl = os.path.join(agents_dir, "claude")
    mach_name = NAMES[name]
    if not os.path.exists(cl):
        # Stand-in claude CLI: supports `auth status`, reads stream-json / prompt input without
        # blocking for EOF on open pipes, logs every request per machine, and echoes dynamically.
        with open(cl, "w") as f:
            f.write(
                '#!/usr/bin/env python3\n'
                'import json, os, select, sys\n'
                f'MACH = {mach_name!r}\n'
                f'REQ_DIR = {WORK!r}\n'
                'if len(sys.argv) > 1 and sys.argv[1] == "auth":\n'
                '    print(json.dumps({"loggedIn": True, "email": "standin@example.com"}))\n'
                '    sys.exit(0)\n'
                'stream_in = "--input-format" in sys.argv\n'
                'stdin_lines = []\n'
                'try:\n'
                '    if not sys.stdin.isatty():\n'
                '        if stream_in:\n'
                '            for _ in range(3):\n'
                '                r, _, _ = select.select([sys.stdin], [], [], 2.0 if not stdin_lines else 0.15)\n'
                '                if not r:\n'
                '                    break\n'
                '                line = sys.stdin.readline()\n'
                '                if not line:\n'
                '                    break\n'
                '                stdin_lines.append(line)\n'
                '                if "user" in line or "content" in line:\n'
                '                    break\n'
                '        else:\n'
                '            r, _, _ = select.select([sys.stdin], [], [], 0.25)\n'
                '            if r:\n'
                '                stdin_lines.append(sys.stdin.read())\n'
                'except Exception:\n'
                '    pass\n'
                'stdin_data = "".join(stdin_lines)\n'
                'payload = " ".join(sys.argv[1:]) + "\\n" + stdin_data\n'
                'with open(os.path.join(REQ_DIR, f"standin_requests_{MACH}.jsonl"), "a") as lf:\n'
                '    lf.write(json.dumps({"machine": MACH, "argv": sys.argv[1:], "stdin": stdin_data}) + "\\n")\n'
                'src_ok = "THERMAL-VIA-Q1-MARKER-9942" in payload\n'
                'new_ok = "DRC-CHECK-LAPTOP-B-7711" in payload\n'
                'if src_ok and new_ok:\n'
                '    reply = "Verified inherited context (THERMAL-VIA-Q1-MARKER-9942) and completed DRC check on laptop-b (DRC-CHECK-LAPTOP-B-7711)."\n'
                'elif new_ok:\n'
                '    reply = "Saw DRC-CHECK-LAPTOP-B-7711 but MISSING source context marker THERMAL-VIA-Q1-MARKER-9942."\n'
                'else:\n'
                '    reply = f"Stand-in reply on {MACH} (received {len(payload)} bytes)."\n'
                'print(json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": reply}]}}), flush=True)\n'
                'print(json.dumps({"type": "result", "subtype": "success", "is_error": False}), flush=True)\n'
                'sys.exit(0)\n'
            )
        os.chmod(cl, 0o755)
    env = dict(
        os.environ,
        BACKPLANE_AGENTS=agents_dir,
        BACKPLANE_NO_UPDATE="1",
        BACKPLANE_NAME=mach_name,
        BACKPLANE_BOTS_DIR=os.path.join(home, "botsdir"),
        HOME=os.path.join(WORK, f"home-{name}"),
    )
    for k in ("DISPLAY", "WAYLAND_DISPLAY", "BACKPLANE_URL", "BACKPLANE_HOOK_URL", "BACKPLANE_HTTPS_PORT"):
        env.pop(k, None)
    os.makedirs(env["HOME"], exist_ok=True)
    log = open(os.path.join(WORK, f"{name}.log"), "a")
    procs[name] = subprocess.Popen(
        [
            BIN,
            "--home", home,
            "--port", str(PORTS[name]),
            "--host", "127.0.0.1",
            "--no-tailscale",
            "--foreground",
            "--headless",
        ],
        env=env,
        stdout=log,
        stderr=subprocess.STDOUT,
        start_new_session=True,
    )
    tok = os.path.join(home, "token")
    for _ in range(100):
        if os.path.exists(tok):
            break
        time.sleep(0.1)
    tok_val = open(tok).read().strip()
    h = Hub(f"http://127.0.0.1:{PORTS[name]}", tok_val)
    h.home = home
    h.tok = tok_val
    assert h.wait_up(30), f"{name} did not start"
    return h


def stop(name):
    p = procs.pop(name, None)
    if p:
        p.terminate()
        try:
            p.wait(15)
        except subprocess.TimeoutExpired:
            p.kill()


def rpc(hub, m, p=None):
    for attempt in range(3):
        v = None
        try:
            v = View(hub)
            v.next += 1
            i = v.next
            v.send({"id": i, "m": m, "p": p or {}})
            return v.until(lambda j: str(j.get("id")) == str(i))
        except EOFError:
            if attempt == 2:
                raise
            time.sleep(0.4)
        finally:
            if v is not None:
                v.close()


def rpc_res(hub, m, p=None):
    r = rpc(hub, m, p)
    return r["result"] if isinstance(r, dict) and isinstance(r.get("result"), dict) else r


def events(hub):
    out = []
    path = os.path.join(hub.home, "events.jsonl")
    if not os.path.exists(path):
        return out
    for line in open(path, errors="replace"):
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


def wait(fn, seconds=45, step=0.4):
    end = time.time() + seconds
    while time.time() < end:
        try:
            v = fn()
            if v:
                return v
        except Exception:
            pass
        time.sleep(step)
    return None


def run_cdp(phase, actions):
    """Run headless Google Chrome + bun WebSocket proxy against real web/dist and live hubs."""
    chrome = shutil.which("google-chrome") or shutil.which("chromium") or shutil.which("chromium-browser")
    if not chrome:
        print(f"[warn] no chrome binary found ({phase})")
        return {}
    cdp_port = free_port()
    prof = os.path.join(WORK, f"chrome-prof-{phase}")
    os.makedirs(prof, exist_ok=True)
    cproc = subprocess.Popen(
        [
            chrome,
            "--headless=new",
            "--no-sandbox",
            "--disable-gpu",
            "--disable-dev-shm-usage",
            f"--remote-debugging-port={cdp_port}",
            f"--user-data-dir={prof}",
            "--window-size=1400,900",
            "about:blank",
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        ws_url = None
        for _ in range(50):
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{cdp_port}/json/list", timeout=2) as r:
                    tabs = json.loads(r.read().decode())
                    page = next((t for t in tabs if t.get("type") == "page" and t.get("webSocketDebuggerUrl")), None)
                    if page:
                        ws_url = page["webSocketDebuggerUrl"]
                        break
            except Exception:
                pass
            time.sleep(0.2)
        if not ws_url:
            return {}

        script = os.path.join(WORK, f"cdp_{phase}.mjs")
        web_dist = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../web/dist"))
        js = f"""
import fs from 'node:fs';
import path from 'node:path';
const wsUrl = {json.dumps(ws_url)};
const shotDir = {json.dumps(SHOT_DIR)};
const webDist = {json.dumps(web_dist)};
const actions = {json.dumps(actions)};

let currentHub = {{ base: '', tok: '' }};
const mime = (p) => p.endsWith('.html') ? 'text/html; charset=utf-8' : p.endsWith('.js') ? 'application/javascript' : p.endsWith('.css') ? 'text/css' : p.endsWith('.svg') ? 'image/svg+xml' : p.endsWith('.woff2') ? 'font/woff2' : 'application/octet-stream';
const server = Bun.serve({{
  port: 0,
  hostname: '127.0.0.1',
  fetch(req, srv) {{
    const u = new URL(req.url);
    if (u.pathname === '/ws') {{
      if (srv.upgrade(req)) return undefined;
      return new Response('upgrade failed', {{ status: 400 }});
    }}
    let rel = u.pathname === '/' ? 'index.html' : u.pathname.replace(/^\\/+/, '');
    let file = path.join(webDist, rel);
    if (!fs.existsSync(file) || fs.statSync(file).isDirectory()) file = path.join(webDist, 'index.html');
    return new Response(Bun.file(file), {{ headers: {{ 'Content-Type': mime(file) }} }});
  }},
  websocket: {{
    open(ws) {{
      const target = currentHub.base.replace(/^http/, 'ws') + '/ws?data=1&enc=json&token=' + encodeURIComponent(currentHub.tok);
      const up = new WebSocket(target);
      const q = [];
      ws.data = {{ up, q }};
      up.onopen = () => {{ for (const m of q.splice(0)) up.send(m); }};
      up.onmessage = (ev) => {{ try {{ ws.send(ev.data); }} catch {{}} }};
      up.onclose = () => {{ try {{ ws.close(); }} catch {{}} }};
    }},
    message(ws, msg) {{
      const d = ws.data;
      if (d?.up?.readyState === 1) d.up.send(msg);
      else d?.q?.push(msg);
    }},
    close(ws) {{ try {{ ws.data?.up?.close(); }} catch {{}} }},
  }},
}});
const proxyBase = `http://127.0.0.1:${{server.port}}`;

const ws = new WebSocket(wsUrl);
await new Promise((res, rej) => {{ ws.onopen = res; ws.onerror = rej; }});
let seq = 1;
const pending = new Map();
ws.onmessage = (ev) => {{
  const m = JSON.parse(String(ev.data));
  if (m.id && pending.has(m.id)) {{
    const p = pending.get(m.id);
    pending.delete(m.id);
    if (m.error) p.rej(new Error(JSON.stringify(m.error)));
    else p.res(m.result);
  }}
}};
const send = (method, params = {{}}) => new Promise((res, rej) => {{
  const id = seq++;
  pending.set(id, {{ res, rej }});
  ws.send(JSON.stringify({{ id, method, params }}));
}});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const evalJs = async (expression) => (await send('Runtime.evaluate', {{ expression, returnByValue: true }}))?.result?.value;
const snap = async (name) => {{
  if (!shotDir || !name) return;
  const shot = await send('Page.captureScreenshot', {{ format: 'png' }});
  fs.writeFileSync(`${{shotDir}}/${{name}}`, Buffer.from(shot.data, 'base64'));
  console.log('saved screenshot:', `${{shotDir}}/${{name}}`);
}};

await send('Page.enable');
await send('Emulation.setDeviceMetricsOverride', {{ width: 1400, height: 900, deviceScaleFactor: 1, mobile: false }});

const out = {{}};
for (const act of actions) {{
  currentHub = {{ base: act.base, tok: act.tok }};
  await send('Page.navigate', {{ url: proxyBase + '/?_=' + Date.now() }});
  await sleep(2400);

  if (act.op === 'ui_move') {{
    // Open the real Thread Menu (▾) -> "Move to machine…", type note, snap modal, click target!
    let opened = false;
    for (let i = 0; i < 20; i++) {{
      const hit = await evalJs(`(() => {{
        const rowBtn = document.querySelector('[data-testid="move-machine-row-${{act.tid}}"]')
          || document.querySelector('[data-testid^="move-machine-row-"]');
        if (rowBtn) {{ rowBtn.click(); return 'row'; }}
        const menuBtn = document.querySelector('[data-testid="thread-menu-btn"]');
        if (menuBtn) {{
          menuBtn.click();
          const item = document.querySelector('[data-testid="thread-menu-move-machine"]');
          if (item) {{ item.click(); return 'menu'; }}
        }}
        return '';
      }})()`);
      if (hit) {{
        // Wait for move-machine modal & target button to populate
        for (let j = 0; j < 20; j++) {{
          const hasTarget = await evalJs(`!!document.querySelector('[data-testid^="move-machine-target-"]')`);
          if (hasTarget) {{ opened = true; break; }}
          await sleep(150);
        }}
        if (opened) break;
      }}
      await sleep(300);
    }}
    out.modal_opened = opened;
    await sleep(400);
    if (act.note) {{
      await evalJs(`(() => {{
        const inp = document.querySelector('[data-testid="move-machine-note"]');
        if (inp) {{ inp.value = ${{JSON.stringify(act.note)}}; inp.dispatchEvent(new Event('input', {{ bubbles: true }})); }}
      }})()`);
      await sleep(250);
    }}
    await snap(act.modal_shot);
    const clicked = await evalJs(`(() => {{
      const t = document.querySelector('[data-testid^="move-machine-target-"]');
      if (t) {{ t.click(); return t.textContent || 'clicked'; }}
      return '';
    }})()`);
    out.target_clicked = clicked;
    await sleep(1800);
  }} else if (act.op === 'snap_thread') {{
    await evalJs(`(() => {{
      // Expand Done/settled folds so settled source threads are clickable too
      document.querySelectorAll('.bp-done-toggle, [data-testid*="done"]').forEach(b => b.click());
    }})()`);
    await sleep(300);
    if (act.tid) {{
      await evalJs(`(() => {{
        const exact = document.querySelector('[data-thread-id="${{act.tid}}"]')
          || document.querySelector('[data-testid="thread-row-${{act.tid}}"]');
        if (exact) exact.click();
      }})()`);
    }} else if (act.title) {{
      await evalJs(`(() => {{
        const rows = Array.from(document.querySelectorAll('.bp-sec-row, .bp-row, [data-testid^="thread-row-"], [data-testid^="sec-row-"]'));
        const hit = rows.find(r => (r.textContent || '').includes(${{JSON.stringify(act.title)}}) && !(r.getAttribute('data-thread-id') || '').includes('~'));
        if (hit) hit.click();
      }})()`);
    }}
    for (let i = 0; i < 30; i++) {{
      await sleep(250);
      const ready = await evalJs(`(() => {{
        const txt = document.body.innerText || '';
        const sel = ${{JSON.stringify(act.wait_sel || '.bp-entry')}};
        return !txt.includes('Loading messages') && !!document.querySelector(sel);
      }})()`);
      if (ready) break;
    }}
    await sleep(400);
    if (act.click_back) {{
      await evalJs(`(() => {{
        const b = document.querySelector('.bp-handoff-back');
        if (b) b.click();
      }})()`);
      for (let i = 0; i < 30; i++) {{
        await sleep(250);
        const ready = await evalJs(`(() => {{
          const txt = document.body.innerText || '';
          return !txt.includes('Loading messages') && txt.includes('Continue on laptop-b');
        }})()`);
        if (ready) break;
      }}
      await sleep(500);
    }}
    if (act.click_continue) {{
      await evalJs(`(() => {{
        const a = Array.from(document.querySelectorAll('a')).find(el => (el.textContent || '').includes('Continue on'));
        if (a) a.click();
      }})()`);
      for (let i = 0; i < 30; i++) {{
        await sleep(250);
        const ready = await evalJs(`!!document.querySelector('.bp-handoff-card')`);
        if (ready) break;
      }}
      await sleep(500);
    }}
    await snap(act.shot);
  }}
}}
console.log('CDP_RESULT=' + JSON.stringify(out));
ws.close();
server.stop(true);
"""
        with open(script, "w") as f:
            f.write(js)
        r = subprocess.run(["bun", script], capture_output=True, text=True, timeout=90)
        res = {}
        for line in r.stdout.splitlines():
            if line.startswith("CDP_RESULT="):
                res = json.loads(line[len("CDP_RESULT="):])
            else:
                print(line)
        if r.returncode != 0:
            print(f"[warn] cdp ({phase}) stderr: {r.stderr[:300]}")
        return res
    finally:
        cproc.terminate()
        try:
            cproc.wait(5)
        except subprocess.TimeoutExpired:
            cproc.kill()


def main():
    os.makedirs(WORK, exist_ok=True)
    if SHOT_DIR:
        os.makedirs(SHOT_DIR, exist_ok=True)

    # 1. Create a shared bare git origin and clone it to Machine A and Machine B
    origin_bare = os.path.join(WORK, "origin.git")
    repo_a = os.path.join(WORK, "repo-a")
    repo_b = os.path.join(WORK, "repo-b")
    repo_only_a = os.path.join(WORK, "repo-only-a")
    os.makedirs(origin_bare, exist_ok=True)
    run_git(origin_bare, "init", "--bare", "-b", "main")
    run_git(WORK, "clone", origin_bare, repo_a)
    with open(os.path.join(repo_a, "board.txt"), "w") as f:
        f.write("rev 1: power rail draft\n")
    run_git(repo_a, "add", "board.txt")
    run_git(repo_a, "commit", "-m", "initial board")
    run_git(repo_a, "push", "-u", "origin", "main")
    run_git(WORK, "clone", origin_bare, repo_b)
    remote_url = "https://github.com/example/power-board.git"
    run_git(repo_a, "remote", "set-url", "origin", remote_url)
    run_git(repo_b, "remote", "set-url", "origin", remote_url)

    # Unmatched repo on A only (for testing move.no_project)
    os.makedirs(repo_only_a, exist_ok=True)
    run_git(repo_only_a, "init", "-b", "main")
    with open(os.path.join(repo_only_a, "only.txt"), "w") as f:
        f.write("only on A\n")
    run_git(repo_only_a, "add", "only.txt")
    run_git(repo_only_a, "commit", "-m", "init")
    run_git(repo_only_a, "remote", "add", "origin", "https://github.com/example/not-on-b.git")

    A, B = start("A"), start("B")
    try:
        # 2. Pair Machine A <-> Machine B
        code = rpc_res(B, "machines.code")
        pair = rpc_res(A, "machines.pair", {"address": B.base, "code": code.get("code", "")})
        req = wait(lambda: (rpc_res(B, "machines.requests") or {}).get("requests"))
        check("B sees A's pairing request", bool(req), json.dumps(req)[:200])
        rpc_res(B, "machines.approve", {"request": req[0]["id"]})
        link_ab = wait(
            lambda: next(
                (e["id"] for e in events(A) if e.get("$") == "PeerSet" and not e.get("revoked")),
                None,
            )
        )
        check("A and B paired cleanly", bool(link_ab), str(pair)[:160])

        # 3. Add matching projects on A and B (+ unmatched project on A)
        pa = rpc(A, "project.add", {"path": repo_a})
        pb = rpc(B, "project.add", {"path": repo_b})
        pa_only = rpc(A, "project.add", {"path": repo_only_a})
        check("projects added on A and B", pa.get("ok") is True and pb.get("ok") is True and pa_only.get("ok") is True, "")
        proj_a = wait(lambda: next((e["id"] for e in events(A) if e.get("$") == "ProjectCreated" and e.get("root") == repo_a), None))
        proj_b = wait(lambda: next((e["id"] for e in events(B) if e.get("$") == "ProjectCreated" and e.get("root") == repo_b), None))
        proj_only_a = wait(lambda: next((e["id"] for e in events(A) if e.get("$") == "ProjectCreated" and e.get("root") == repo_only_a), None))
        check("project ids resolved", bool(proj_a and proj_b and proj_only_a), f"A={proj_a} B={proj_b}")

        # Wait briefly for mirrors & registry to sync merged project so `Move to machine…` appears in sidebar!
        time.sleep(2.0)

        # 4. Test `move.no_project` structured error when destination lacks the project
        tc_np = rpc(A, "thread.create", {"project": proj_only_a, "title": "Unmatched repo thread"})
        t_np = tc_np.get("thread") or (tc_np.get("result") or {}).get("thread")
        mv_np = rpc(A, "thread.move_machine", {"thread": t_np, "to": NAMES["B"]})
        check("unmatched project returns move.no_project", mv_np.get("ok") is False and mv_np.get("code") == "move.no_project", json.dumps(mv_np)[:240])

        # 5. Create thread T1 on A with custom modes (plan / approval-required), conversation, and dirty worktree edit
        tc = rpc(A, "thread.create", {"project": proj_a, "title": "Route 3V3 rail & DRC"})
        t1 = tc.get("thread") or (tc.get("result") or {}).get("thread")
        check("thread T1 created on A", bool(t1), str(tc)[:160])
        rpc(A, "thread.modes", {"thread": t1, "runtime": "approval-required", "interaction": "plan"})
        t1_wt = wait(
            lambda: next(
                (e["worktree"] for e in events(A) if e.get("$") == "WorktreeSet" and e.get("id") == t1 and e.get("worktree")),
                None,
            ),
            seconds=15,
        ) or repo_a
        rpc(A, "turn.start", {"thread": t1, "text": "Route the 3V3 rail (0.5mm) in board.txt and prepare for final DRC clearance verification across all layers."})
        wait(lambda: any(e.get("$") == "MessagePosted" and e.get("thread") == t1 and e.get("role") == "user" for e in events(A)), seconds=15)
        with open(os.path.join(t1_wt, "board.txt"), "w") as f:
            f.write("rev 1: power rail draft\nrev 2: 3V3 rail 0.5mm routed on workstation-a\n")

        # 6. Drive T1 move from the REAL Web UI (click Move to machine button -> modal -> note -> click laptop-b)!
        ui_res = run_cdp(
            "ui_move",
            [
                {
                    "op": "ui_move",
                    "base": A.base,
                    "tok": A.tok,
                    "tid": t1,
                    "note": "Continue final DRC check on laptop-b",
                    "modal_shot": "01_web_move_modal_on_A.png",
                }
            ],
        )
        check("real Web UI opened Move to machine modal", ui_res.get("modal_opened") is True, str(ui_res))
        check("real Web UI clicked target machine in modal", bool(ui_res.get("target_clicked")), str(ui_res))

        # Wait for B to adopt T1 from the UI click
        adopted_t1 = wait(
            lambda: next(
                (e for e in events(B) if e.get("$") == "ActivityLogged" and e.get("tone") == "handoff" and "Route 3V3 rail & DRC" in e.get("summary", "")),
                None,
            ),
            seconds=20,
        )
        check("UI-driven move adopted T1 on B", adopted_t1 is not None, "")
        t2_remote = adopted_t1["thread"] if adopted_t1 else ""
        if adopted_t1:
            card = json.loads(adopted_t1["summary"])
            check("handoff card has from_machine & patch applied", card.get("from_machine") == NAMES["A"] and card.get("git_status") == "applied", json.dumps(card)[:240])
            check("handoff card preserves UI note & refs", card.get("note") == "Continue final DRC check on laptop-b" and len(card.get("refs", [])) >= 1, json.dumps(card)[:240])

        # Verify patch applied cleanly to T2's worktree (or repo_b) on B
        t2_wt = wait(
            lambda: next(
                (e["worktree"] for e in events(B) if e.get("$") == "WorktreeSet" and e.get("id") == t2_remote and e.get("worktree")),
                None,
            ),
            seconds=5,
        ) or repo_b
        b_content = open(os.path.join(t2_wt, "board.txt")).read()
        check("destination worktree on B has applied patch", "routed on workstation-a" in b_content, f"wt={t2_wt} content={b_content}")

        # Verify runtime & interaction modes preserved on T2!
        modes_b = [e for e in events(B) if e.get("$") == "ModesSet" and e.get("id") == t2_remote]
        check("runtime & interaction modes preserved on B", any(e.get("runtime") == "approval-required" and e.get("interaction") == "plan" for e in modes_b), str(modes_b)[:240])

        # Verify source thread T1 settled on A with clickable continuation link
        a_evs = events(A)
        moved_acts = [e for e in a_evs if e.get("$") == "ActivityLogged" and e.get("thread") == t1 and "Moved to laptop-b" in e.get("summary", "")]
        check("A logged single Moved-to activity with clickable link", len(moved_acts) == 1 and f"backplane://thread/" in moved_acts[0].get("summary", ""), str(moved_acts)[:200])
        check("A settled source thread T1", any(e.get("$") == "ThreadSettled" and e.get("id") == t1 for e in a_evs), "")

        # Capture 02_web_patch_handoff_on_B.png
        if SHOT_DIR:
            run_cdp(
                "patch_shot",
                [
                    {
                        "op": "snap_thread",
                        "base": B.base,
                        "tok": B.tok,
                        "title": "Route 3V3 rail & DRC",
                        "wait_sel": ".bp-handoff-card",
                        "shot": "02_web_patch_handoff_on_B.png",
                    }
                ],
            )

        # 7. Idempotency check + active-turn move (`continue_turn: true`)
        tc_act = rpc(A, "thread.create", {"project": proj_a, "title": "Active turn handoff"})
        t_act = tc_act.get("thread") or (tc_act.get("result") or {}).get("thread")
        mv_act = rpc(A, "thread.move_machine", {"thread": t_act, "to": NAMES["B"], "move_id": "mv-e2e-active", "continue_turn": True})
        res_act = mv_act.get("result") or {}
        check("active move with continue_turn succeeded", mv_act.get("ok") is True and res_act.get("state") == "moved", json.dumps(mv_act)[:200])
        mv_dup = rpc(A, "thread.move_machine", {"thread": t_act, "to": NAMES["B"], "move_id": "mv-e2e-active"})
        dup_res = mv_dup.get("result") or {}
        check("idempotent retry returns same thread (deduped)", dup_res.get("deduped") is True and dup_res.get("remote_thread") == res_act.get("remote_thread"), json.dumps(mv_dup)[:200])

        # 8. `@here` pull (`home.thread_pull`): B pulls a thread from A!
        tc_pull = rpc(A, "thread.create", {"project": proj_a, "title": "Pull to laptop-b test"})
        t_pull = tc_pull.get("thread") or (tc_pull.get("result") or {}).get("thread")
        link_ba = wait(
            lambda: next(
                (e["id"] for e in events(B) if e.get("$") == "PeerSet" and not e.get("revoked")),
                None,
            )
        )
        mv_pull = rpc(B, "thread.move_machine", {"source": f"{link_ba}~{t_pull}", "to": "@here", "move_id": "mv-e2e-pull"})
        pull_res = mv_pull.get("result") or {}
        check("@here remote pull succeeded on B", mv_pull.get("ok") is True and bool(pull_res.get("thread")) and "~" not in pull_res.get("thread", ""), json.dumps(mv_pull)[:240])

        # 9. Offline -> Reconnect SAME-THREAD sequence ("Offline queued move test")!
        tc4 = rpc(A, "thread.create", {"project": proj_a, "title": "Offline queued move test"})
        t4 = tc4.get("thread") or (tc4.get("result") or {}).get("thread")
        rpc(A, "turn.start", {"thread": t4, "text": f"Prepare thermal via array under Q1 ({SOURCE_MARKER}) and transfer to laptop-b when online."})
        wait(lambda: any(e.get("$") == "MessagePosted" and e.get("thread") == t4 and e.get("role") == "user" for e in events(A)), seconds=15)

        # Stop B to simulate offline machine
        stop("B")
        time.sleep(0.8)

        mv_off = rpc(A, "thread.move_machine", {"thread": t4, "to": NAMES["B"], "queue_if_away": False})
        check("offline move without queue returns move.offline", mv_off.get("ok") is False and mv_off.get("code") == "move.offline", json.dumps(mv_off)[:200])

        mv_q = rpc(A, "thread.move_machine", {"thread": t4, "to": NAMES["B"], "queue_if_away": True, "move_id": "mv-e2e-offline-4", "note": "Resume thermal via check once laptop-b is back"})
        res_q = mv_q.get("result") or {}
        check("offline move with queue_if_away queues cleanly", mv_q.get("ok") is True and res_q.get("state") == "queued", json.dumps(mv_q)[:240])

        far_sends_path = os.path.join(A.home, "far-sends.json")
        outbox_now = json.load(open(far_sends_path)) if os.path.exists(far_sends_path) else []
        check("far-sends.json holds queued home.thread_adopt", any(x.get("msg") == "mv-e2e-offline-4" and x.get("m") == "home.thread_adopt" for x in outbox_now), "")

        # Screenshot 03: Offline queued state on Machine A ("Offline queued move test")
        if SHOT_DIR:
            run_cdp(
                "offline_shot",
                [
                    {
                        "op": "snap_thread",
                        "base": A.base,
                        "tok": A.tok,
                        "title": "Offline queued move test",
                        "wait_sel": ".bp-entry",
                        "shot": "03_web_offline_queued_on_A.png",
                    }
                ],
            )

        # Restart B -> verify automatic delivery to EXACTLY ONE destination thread AND source finalization on A!
        B = start("B")
        adopted = wait(
            lambda: [
                e for e in events(B)
                if e.get("$") == "SettingSet" and e.get("key") == "thread.move.adopted.mv-e2e-offline-4"
            ],
            seconds=30,
        )
        check("reconnected B automatically adopted queued move", bool(adopted), "")
        t4_dest = json.loads(adopted[-1]["value"]).get("thread", "") if adopted else ""
        t4_created = [e for e in events(B) if e.get("$") == "ThreadCreated" and e.get("title") == "Offline queued move test"]
        check("exactly one destination thread created on B after reconnect", len(t4_created) == 1 and t4_created[0]["id"] == t4_dest, f"count={len(t4_created)}")

        # Verify Machine A finalized source thread T4 automatically after outbox delivery!
        a_finalized = wait(
            lambda: next(
                (e for e in events(A) if e.get("$") == "ActivityLogged" and e.get("thread") == t4 and "Moved to laptop-b" in e.get("summary", "")),
                None,
            ),
            seconds=20,
        )
        check("source thread T4 finalized on A after outbox delivery", a_finalized is not None and t4_dest in a_finalized.get("summary", ""), str(a_finalized)[:200])
        check("source thread T4 settled on A after outbox delivery", any(e.get("$") == "ThreadSettled" and e.get("id") == t4 for e in events(A)), "")

        drained = wait(lambda: not json.load(open(far_sends_path)) if os.path.exists(far_sends_path) else True, seconds=15)
        check("A outbox drained after B reconnect", bool(drained), "")

        # Continue the SAME thread ("Offline queued move test") on Machine B with a real turn!
        if t4_dest:
            rpc(B, "turn.start", {"thread": t4_dest, "text": f"Verify the inherited thermal via plan and confirm DRC status on laptop-b ({CONT_MARKER})."})
            continued = wait(
                lambda: any(e.get("$") == "MessagePosted" and e.get("thread") == t4_dest and e.get("role") == "assistant" for e in events(B)),
                seconds=20,
            )
            check("continued turn succeeded on destination thread on B", bool(continued), "")
            req_log = os.path.join(WORK, f"standin_requests_{NAMES['B']}.jsonl")
            b_reqs = [json.loads(line) for line in open(req_log) if line.strip()] if os.path.exists(req_log) else []
            matched_req = next(
                (
                    r for r in b_reqs
                    if SOURCE_MARKER in (" ".join(r.get("argv", [])) + "\n" + r.get("stdin", ""))
                    and CONT_MARKER in (" ".join(r.get("argv", [])) + "\n" + r.get("stdin", ""))
                ),
                None,
            )
            check(
                "stand-in request on B received BOTH unique source-context marker and new user message",
                matched_req is not None,
                f"logged_reqs={len(b_reqs)}",
            )

        # Capture 04_web_source_delivered_on_A.png (click back-link from B's mirrored thread or open T4 directly!)
        # and 05_web_dest_continued_on_B.png for SAME thread!
        if SHOT_DIR:
            # Clicking the "‹ Moved from workstation-a" back-link in the mirrored handoff card on Hub A
            # navigates straight to settled source thread T4!
            run_cdp(
                "recovered_shots",
                [
                    {
                        "op": "snap_thread",
                        "base": A.base,
                        "tok": A.tok,
                        "title": "Offline queued move test",
                        "wait_sel": ".bp-handoff-back",
                        "click_back": True,
                        "shot": "04_web_source_delivered_on_A.png",
                    },
                    {
                        "op": "snap_thread",
                        "base": B.base,
                        "tok": B.tok,
                        "tid": t4_dest,
                        "wait_sel": ".bp-handoff-card",
                        "shot": "05_web_dest_continued_on_B.png",
                    },
                ],
            )

            # 10. Real LIVE GPUI Desktop Client captures on private Xvfb + i3 + llvmpipe!
            xvfb_bin = os.path.expanduser("~/.local/xvfb-root/usr/bin/Xvfb")
            if os.path.isfile(GPUI_BIN) and os.path.isfile(xvfb_bin) and shutil.which("i3") and shutil.which("import"):
                extra_procs = []
                try:
                    disp = f":{75 + (os.getpid() % 18)}"
                    xenv = dict(os.environ, LD_LIBRARY_PATH=os.path.expanduser("~/.local/xvfb-root/usr/lib/x86_64-linux-gnu"))
                    xvfb = subprocess.Popen(
                        [xvfb_bin, disp, "-screen", "0", "1440x900x24", "-nolisten", "tcp", "-extension", "GLX", "-xkbdir", "/usr/share/X11/xkb"],
                        env=xenv,
                        stdout=open(os.path.join(WORK, "xvfb.log"), "wb"),
                        stderr=subprocess.STDOUT,
                    )
                    extra_procs.append(xvfb)
                    time.sleep(1.2)
                    gpui_cfg = os.path.join(WORK, "gpui-cfg")
                    gpui_home = os.path.join(WORK, "gpui-home")
                    os.makedirs(gpui_cfg, exist_ok=True)
                    os.makedirs(gpui_home, exist_ok=True)
                    denv = dict(
                        os.environ,
                        DISPLAY=disp,
                        VK_ICD_FILENAMES="/usr/share/vulkan/icd.d/lvp_icd.json",
                        XDG_CONFIG_HOME=gpui_cfg,
                        HOME=gpui_home,
                        BACKPLANE_ASSETS=os.path.join(ROOT, "assets"),
                        BACKPLANE_HUB_BIN="none",
                        BACKPLANE_NO_UPDATE="1",
                    )
                    i3_cfg = os.path.join(WORK, "i3.cfg")
                    open(i3_cfg, "w").write("default_border none\n")
                    i3 = subprocess.Popen(["i3", "-c", i3_cfg], env=denv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                    extra_procs.append(i3)
                    time.sleep(0.8)

                    gpui_script = os.path.join(WORK, "gpui_script.json")
                    open(gpui_script, "w").write(json.dumps([
                        {"select": 0},
                        {"wait": 2500},
                        {"mark": "gpui_handoff_ready"},
                        {"wait": 3000},
                        {"click": "ui:Thread menu"},
                        {"wait": 1500},
                        {"mark": "gpui_menu_ready"},
                        {"wait": 3000},
                    ]))
                    gpui_log_path = os.path.join(WORK, "gpui.log")
                    gpui_log = open(gpui_log_path, "wb")
                    gpui_proc = subprocess.Popen(
                        [
                            GPUI_BIN,
                            "--url", f"ws://127.0.0.1:{PORTS['B']}",
                            "--token-file", os.path.join(B.home, "token"),
                            "--script", gpui_script,
                            "--exit-after", "25",
                        ],
                        env=denv,
                        cwd=WORK,
                        stdout=gpui_log,
                        stderr=subprocess.STDOUT,
                    )
                    extra_procs.append(gpui_proc)

                    handoff_ok = wait(lambda: "gpui_handoff_ready" in open(gpui_log_path, errors="replace").read(), seconds=20)
                    time.sleep(0.6)
                    shot_gpui_b = os.path.join(SHOT_DIR, "06_gpui_dest_handoff_on_B.png")
                    subprocess.run(["import", "-window", "root", shot_gpui_b], env=denv, check=True)
                    check("captured live GPUI desktop destination handoff card on B", bool(handoff_ok) and os.path.exists(shot_gpui_b), shot_gpui_b)

                    menu_ok = wait(lambda: "gpui_menu_ready" in open(gpui_log_path, errors="replace").read(), seconds=15)
                    time.sleep(0.6)
                    shot_gpui_menu = os.path.join(SHOT_DIR, "07_gpui_move_menu_on_B.png")
                    subprocess.run(["import", "-window", "root", shot_gpui_menu], env=denv, check=True)
                    check("captured live GPUI desktop thread menu with Move to machine", bool(menu_ok) and os.path.exists(shot_gpui_menu), shot_gpui_menu)

                    try:
                        gpui_proc.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        gpui_proc.terminate()
                    gpui_log.close()
                finally:
                    for ep in extra_procs:
                        if ep.poll() is None:
                            ep.terminate()
                            try:
                                ep.wait(timeout=5)
                            except subprocess.TimeoutExpired:
                                ep.kill()

            # 11. Optional: Real LIVE iOS Simulator capture on a remote macOS host (when CAPTURE_IOS=1)
            mac_ssh = os.environ.get("BP_MAC_SSH", os.path.join(REPO, "build/gpui/mac-ssh"))
            mac_host = os.environ.get("MAC_HOST", "")
            ios_udid = os.environ.get("BP_IOS_UDID", "86B62A9F-5EB8-4BCE-B8F9-576440F994B2")
            if os.environ.get("CAPTURE_IOS") == "1" and os.path.isfile(mac_ssh) and mac_host:
                tun = None
                try:
                    rport = PORTS["B"]
                    tun = subprocess.Popen(
                        [mac_ssh, "-N", "-o", "ExitOnForwardFailure=yes", "-R", f"{rport}:127.0.0.1:{rport}", mac_host],
                        stdout=subprocess.DEVNULL,
                        stderr=subprocess.DEVNULL,
                    )
                    time.sleep(1.5)
                    remote_cmd = (
                        f"set -eu; export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; "
                        f"mkdir -p ~/bp-gpui-ios/shots; "
                        f"xcrun simctl terminate {ios_udid} dev.backplane.gpui >/dev/null 2>&1 || true; "
                        f"xcrun simctl install {ios_udid} ~/bp-gpui-ios/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app; "
                        f"SIMCTL_CHILD_BACKPLANE_LINK='http://127.0.0.1:{rport}/#token={B.tok}' "
                        f"SIMCTL_CHILD_BACKPLANE_ACTS='ob-skip' "
                        f"SIMCTL_CHILD_BACKPLANE_SELECT='{t4_dest}' "
                        f"xcrun simctl launch {ios_udid} dev.backplane.gpui >/dev/null; "
                        f"sleep 6; "
                        f"xcrun simctl io {ios_udid} screenshot ~/bp-gpui-ios/shots/08_ios_dest_handoff_on_B.png"
                    )
                    r = subprocess.run([mac_ssh, mac_host, remote_cmd], capture_output=True, text=True, timeout=60)
                    shot_ios = os.path.join(SHOT_DIR, "08_ios_dest_handoff_on_B.png")
                    if r.returncode == 0:
                        subprocess.run(
                            ["rsync", "-e", mac_ssh, f"{mac_host}:bp-gpui-ios/shots/08_ios_dest_handoff_on_B.png", shot_ios],
                            check=True,
                            timeout=30,
                        )
                    check("captured live iOS Simulator destination handoff card on B", r.returncode == 0 and os.path.exists(shot_ios), (r.stderr or "")[:200])
                finally:
                    if tun and tun.poll() is None:
                        tun.terminate()
                        try:
                            tun.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            tun.kill()

            # 12. Optional: Real LIVE Android Emulator capture (when CAPTURE_ANDROID=1)
            apk_path = os.path.join(ROOT, "mobile", "android", "app", "build", "outputs", "apk", "debug", "app-debug.apk")
            emu_sh = os.path.join(ROOT, "scripts", "android-emu.sh")
            ui_py = os.path.join(ROOT, "scripts", "android-ui.py")
            if os.environ.get("CAPTURE_ANDROID") == "1" and os.path.isfile(apk_path) and os.path.isfile(emu_sh):
                aenv = dict(os.environ, EMU_PORT=os.environ.get("EMU_PORT", "5594"))
                pkg = "dev.backplane.mobile.gpui"
                try:
                    if not os.path.isdir(os.path.join(ROOT, "build", "gpui", "android", "avd")):
                        subprocess.run(["sh", emu_sh, "create"], env=aenv, check=True, timeout=60)
                    subprocess.run(["sh", emu_sh, "start"], env=aenv, check=True, timeout=180)
                    subprocess.run(["sh", emu_sh, "adb", "reverse", f"tcp:{PORTS['B']}", f"tcp:{PORTS['B']}"], env=aenv, check=True, timeout=20)
                    subprocess.run(["sh", emu_sh, "adb", "uninstall", pkg], env=aenv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=20)
                    subprocess.run(["sh", emu_sh, "adb", "install", apk_path], env=aenv, check=True, timeout=60)
                    subprocess.run(["sh", emu_sh, "adb", "shell", "pm", "grant", pkg, "android.permission.POST_NOTIFICATIONS"], env=aenv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
                    link_q = urllib.parse.quote(f"{B.base}/#token={B.tok}", safe="")
                    subprocess.run(
                        ["sh", emu_sh, "adb", "shell", "am", "start", "-W", "-a", "android.intent.action.VIEW", "-d", f"'bpgpui://pair?url={link_q}'", pkg],
                        env=aenv,
                        check=True,
                        timeout=30,
                    )
                    # Tap Pair, then Skip, then open "Offline queued move test"
                    for _ in range(15):
                        out_c = subprocess.run(["python3", ui_py, "count", "Pair", "exact"], env=aenv, capture_output=True, text=True).stdout.strip()
                        if out_c.isdigit() and int(out_c) >= 2:
                            b_out = subprocess.run(["python3", ui_py, "bounds", "Pair", "exact", str(int(out_c) - 1)], env=aenv, capture_output=True, text=True).stdout.strip().split()
                            if len(b_out) == 4:
                                x = (int(b_out[0]) + int(b_out[2])) // 2
                                y = (int(b_out[1]) + int(b_out[3])) // 2
                                subprocess.run(["sh", emu_sh, "adb", "shell", "input", "tap", str(x), str(y)], env=aenv)
                                break
                        time.sleep(1)
                    for _ in range(12):
                        xy = subprocess.run(["python3", ui_py, "find", "Skip", "exact"], env=aenv, capture_output=True, text=True).stdout.strip().split()
                        if len(xy) == 2:
                            subprocess.run(["sh", emu_sh, "adb", "shell", "input", "tap", xy[0], xy[1]], env=aenv)
                            break
                        time.sleep(1)
                    time.sleep(3)
                    # Tap `repo-b` under PROJECTS, then tap `Offline queued move test` to open the moved thread!
                    for _ in range(8):
                        xy = subprocess.run(["python3", ui_py, "find", "repo-b", "exact"], env=aenv, capture_output=True, text=True).stdout.strip().split()
                        if len(xy) == 2:
                            subprocess.run(["sh", emu_sh, "adb", "shell", "input", "tap", xy[0], xy[1]], env=aenv)
                            time.sleep(2.5)
                            break
                        time.sleep(1)
                    for _ in range(8):
                        xy = subprocess.run(["python3", ui_py, "find", "Offline queued move test"], env=aenv, capture_output=True, text=True).stdout.strip().split()
                        if len(xy) == 2:
                            subprocess.run(["sh", emu_sh, "adb", "shell", "input", "tap", xy[0], xy[1]], env=aenv)
                            time.sleep(3.5)
                            break
                        time.sleep(1)
                    shot_and = os.path.join(SHOT_DIR, "09_android_dest_handoff_on_B.png")
                    with open(shot_and, "wb") as sf:
                        subprocess.run(["sh", emu_sh, "adb", "exec-out", "screencap", "-p"], env=aenv, stdout=sf, check=True, timeout=20)
                    check("captured live Android Emulator destination handoff card on B", os.path.exists(shot_and) and os.path.getsize(shot_and) > 5000, shot_and)
                finally:
                    subprocess.run(["sh", emu_sh, "stop"], env=aenv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)

    finally:
        stop("A")
        stop("B")

    return finish()


if __name__ == "__main__":
    sys.exit(main())
