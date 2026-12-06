#!/usr/bin/env python3
"""Real two-hub paired remote browser E2E test + screenshot capture.

Starts two real `backplane-hub` instances (Hub A = remote machine with real Chromium via
`tools/browser/src/main.ts`, Hub B = local machine with NO local browser helper), pairs them
over real `/far/ws` + `/far/rpc`, exercises the full remote browser lifecycle across a static
multi-tab fixture, and captures real rendered screenshots for visual inspection.

Usage:
  python3 test/browser/remote_browser_two_hub_e2e.py --hub PATH/TO/backplane-hub [--out DIR]
"""
import argparse
import http.server
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "test" / "e2e" / "pairing"))
from proto import Hub  # noqa: E402
from settings_revoke import View  # noqa: E402

TAB_ALPHA_PATH = "/tab-alpha/very-long-segment-for-address-bar-and-title-truncation-check/hardware-release-dashboard-2026"
TAB_BETA_PATH = "/tab-beta/schematic-review-checklist-and-power-budget-calculator"
DOWNLOAD_PATH = "/download/spec-sheet.txt"
DOWNLOAD_BODY = b"BACKPLANE-REMOTE-SPEC-v1\nBoard: Rev-C\nStatus: Verified\n"

TAB_ALPHA_HTML = """<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Alpha Telemetry Dashboard — Very Long Remote Tab Title For Header Truncation Verification</title>
  <style>
    * { box-sizing: border-box; margin: 0; padding: 0; font-family: system-ui, -apple-system, sans-serif; }
    body { background: #0f172a; color: #e2e8f0; padding: 28px 36px; min-height: 100vh; }
    .hdr { display: flex; justify-content: space-between; align-items: center; border-bottom: 2px solid #38bdf8; padding-bottom: 14px; margin-bottom: 22px; }
    .badge { background: #0284c7; color: #fff; font-weight: 700; padding: 6px 12px; font-size: 13px; letter-spacing: 0.04em; }
    h1 { font-size: 26px; color: #f8fafc; }
    .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 20px; }
    .card { background: #1e293b; border: 1px solid #334155; padding: 18px; }
    .card h2 { font-size: 15px; color: #38bdf8; margin-bottom: 10px; text-transform: uppercase; letter-spacing: 0.05em; }
    #token-box { font-family: monospace; font-size: 18px; background: #020617; color: #4ade80; padding: 10px 14px; border: 1px solid #166534; user-select: all; margin-bottom: 12px; }
    .row { display: flex; gap: 10px; align-items: center; margin-top: 10px; }
    button, a.btn { background: #2563eb; color: #fff; border: none; padding: 10px 16px; font-size: 14px; font-weight: 600; cursor: pointer; text-decoration: none; display: inline-block; }
    button.ok { background: #16a34a; }
    input[type=text] { width: 100%; padding: 10px 12px; font-size: 15px; font-family: monospace; background: #020617; color: #f8fafc; border: 1px solid #475569; margin-top: 8px; }
    #status { margin-top: 14px; font-size: 15px; font-weight: 600; color: #fbbf24; }
    #viewport-info { margin-top: 10px; font-family: monospace; font-size: 13px; color: #94a3b8; }
  </style>
</head>
<body>
  <div class="hdr">
    <h1>Alpha Telemetry Dashboard (Tab 1 — Indigo)</h1>
    <span class="badge">REMOTE HUB A · CHROMIUM LIVE</span>
  </div>
  <div class="grid">
    <div class="card">
      <h2>Selectable Remote Token</h2>
      <div id="token-box">COPY-TOKEN-9482-ALPHA</div>
      <div class="row">
        <button id="select-btn" onclick="selectToken()">Select Token</button>
        <a id="dl-link" class="btn" href="/download/spec-sheet.txt" download="spec-sheet.txt">Download Spec Sheet</a>
      </div>
      <div id="viewport-info"></div>
    </div>
    <div class="card">
      <h2>Remote Paste &amp; Verification</h2>
      <label for="paste-target">Paste copied text here:</label>
      <input id="paste-target" type="text" placeholder="Waiting for remote paste..." />
      <div class="row">
        <button id="verify-btn" class="ok" onclick="markVerified()">Mark Verified</button>
      </div>
      <div id="status">Status: Pending verification</div>
    </div>
  </div>
  <script>
    function selectToken() {
      const el = document.getElementById('token-box');
      const range = document.createRange();
      range.selectNodeContents(el);
      const sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(range);
      document.getElementById('status').textContent = 'Status: Token selected for remote copy';
    }
    function markVerified() {
      const v = document.getElementById('paste-target').value;
      document.getElementById('status').textContent = 'Status: VERIFIED (' + (v || 'empty') + ')';
      document.getElementById('status').style.color = '#4ade80';
    }
    function updVp() {
      document.getElementById('viewport-info').textContent =
        'Viewport: ' + window.innerWidth + 'x' + window.innerHeight + ' @ dpr=' + window.devicePixelRatio;
    }
    window.addEventListener('resize', updVp);
    updVp();
  </script>
</body>
</html>
"""

TAB_BETA_HTML = """<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Beta Schematic Checklist — Second Distinct Remote Tab</title>
  <style>
    * { box-sizing: border-box; margin: 0; padding: 0; font-family: system-ui, -apple-system, sans-serif; }
    body { background: #1c1917; color: #fef3c7; padding: 28px 36px; min-height: 100vh; }
    .hdr { display: flex; justify-content: space-between; align-items: center; border-bottom: 2px solid #f59e0b; padding-bottom: 14px; margin-bottom: 22px; }
    .badge { background: #d97706; color: #fff; font-weight: 700; padding: 6px 12px; font-size: 13px; }
    h1 { font-size: 26px; color: #fde68a; }
    table { width: 100%; border-collapse: collapse; margin-top: 16px; background: #292524; }
    th, td { border: 1px solid #44403c; padding: 10px 14px; text-align: left; font-size: 14px; }
    th { background: #451a03; color: #fcd34d; }
    .ok { color: #4ade80; font-weight: 700; }
  </style>
</head>
<body>
  <div class="hdr">
    <h1>Beta Schematic Checklist (Tab 2 — Amber)</h1>
    <span class="badge">SECOND REMOTE TAB · ACTIVE</span>
  </div>
  <table>
    <thead><tr><th>Rail</th><th>Nominal</th><th>Measured</th><th>Status</th></tr></thead>
    <tbody>
      <tr><td>+3V3_MAIN</td><td>3.30 V</td><td>3.31 V</td><td class="ok">PASS</td></tr>
      <tr><td>+5V0_USB</td><td>5.00 V</td><td>4.98 V</td><td class="ok">PASS</td></tr>
      <tr><td>+1V8_CORE</td><td>1.80 V</td><td>1.80 V</td><td class="ok">PASS</td></tr>
    </tbody>
  </table>
</body>
</html>
"""


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


class FixtureHandler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith("/tab-alpha"):
            body = TAB_ALPHA_HTML.encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path.startswith("/tab-beta"):
            body = TAB_BETA_HTML.encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path.startswith("/download/"):
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", 'attachment; filename="spec-sheet.txt"')
            self.send_header("Content-Length", str(len(DOWNLOAD_BODY)))
            self.end_headers()
            self.wfile.write(DOWNLOAD_BODY)
        else:
            self.send_response(404)
            self.end_headers()

    def log_message(self, fmt, *args):
        pass


def wait_hub(port, proc, log_path, timeout=45):
    t0 = time.time()
    while time.time() - t0 < timeout:
        if proc.poll() is not None:
            raise RuntimeError(f"hub exited {proc.returncode}: {log_path.read_text(errors='replace')[-2000:]}")
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/hello", timeout=1).read()
            return
        except Exception:
            time.sleep(0.25)
    raise RuntimeError(f"hub on port {port} did not answer /hello in {timeout}s")


def ws_rpc(hub, method, params=None):
    v = View(hub)
    try:
        v.next += 1
        req_id = v.next
        v.send({"id": req_id, "m": method, "p": params or {}})
        return v.until(lambda j: str(j.get("id")) == str(req_id))
    finally:
        v.close()


def wait_for(fn, timeout=25, step=0.25):
    t0 = time.time()
    while time.time() - t0 < timeout:
        r = fn()
        if r:
            return r
        time.sleep(step)
    return None


def http_get_bytes(base, token, path, timeout=10):
    req = urllib.request.Request(f"{base}{path}", headers={"Authorization": f"Bearer {token}"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def get_info(hub):
    v = View(hub)
    try:
        frame = v.until(lambda j: j.get("t") == "info")
        return (frame or {}).get("info", {})
    finally:
        v.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--hub", required=True, help="Path to backplane-hub binary")
    ap.add_argument("--out", default="", help="Output directory for logs and screenshots")
    args = ap.parse_args()

    hub_bin = os.path.abspath(args.hub)
    out = Path(args.out or tempfile.mkdtemp(prefix="bp-remote-browser-e2e-")).resolve()
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)

    # Wrapper script that runs tools/browser/src/main.ts via bun + real google-chrome
    bun_bin = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
    chrome_bin = shutil.which("google-chrome") or shutil.which("chromium") or "/usr/bin/google-chrome"
    helper_sh = out / "run-browser-helper.sh"
    helper_sh.write_text(
        f"#!/bin/sh\nexport BACKPLANE_CHROME={chrome_bin}\nexec {bun_bin} run {ROOT}/tools/browser/src/main.ts \"$@\"\n"
    )
    helper_sh.chmod(0o755)

    # Start static fixture server
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FixtureHandler)
    fport = srv.server_address[1]
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url_alpha = f"http://127.0.0.1:{fport}{TAB_ALPHA_PATH}"
    url_beta = f"http://127.0.0.1:{fport}{TAB_BETA_PATH}"

    home_a = out / "home-a"
    home_b = out / "home-b"
    proj_a = out / "proj-a"
    proj_b = out / "proj-b"
    agents = out / "agents"
    for d in (home_a, home_b, proj_a, proj_b, agents):
        d.mkdir(parents=True)

    now = int(time.time())
    (home_a / "events.jsonl").write_text(
        json.dumps({"$": "SettingSet", "key": "browser.start", "value": "blank", "at": now}) + "\n"
        + json.dumps({"$": "ProjectCreated", "id": "p1", "title": "Remote Hardware", "root": str(proj_a), "at": now}) + "\n"
        + json.dumps({"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "Remote Browser Session", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now}) + "\n"
    )

    port_a = free_port()
    port_b = free_port()
    base_env = dict(os.environ, BACKPLANE_AGENTS=str(agents), BACKPLANE_NO_UPDATE="1")
    env_a = dict(base_env, BACKPLANE_BROWSER=str(helper_sh), BACKPLANE_CHROME=chrome_bin, BACKPLANE_BROWSER_DEBUG="1")
    env_b = dict(base_env, BACKPLANE_BROWSER="/nonexistent-local-helper")

    log_a = open(out / "hub-a.log", "wb")
    log_b = open(out / "hub-b.log", "wb")

    def start_hub(home, port, proj, env, logf):
        return subprocess.Popen(
            [hub_bin, "--home", str(home), "--port", str(port), "--host", "127.0.0.1", "--no-tailscale", "--foreground"],
            cwd=proj, env=env, stdout=logf, stderr=subprocess.STDOUT,
        )

    proc_a = start_hub(home_a, port_a, proj_a, env_a, log_a)
    proc_b = start_hub(home_b, port_b, proj_b, env_b, log_b)

    checks = []
    def check(name, ok, detail=""):
        checks.append((name, bool(ok), detail))
        print(f"[{'PASS' if ok else 'FAIL'}] {name}" + (f" :: {detail}" if detail else ""))
        if not ok:
            raise AssertionError(f"Check failed: {name} :: {detail}")

    try:
        wait_hub(port_a, proc_a, out / "hub-a.log")
        wait_hub(port_b, proc_b, out / "hub-b.log")
        tok_a = (home_a / "token").read_text().strip()
        tok_b = (home_b / "token").read_text().strip()
        hub_a = Hub(f"http://127.0.0.1:{port_a}", tok_a)
        hub_b = Hub(f"http://127.0.0.1:{port_b}", tok_b)

        # Pair Hub B -> Hub A
        code_r = ws_rpc(hub_a, "machines.code")
        check("Hub A creates pairing code", code_r and len(str(code_r.get("code", ""))) == 8, str(code_r))
        pair_r = ws_rpc(hub_b, "machines.pair", {"address": hub_a.base, "code": code_r["code"]})
        check("Hub B initiates pairing", pair_r and pair_r.get("attempt"), str(pair_r))
        reqs = wait_for(lambda: (ws_rpc(hub_a, "machines.requests") or {}).get("requests"))
        check("Hub A receives pairing request", bool(reqs), str(reqs))
        app_r = ws_rpc(hub_a, "machines.approve", {"request": reqs[0]["id"]})
        check("Hub A approves pairing", app_r and app_r.get("ok") is True, str(app_r))
        st = wait_for(lambda: (lambda r: r if r and r.get("state") == "linked" else None)(
            ws_rpc(hub_b, "machines.attempt", {"attempt": pair_r["attempt"]})
        ))
        check("Hub B reaches linked state", bool(st), str(st))

        # Discover link ID from Hub B's events.jsonl
        link_id = None
        for line in (home_b / "events.jsonl").read_text(errors="replace").splitlines():
            if '"PeerSet"' in line:
                ev = json.loads(line)
                if not ev.get("revoked"):
                    link_id = ev["id"]
        check("Discovered peer link ID on Hub B", bool(link_id), str(link_id))
        far_id = f"{link_id}~t1"

        # Wait for far thread to be visible on Hub B
        far_ready = wait_for(lambda: ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "open"}).get("ok") is True, timeout=30)
        check("Remote browser open over /far/rpc succeeds", bool(far_ready))

        # 1. Navigate to Tab Alpha (long URL & title)
        nav1 = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "navigate", "url": url_alpha})
        check("Navigate to Tab Alpha over /far/rpc", nav1 and nav1.get("ok") is True, str(nav1))

        tabs_alpha = wait_for(lambda: (lambda i: i.get(f"browser.tabs.{far_id}") if TAB_ALPHA_PATH in str(i.get(f"browser.tabs.{far_id}", "")) else None)(get_info(hub_b)), timeout=20)
        check("Hub B mirrors Tab Alpha browser.tabs.<far_id>", bool(tabs_alpha), str(tabs_alpha)[:180])

        code, jpg1 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Hub B serves real Chromium JPEG for Tab Alpha", code == 200 and jpg1[:2] == b"\xff\xd8" and len(jpg1) > 5000, f"status={code} bytes={len(jpg1)}")
        (out / "01_remote_tab_alpha.jpg").write_bytes(jpg1)

        code_enc, jpg1_enc = http_get_bytes(hub_b.base, tok_b, f"/bots/{urllib.parse.quote(far_id, safe='')}/screen.jpg")
        check("Percent-encoded %7E remote screen.jpg succeeds", code_enc == 200 and jpg1_enc[:2] == b"\xff\xd8", f"status={code_enc}")

        # 2. Wide resize + HiDPI (1600x900 @ dpr=2.0) -> immediate crisp frame via shotNow
        vp_r = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "viewport", "width": 1600, "height": 900, "dpr": 2.0})
        check("Wide HiDPI viewport RPC succeeds", vp_r and vp_r.get("ok") is True, str(vp_r))
        time.sleep(1.5)
        code2, jpg2 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Wide resize produces updated JPEG frame", code2 == 200 and jpg2[:2] == b"\xff\xd8" and jpg2 != jpg1, f"bytes={len(jpg2)}")
        (out / "02_wide_resize_1600x900.jpg").write_bytes(jpg2)

        # 3. Open second tab (Tab Beta) and verify distinct pixels + 2 tabs in strip
        new_tab = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "tabs", "new": True})
        check("New remote tab succeeds", new_tab and new_tab.get("ok") is True, str(new_tab))
        nav2 = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "navigate", "url": url_beta})
        check("Navigate second tab to Tab Beta", nav2 and nav2.get("ok") is True, str(nav2))

        tabs_both = wait_for(lambda: (lambda raw: json.loads(raw) if raw and TAB_BETA_PATH in raw and len(json.loads(raw).get("tabs", [])) >= 2 else None)(get_info(hub_b).get(f"browser.tabs.{far_id}", "")), timeout=20)
        check("Hub B mirrors both distinct remote tabs", bool(tabs_both), str(tabs_both)[:200])
        time.sleep(0.8)
        code3, jpg3 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Tab Beta JPEG differs from Tab Alpha", code3 == 200 and jpg3[:2] == b"\xff\xd8" and jpg3 != jpg2, f"bytes={len(jpg3)}")
        (out / "03_remote_tab_beta.jpg").write_bytes(jpg3)

        # Switch back to Tab Alpha by tab ID
        alpha_tab_id = next(t["id"] for t in tabs_both["tabs"] if TAB_ALPHA_PATH in t.get("url", ""))
        sw_r = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "tabs", "selectId": alpha_tab_id})
        check("Switch back to Tab Alpha by selectId", sw_r and sw_r.get("ok") is True, str(sw_r))
        tabs_alpha_active = wait_for(lambda: (lambda raw: json.loads(raw) if raw and TAB_ALPHA_PATH in json.loads(raw).get("url", "") and len(json.loads(raw).get("tabs", [])) >= 2 else None)(get_info(hub_b).get(f"browser.tabs.{far_id}", "")), timeout=15)
        check("Hub B mirrors Tab Alpha active after switch", bool(tabs_alpha_active), str(tabs_alpha_active)[:200])
        time.sleep(0.8)
        code4, jpg4 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Tab switch back updates pixels immediately", code4 == 200 and jpg4[:2] == b"\xff\xd8" and jpg4 != jpg3, f"bytes={len(jpg4)}")
        (out / "04_switched_back_to_alpha.jpg").write_bytes(jpg4)

        # 4. Select text on Tab Alpha, remote `copy` over /far/rpc, paste into #paste-target, click Mark Verified
        # Click "Select Token" button (approx x=95, y=240 in 1600x900 -> thousandths x=70, y=265)
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 75, "y": 265})
        time.sleep(0.6)
        copy_r = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "copy"})
        copied = (copy_r or {}).get("result", {}).get("text", "")
        check("Remote copy over /far/rpc returns selected text", copied == "COPY-TOKEN-9482-ALPHA", f"reply={copy_r}")

        # Click #paste-target (right column input: x=620, y=205 in thousandths), type copied text, click Mark Verified (x=575, y=275)
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 620, "y": 205})
        time.sleep(0.3)
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "type", "text": copied})
        time.sleep(0.4)
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 575, "y": 275})
        time.sleep(0.9)
        code5, jpg5 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Remote paste + button click updates rendered frame", code5 == 200 and jpg5[:2] == b"\xff\xd8" and jpg5 != jpg4, f"bytes={len(jpg5)}")
        (out / "05_after_copy_paste_and_verify.jpg").write_bytes(jpg5)

        # 5. Verify takeover drive state mirrored on Hub B, then handback
        info_now = get_info(hub_b)
        check("Hub B mirrors drive.<far_id> == takeover", info_now.get(f"drive.{far_id}") == "takeover", str(info_now.get(f"drive.{far_id}")))
        hb_r = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "handback"})
        check("Remote handback succeeds", hb_r and hb_r.get("ok") is True, str(hb_r))
        hb_cleared = wait_for(lambda: get_info(hub_b).get(f"drive.{far_id}", "") == "", timeout=10)
        check("Hub B clears drive.<far_id> after handback", bool(hb_cleared))

        # 6. Disconnect & Reconnect sequence: stop Hub A, verify offline 404 on Hub B, restart Hub A, verify recovery
        proc_a.send_signal(signal.SIGTERM)
        proc_a.wait(timeout=15)
        code_down, _ = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg", timeout=5)
        check("While Hub A is offline, Hub B fails cleanly (no hang)", code_down != 200, f"status={code_down}")

        # Restart Hub A on same home & port
        proc_a = start_hub(home_a, port_a, proj_a, env_a, log_a)
        wait_hub(port_a, proc_a, out / "hub-a.log")

        # Wait for /far/ws reconnect and re-open Tab Alpha
        reopened = wait_for(lambda: ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "navigate", "url": url_alpha}).get("ok") is True, timeout=30)
        check("After Hub A reconnect, remote navigate recovers automatically", bool(reopened))
        time.sleep(1.0)
        code6, jpg6 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("After reconnect, live JPEG frame and drive state recover", code6 == 200 and jpg6[:2] == b"\xff\xd8" and len(jpg6) > 5000, f"status={code6} bytes={len(jpg6)}")
        (out / "06_after_reconnect_recovery.jpg").write_bytes(jpg6)

        info_rec = get_info(hub_b)
        check("After reconnect, drive.<far_id> re-syncs to takeover", info_rec.get(f"drive.{far_id}") == "takeover", str(info_rec.get(f"drive.{far_id}")))

        # 7. Capture real rendered Web Browser Pane screenshots (mountBrowserPane from web/src/viewers/browser.ts)
        web_bundle = out / "web_browser_pane.js"
        subprocess.run(
            [bun_bin, "build", str(ROOT / "web/src/viewers/browser.ts"), "--outfile", str(web_bundle), "--format", "esm"],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT,
        )
        web_shot_script = out / "capture_web_pane.mjs"
        web_shot_script.write_text(f"""
import {{ chromium }} from "{ROOT}/tools/browser/node_modules/playwright-core/index.js";
import {{ readFileSync }} from "fs";

const baseCss = readFileSync("{ROOT}/assets/web/style.css", "utf8");
const respCss = readFileSync("{ROOT}/web/src/viewers/responsive.css", "utf8");
const bundleJs = readFileSync("{web_bundle}", "utf8");
const tabsPayload = {json.dumps(json.dumps(tabs_alpha_active))};
const threadId = {json.dumps(far_id)};
const imgB64 = readFileSync("{out}/05_after_copy_paste_and_verify.jpg").toString("base64");

const browser = await chromium.launch({{ executablePath: "{chrome_bin}", headless: true, args: ["--no-sandbox"] }});
const page = await browser.newPage({{ viewport: {{ width: 1440, height: 900 }}, deviceScaleFactor: 1 }});

let failFetch = false;
await page.route("**/bots/*/screen.jpg", async (route) => {{
  if (failFetch) {{
    await route.abort("connectionfailed");
    return;
  }}
  await route.fulfill({{ status: 200, contentType: "image/jpeg", body: Buffer.from(imgB64, "base64") }});
}});

await page.route("http://127.0.0.1/web-pane", async (route) => {{
  await route.fulfill({{
    status: 200,
    contentType: "text/html; charset=utf-8",
    body: `<!doctype html>
<html><head><meta charset="utf-8"><style>
${{baseCss}}
${{respCss}}
html, body, #stage {{ width: 100%; height: 100%; margin: 0; padding: 0; overflow: hidden; background: var(--bg, #111); color: var(--text, #eee); }}
</style></head><body><div id="stage"></div></body></html>`,
  }});
}});
await page.goto("http://127.0.0.1/web-pane");

await page.addScriptTag({{
  type: "module",
  content: bundleJs.replace(/export\\s*\\{{[^}}]*\\}};?\\s*$/, "") + `
window.__listeners = [];
const api = {{
  hub: {{
    rpc: async () => ({{ ok: true }}),
    onFrame: (fn) => {{ window.__listeners.push(fn); return () => {{}}; }},
  }}
}};
window.__pane = mountBrowserPane(document.getElementById("stage"), api, ${{JSON.stringify(threadId)}});
window.__emit = (f) => {{ for (const fn of window.__listeners) fn(f); }};
`
}});

await page.waitForSelector('[data-testid="browser-frame"]:not([hidden])', {{ timeout: 10000 }});
await page.evaluate(({{ tabsJson, tid }}) => {{
  window.__emit({{ t: "info", info: {{ ["browser.tabs." + tid]: tabsJson, ["drive." + tid]: "takeover" }} }});
  window.__emit({{ t: "browser.download", bot: tid, id: "link1~d1", name: "spec-sheet.txt", bytes: 49 }});
}}, {{ tabsJson: tabsPayload, tid: threadId }});
await page.waitForTimeout(300);
await page.screenshot({{ path: "{out}/07_web_remote_browser_active.png" }});

failFetch = true;
await page.evaluate((tid) => {{
  window.__emit({{ t: "shot", bot: tid, n: 999 }});
}}, threadId);
await page.waitForSelector('[data-testid="browser-error"]:not([hidden])', {{ timeout: 5000 }});
await page.waitForTimeout(200);
await page.screenshot({{ path: "{out}/08_web_remote_browser_offline.png" }});

await browser.close();
""")
        subprocess.run([bun_bin, "run", str(web_shot_script)], check=True)
        check("Captured real rendered Web Browser Pane screenshots", (out / "07_web_remote_browser_active.png").exists() and (out / "08_web_remote_browser_offline.png").exists())

        print(f"\nALL {len(checks)} CHECKS PASSED! Screenshots saved in: {out}")
        return 0
    finally:
        for p in (proc_a, proc_b):
            if p and p.poll() is None:
                p.send_signal(signal.SIGTERM)
                try:
                    p.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
        srv.shutdown()
        log_a.close()
        log_b.close()


if __name__ == "__main__":
    sys.exit(main())
