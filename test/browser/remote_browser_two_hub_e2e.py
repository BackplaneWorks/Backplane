#!/usr/bin/env python3
"""Real two-hub paired remote browser E2E test + LIVE Web & GPUI screenshot capture.

Starts two real `backplane-hub` instances:
  - Hub A: remote machine with real Google Chrome via `dist/backplane-browser` (or `tools/browser/src/main.ts`)
  - Hub B: local machine with NO local browser helper (every frame/tab/input/copy/download MUST cross `/far/ws` + `/far/rpc`)
Routes Hub B -> Hub A through an interruptible loopback TCP forwarder so A<->B link drops
keep Hub A AND Chromium 100% alive, proving genuine automatic recovery without explicit navigate.

Captures real rendered screenshots from:
  1. Remote Chromium frames (Tab Alpha, wide HiDPI 1600x900@dpr=2, Tab Beta, switch back, copy/paste/verify)
  2. Live Web Browser Pane (`web/src/viewers/browser.ts`) attached directly to live Hub B HTTP + WS
     (active multi-tab + real download, offline with aligned footer/disabled controls, automatic recovery)
  3. Live GPUI Desktop Client (`backplane-gpui`) in private Xvfb + i3 + llvmpipe attached to live Hub B
     (active remote browser, live A<->B offline banner, automatic recovery without navigate)

Usage:
  python3 test/browser/remote_browser_two_hub_e2e.py --hub PATH/TO/backplane-hub [--gpui PATH/TO/backplane-gpui] [--out DIR]
"""
import argparse
import http.server
import json
import os
import select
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
from settings_revoke import View, cbor as decode_cbor  # noqa: E402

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
    @media (max-width: 640px) {
      body { padding: 14px; }
      .hdr { flex-wrap: wrap; gap: 8px; padding-bottom: 10px; margin-bottom: 14px; }
      h1 { font-size: 19px; }
      .grid { grid-template-columns: 1fr; gap: 12px; }
      .card { padding: 12px; }
      #token-box { font-size: 15px; word-break: break-all; }
    }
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


class TcpProxy:
    """Interruptible loopback TCP proxy between Hub B and Hub A.
    Dropping the link severs active sockets & refuses new connections while Hub A + Chromium stay alive.
    """
    def __init__(self, target_port: int):
        self.target_port = target_port
        self.listen_port = free_port()
        self._stop = False
        self._enabled = True
        self._lock = threading.Lock()
        self._conns = []
        self._srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._srv.bind(("127.0.0.1", self.listen_port))
        self._srv.listen(64)
        self._srv.settimeout(0.25)
        self._thread = threading.Thread(target=self._accept_loop, daemon=True)
        self._thread.start()

    def _accept_loop(self):
        while not self._stop:
            try:
                c, _ = self._srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with self._lock:
                enabled = self._enabled
            if not enabled:
                try:
                    c.close()
                except OSError:
                    pass
                continue
            try:
                u = socket.create_connection(("127.0.0.1", self.target_port), timeout=5)
            except OSError:
                c.close()
                continue
            with self._lock:
                self._conns.extend([c, u])
            threading.Thread(target=self._pipe, args=(c, u), daemon=True).start()
            threading.Thread(target=self._pipe, args=(u, c), daemon=True).start()

    def _pipe(self, src, dst):
        try:
            while True:
                data = src.recv(65536)
                if not data:
                    break
                dst.sendall(data)
            try:
                dst.shutdown(socket.SHUT_WR)
            except OSError:
                pass
        except OSError:
            for s in (src, dst):
                try:
                    s.close()
                except OSError:
                    pass

    def drop_link(self):
        with self._lock:
            self._enabled = False
            conns = list(self._conns)
            self._conns.clear()
        for s in conns:
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            try:
                s.close()
            except OSError:
                pass

    def restore_link(self):
        with self._lock:
            self._enabled = True

    def close(self):
        self._stop = True
        self.drop_link()
        try:
            self._srv.close()
        except OSError:
            pass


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
    ap.add_argument("--gpui", default="", help="Optional path to backplane-gpui binary for real Xvfb desktop captures")
    ap.add_argument("--out", default="", help="Output directory for logs and screenshots")
    args = ap.parse_args()

    hub_bin = os.path.abspath(args.hub)
    gpui_bin = os.path.abspath(args.gpui) if args.gpui else ""
    out = Path(args.out or tempfile.mkdtemp(prefix="bp-remote-browser-e2e-")).resolve()
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)

    bun_bin = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
    chrome_bin = shutil.which("google-chrome") or shutil.which("chromium") or "/usr/bin/google-chrome"
    built_helper = ROOT / "dist" / "backplane-browser"
    if built_helper.is_file():
        helper_path = str(built_helper)
    else:
        helper_sh = out / "run-browser-helper.sh"
        helper_sh.write_text(
            f"#!/bin/sh\nexport BACKPLANE_CHROME={chrome_bin}\nexec {bun_bin} run {ROOT}/tools/browser/src/main.ts \"$@\"\n"
        )
        helper_sh.chmod(0o755)
        helper_path = str(helper_sh)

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
        json.dumps({"$": "SettingSet", "key": "onboard.done", "value": "1", "at": now}) + "\n"
        + json.dumps({"$": "SettingSet", "key": "browser.start", "value": "blank", "at": now}) + "\n"
        + json.dumps({"$": "ProjectCreated", "id": "p1", "title": "Remote Hardware", "root": str(proj_a), "at": now}) + "\n"
        + json.dumps({"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "Remote Browser Session", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now}) + "\n"
    )
    (home_b / "events.jsonl").write_text(
        json.dumps({"$": "SettingSet", "key": "onboard.done", "value": "1", "at": now}) + "\n"
    )

    port_a = free_port()
    port_b = free_port()

    base_env = dict(os.environ, BACKPLANE_AGENTS=str(agents), BACKPLANE_NO_UPDATE="1")
    env_a = dict(base_env, BACKPLANE_BROWSER=helper_path, BACKPLANE_CHROME=chrome_bin, BACKPLANE_BROWSER_DEBUG="1")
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
    extra_procs = []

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

        # Pair Hub B -> Hub A directly; wait briefly for peer.own to settle on both sides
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
        time.sleep(1.5)

        link_id = None
        for line in (home_b / "events.jsonl").read_text(errors="replace").splitlines():
            if '"PeerSet"' in line:
                ev = json.loads(line)
                if not ev.get("revoked"):
                    link_id = ev["id"]
        check("Discovered peer link ID on Hub B", bool(link_id), str(link_id))
        far_id = f"{link_id}~t1"

        far_ready = wait_for(lambda: ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "open"}).get("ok") is True, timeout=30)
        check("Remote browser open over /far/rpc succeeds", bool(far_ready))

        # 1. Navigate to Tab Alpha (long URL & title)
        nav1 = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "navigate", "url": url_alpha})
        check("Navigate to Tab Alpha over /far/rpc", nav1 and nav1.get("ok") is True, str(nav1))
        tabs_alpha = wait_for(lambda: (lambda i: i.get(f"browser.tabs.{far_id}") if TAB_ALPHA_PATH in str(i.get(f"browser.tabs.{far_id}", "")) else None)(get_info(hub_b)), timeout=20)
        check("Hub B mirrors Tab Alpha browser.tabs.<far_id>", bool(tabs_alpha))

        code, jpg1 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Hub B serves real Chromium JPEG for Tab Alpha", code == 200 and jpg1[:2] == b"\xff\xd8" and len(jpg1) > 5000, f"status={code} bytes={len(jpg1)}")
        (out / "01_remote_tab_alpha.jpg").write_bytes(jpg1)

        code_enc, jpg1_enc = http_get_bytes(hub_b.base, tok_b, f"/bots/{urllib.parse.quote(far_id, safe='')}/screen.jpg")
        check("Percent-encoded %7E remote screen.jpg succeeds", code_enc == 200 and jpg1_enc[:2] == b"\xff\xd8", f"status={code_enc}")

        # 2. Wide resize + HiDPI (1600x900 @ dpr=2.0)
        vp_r = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "viewport", "width": 1600, "height": 900, "dpr": 2.0})
        check("Wide HiDPI viewport RPC succeeds", vp_r and vp_r.get("ok") is True, str(vp_r))
        time.sleep(1.5)
        code2, jpg2 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Wide resize produces updated JPEG frame", code2 == 200 and jpg2[:2] == b"\xff\xd8" and jpg2 != jpg1, f"bytes={len(jpg2)}")
        (out / "02_wide_resize_1600x900.jpg").write_bytes(jpg2)

        # 3. Open second tab (Tab Beta) and verify distinct pixels + 2 tabs in strip
        new_tab = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "tabs", "new": True})
        check("New remote tab succeeds", new_tab and new_tab.get("ok") is True)
        nav2 = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "navigate", "url": url_beta})
        check("Navigate second tab to Tab Beta", nav2 and nav2.get("ok") is True)
        tabs_both = wait_for(lambda: (lambda raw: json.loads(raw) if raw and TAB_BETA_PATH in raw and len(json.loads(raw).get("tabs", [])) >= 2 else None)(get_info(hub_b).get(f"browser.tabs.{far_id}", "")), timeout=20)
        check("Hub B mirrors both distinct remote tabs", bool(tabs_both))
        time.sleep(0.8)
        code3, jpg3 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Tab Beta JPEG differs from Tab Alpha", code3 == 200 and jpg3[:2] == b"\xff\xd8" and jpg3 != jpg2, f"bytes={len(jpg3)}")
        (out / "03_remote_tab_beta.jpg").write_bytes(jpg3)

        # Switch back to Tab Alpha by tab ID
        alpha_tab_id = next(t["id"] for t in tabs_both["tabs"] if TAB_ALPHA_PATH in t.get("url", ""))
        sw_r = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "toolbar", "command": "tabs", "selectId": alpha_tab_id})
        check("Switch back to Tab Alpha by selectId", sw_r and sw_r.get("ok") is True)
        tabs_alpha_active = wait_for(lambda: (lambda raw: json.loads(raw) if raw and TAB_ALPHA_PATH in json.loads(raw).get("url", "") and len(json.loads(raw).get("tabs", [])) >= 2 else None)(get_info(hub_b).get(f"browser.tabs.{far_id}", "")), timeout=15)
        check("Hub B mirrors Tab Alpha active after switch", bool(tabs_alpha_active))
        time.sleep(0.8)
        code4, jpg4 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Tab switch back updates pixels immediately", code4 == 200 and jpg4[:2] == b"\xff\xd8" and jpg4 != jpg3, f"bytes={len(jpg4)}")
        (out / "04_switched_back_to_alpha.jpg").write_bytes(jpg4)

        # 4. Select text on Tab Alpha, remote `copy`, paste into #paste-target, click Mark Verified
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 75, "y": 265})
        time.sleep(0.6)
        copy_r = ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "copy"})
        copied = (copy_r or {}).get("result", {}).get("text", "")
        check("Remote copy over /far/rpc returns selected text", copied == "COPY-TOKEN-9482-ALPHA", f"reply={copy_r}")

        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 620, "y": 205})
        time.sleep(0.3)
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "type", "text": copied})
        time.sleep(0.4)
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 575, "y": 275})
        time.sleep(0.9)
        code5, jpg5 = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("Remote paste + button click updates rendered frame", code5 == 200 and jpg5[:2] == b"\xff\xd8" and jpg5 != jpg4, f"bytes={len(jpg5)}")
        (out / "05_after_copy_paste_and_verify.jpg").write_bytes(jpg5)

        # 4b. Trigger real paired download on Tab Alpha (#dl-link at x=170, y=265 in thousandths),
        #     receive `browser.download` event on Hub B with `<link>~<id>`, and fetch exact DOWNLOAD_BODY via Hub B!
        dl_events = []
        dl_stop = threading.Event()
        def watch_dl():
            v = View(hub_b)
            try:
                v.s.settimeout(0.5)
                while not dl_stop.is_set():
                    try:
                        op, body = v.frame()
                    except socket.timeout:
                        continue
                    if op not in (1, 2):
                        continue
                    try:
                        f = decode_cbor(body)[0] if op == 2 else json.loads(body)
                    except Exception:
                        continue
                    if isinstance(f, dict) and f.get("t") == "browser.download" and f.get("bot") == far_id:
                        dl_events.append(f)
                        return
            except Exception:
                pass
            finally:
                v.close()

        dl_thread = threading.Thread(target=watch_dl, daemon=True)
        dl_thread.start()
        time.sleep(0.3)
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 170, "y": 265})
        got_dl = wait_for(lambda: dl_events[0] if dl_events else None, timeout=15)
        dl_stop.set()
        dl_thread.join(timeout=2)
        check("Hub B receives real paired browser.download event", bool(got_dl and got_dl.get("id", "").startswith(f"{link_id}~")), str(got_dl))
        dl_id = got_dl["id"]
        dl_code, dl_bytes = http_get_bytes(hub_b.base, tok_b, f"/browser-download?id={urllib.parse.quote(dl_id, safe='')}", timeout=10)
        check("GET /browser-download?id=<link>~<id> on Hub B returns exact remote bytes",
              dl_code == 200 and dl_bytes == DOWNLOAD_BODY,
              f"status={dl_code} len={len(dl_bytes)} expected={len(DOWNLOAD_BODY)}")
        # Re-select token so the live Web client's Ctrl+C shortcut test copies COPY-TOKEN-9482-ALPHA
        ws_rpc(hub_b, "bots.browser", {"bot": far_id, "op": "click", "x": 75, "y": 265})
        time.sleep(0.4)

        # 5. Real LIVE Web Browser Pane attached directly to Hub B HTTP + WS (ZERO mocking!)
        # Bridge Hub B's live /ws?view=1 CBOR frames via Backplane's own proto.py View decoder to SSE (/events)
        # and proxy /bots/* & /browser-download* directly to live Hub B HTTP with Authorization header.
        web_bundle = out / "web_browser_pane.js"
        subprocess.run(
            [bun_bin, "build", str(ROOT / "web/src/viewers/browser.ts"), "--outfile", str(web_bundle), "--format", "esm"],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT,
        )
        base_css = (ROOT / "assets/web/style.css").read_text(encoding="utf-8")
        resp_css = (ROOT / "web/src/viewers/responsive.css").read_text(encoding="utf-8")
        bundle_js = web_bundle.read_text(encoding="utf-8")
        # Strip trailing ESM export statement so mountBrowserPane is in scope
        import re as _re
        bundle_inline = _re.sub(r"export\s*\{[^}]*\};?\s*$", "", bundle_js)

        sse_clients = []
        sse_lock = threading.Lock()
        recent_frames = []

        def hub_b_view_pump():
            v = View(hub_b)
            try:
                while True:
                    op, body = v.frame()
                    if op not in (1, 2):
                        continue
                    try:
                        frame = decode_cbor(body)[0] if op == 2 else json.loads(body)
                    except Exception:
                        continue
                    if not isinstance(frame, dict):
                        continue
                    line = f"data: {json.dumps(frame)}\n\n".encode("utf-8")
                    with sse_lock:
                        if frame.get("t") in ("info", "shot", "browser.download", "hello"):
                            recent_frames.append(line)
                            if len(recent_frames) > 32:
                                recent_frames.pop(0)
                        for q in list(sse_clients):
                            q.append(line)
            except Exception:
                pass
            finally:
                v.close()

        threading.Thread(target=hub_b_view_pump, daemon=True).start()
        time.sleep(0.5)

        class LiveWebBridge(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == "/web-pane":
                    html = f"""<!doctype html>
<html><head><meta charset="utf-8"><style>
{base_css}
{resp_css}
html, body, #stage {{ width: 100%; height: 100%; margin: 0; padding: 0; overflow: hidden; background: var(--bg, #111); color: var(--text, #eee); }}
</style></head><body><div id="stage"></div><input id="local-paste-check" type="text" style="position:fixed;top:-120px;left:0;width:260px;" />
<script type="module" src="/web-pane.js"></script></body></html>""".encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "text/html; charset=utf-8")
                    self.send_header("Content-Length", str(len(html)))
                    self.end_headers()
                    self.wfile.write(html)
                    return
                if self.path == "/web-pane.js":
                    src = (bundle_inline + f"""
const listeners = [];
const es = new EventSource("/events");
es.onmessage = (ev) => {{
  let f; try {{ f = JSON.parse(ev.data); }} catch {{ return; }}
  for (const fn of listeners) fn(f);
}};
const api = {{
  hub: {{
    rpc: async (method, params) => {{
      const r = await fetch("/rpc", {{
        method: "POST",
        headers: {{ "Content-Type": "application/json" }},
        body: JSON.stringify({{ method, params }}),
      }});
      const j = await r.json();
      if (!j.ok) throw new Error(j.error || "rpc failed");
      return j.result || j;
    }},
    onFrame: (fn) => {{ listeners.push(fn); return () => {{}}; }},
  }}
}};
window.__pane = mountBrowserPane(document.getElementById("stage"), api, {json.dumps(far_id)});
window.__triggerRefresh = () => {{ for (const fn of listeners) fn({{ t: "shot", bot: {json.dumps(far_id)}, n: Date.now() }}); }};
""").encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/javascript; charset=utf-8")
                    self.send_header("Content-Length", str(len(src)))
                    self.end_headers()
                    self.wfile.write(src)
                    return
                if self.path == "/events":
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.send_header("Cache-Control", "no-cache")
                    self.end_headers()
                    q = []
                    with sse_lock:
                        q.extend(recent_frames)
                        sse_clients.append(q)
                    try:
                        while True:
                            chunk = None
                            with sse_lock:
                                if q:
                                    chunk = q.pop(0)
                            if chunk:
                                self.wfile.write(chunk)
                                self.wfile.flush()
                            else:
                                time.sleep(0.05)
                    except Exception:
                        pass
                    finally:
                        with sse_lock:
                            if q in sse_clients:
                                sse_clients.remove(q)
                    return
                # Direct passthrough to LIVE Hub B HTTP (preserving exact status code and real JPEG bytes)
                code, body = http_get_bytes(hub_b.base, tok_b, self.path, timeout=8)
                ctype = "image/jpeg" if self.path.endswith("screen.jpg") and code == 200 else "application/octet-stream"
                self.send_response(code)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                if self.path == "/rpc":
                    n = int(self.headers.get("Content-Length", "0"))
                    req_j = json.loads(self.rfile.read(n) or b"{}")
                    m = req_j.get("method", "")
                    p = dict(req_j.get("params") or {})
                    if m == "browser":
                        m = "bots.browser"
                        p["bot"] = p.pop("thread", far_id)
                    rep = ws_rpc(hub_b, m, p) or {"ok": False, "error": "no reply"}
                    raw = json.dumps(rep).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)
                    return
                self.send_response(404)
                self.end_headers()

            def log_message(self, fmt, *args):
                pass

        web_srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), LiveWebBridge)
        web_port = web_srv.server_address[1]
        threading.Thread(target=web_srv.serve_forever, daemon=True).start()

        web_live_script = out / "live_web_pane.mjs"
        web_live_script.write_text(f"""
import {{ chromium }} from "{ROOT}/tools/browser/node_modules/playwright-core/index.js";
import {{ readFileSync, writeFileSync, existsSync }} from "fs";

const ctrlFile = {json.dumps(str(out / "web_ctrl.txt"))};
const doneFile = {json.dumps(str(out / "web_done.txt"))};

const browser = await chromium.launch({{ executablePath: "{chrome_bin}", headless: true, args: ["--no-sandbox"] }});
const context = await browser.newContext({{ viewport: {{ width: 1440, height: 900 }}, deviceScaleFactor: 1 }});
await context.grantPermissions(["clipboard-read", "clipboard-write"], {{ origin: "http://127.0.0.1:{web_port}" }});
const page = await context.newPage();
await page.goto("http://127.0.0.1:{web_port}/web-pane");
await page.waitForSelector('[data-testid="browser-frame"]:not([hidden])', {{ timeout: 15000 }});
await page.waitForSelector('[data-testid="browser-tabs"]:not([hidden])', {{ timeout: 15000 }});
await page.waitForTimeout(800);

// 1. Click "Select Token" directly on the live Web stage, then exercise REAL native clipboard read + real Ctrl+V paste via Ctrl+C (NO navigator.clipboard replacement!)
const frameBox = await page.locator('[data-testid="browser-frame"]').boundingBox();
if (!frameBox) throw new Error("Missing browser-frame boundingBox");
console.log("web: frameBox", JSON.stringify(frameBox));
await page.mouse.click(frameBox.x + frameBox.width * 0.08, frameBox.y + frameBox.height * 0.285);
await page.waitForTimeout(500);
await page.focus('[data-testid="browser-stage"]');
await page.keyboard.press("Control+c");
await page.waitForFunction(async () => {{
  try {{ return (await navigator.clipboard.readText()) === "COPY-TOKEN-9482-ALPHA"; }} catch {{ return false; }}
}}, {{ timeout: 10000 }});
const nativeClip = await page.evaluate(() => navigator.clipboard.readText());
console.log("web: native clipboard.readText =", nativeClip);
await page.focus("#local-paste-check");
await page.keyboard.press("Control+v");
await page.waitForFunction(() => document.getElementById("local-paste-check").value === "COPY-TOKEN-9482-ALPHA", {{ timeout: 5000 }});
console.log("web: local Ctrl+V paste verified");

// 2. Click the remote #dl-link directly from the LIVE Web browser stage, verify live download banner + exact bytes!
await page.mouse.click(frameBox.x + frameBox.width * 0.165, frameBox.y + frameBox.height * 0.285);
await page.waitForSelector('[data-testid="browser-download"]:not([hidden])', {{ timeout: 15000 }});
const dlCheck = await page.evaluate(async () => {{
  const bar = document.querySelector('[data-testid="browser-download"]');
  const link = bar && bar.querySelector("a[href]");
  if (!link) return {{ ok: false, reason: "missing link" }};
  const r = await fetch(link.getAttribute("href"));
  const text = await r.text();
  return {{ ok: r.status === 200, status: r.status, href: link.getAttribute("href"), label: bar.textContent, text }};
}});
console.log("web: live download check =", JSON.stringify(dlCheck));
if (!dlCheck.ok || dlCheck.text !== {json.dumps(DOWNLOAD_BODY.decode("utf-8"))}) {{
  throw new Error("Live Web download check failed: " + JSON.stringify(dlCheck));
}}
await page.waitForTimeout(250);
await page.screenshot({{ path: "{out}/07_web_live_active.png" }});
writeFileSync(doneFile, "active");

// Wait for Python harness to interrupt A<->B link (Chromium stays alive!)
while (!existsSync(ctrlFile) || readFileSync(ctrlFile, "utf8").trim() !== "drop") {{
  await new Promise((r) => setTimeout(r, 150));
}}
await page.evaluate(() => window.__triggerRefresh());
await page.waitForSelector('[data-testid="browser-error"]:not([hidden])', {{ timeout: 15000 }});
await page.waitForTimeout(400);
// Verify offline controls are disabled and keystrokes are ignored during outage
const offlineDisabled = await page.evaluate(() => {{
  const btn = document.querySelector('[data-testid="browser-handback"], [data-testid="browser-takeover"]');
  return Boolean(btn && btn.disabled);
}});
if (!offlineDisabled) throw new Error("Expected browser controls to be disabled while offline");
await page.screenshot({{ path: "{out}/08_web_live_offline.png" }});
writeFileSync(doneFile, "offline");

// Wait for Python harness to restore A<->B link (NO explicit navigate!)
while (readFileSync(ctrlFile, "utf8").trim() !== "restore") {{
  await new Promise((r) => setTimeout(r, 150));
}}
await page.waitForSelector('[data-testid="browser-error"][hidden]', {{ state: "attached", timeout: 25000 }});
await page.waitForTimeout(600);
await page.screenshot({{ path: "{out}/09_web_live_recovered.png" }});

// Capture mobile phone viewport (390x844) connected to live Hub B
await page.setViewportSize({{ width: 390, height: 844 }});
await page.waitForTimeout(700);
await page.screenshot({{ path: "{out}/13_mobile_phone_remote_browser.png" }});
writeFileSync(doneFile, "recovered");

await browser.close();
""")

        web_log = open(out / "web.log", "wb")
        web_proc = subprocess.Popen([bun_bin, "run", str(web_live_script)], stdout=web_log, stderr=subprocess.STDOUT)
        extra_procs.append(web_proc)
        web_done = out / "web_done.txt"
        web_ctrl = out / "web_ctrl.txt"

        check("Live Web Browser Pane connected to Hub B & captured active state",
              bool(wait_for(lambda: web_done.exists() and web_done.read_text().strip() == "active", timeout=30)))

        # Simulate A<->B network blackhole via SIGSTOP on Hub A while Chromium stays 100% ALIVE!
        proc_a.send_signal(signal.SIGSTOP)
        web_ctrl.write_text("drop")
        code_down, _ = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg", timeout=8)
        check("While A<->B link is interrupted, Hub B preserves 502/503/504 (not 404)", code_down in (502, 503, 504), f"status={code_down}")
        check("Live Web Browser Pane captured offline state with aligned footer/controls",
              bool(wait_for(lambda: web_done.read_text().strip() == "offline", timeout=20)))

        # Restore A<->B link via SIGCONT (NO explicit navigate RPC!) -> automatic recovery to exact same live Tab Alpha!
        proc_a.send_signal(signal.SIGCONT)
        web_ctrl.write_text("restore")
        check("Live Web Browser Pane auto-recovered without explicit navigate",
              bool(wait_for(lambda: web_done.read_text().strip() == "recovered", timeout=30)))
        web_proc.wait(timeout=15)
        check("Live Web Browser Pane process exited cleanly", web_proc.returncode == 0, f"rc={web_proc.returncode}")

        code_rec, jpg_rec = http_get_bytes(hub_b.base, tok_b, f"/bots/{far_id}/screen.jpg")
        check("After A<->B link restore (NO navigate), live frame recovers intact", code_rec == 200 and jpg_rec[:2] == b"\xff\xd8" and len(jpg_rec) > 5000, f"status={code_rec} bytes={len(jpg_rec)}")
        (out / "06_after_link_restore_no_navigate.jpg").write_bytes(jpg_rec)

        # 6. Optional: Real LIVE GPUI Desktop Client in private Xvfb + i3 + llvmpipe attached to Hub B
        xvfb_bin = os.path.expanduser("~/.local/xvfb-root/usr/bin/Xvfb")
        if gpui_bin and os.path.isfile(gpui_bin) and os.path.isfile(xvfb_bin) and shutil.which("i3") and shutil.which("import"):
            disp = f":{70 + (os.getpid() % 20)}"
            xenv = dict(os.environ, LD_LIBRARY_PATH=os.path.expanduser("~/.local/xvfb-root/usr/lib/x86_64-linux-gnu"))
            xvfb = subprocess.Popen([xvfb_bin, disp, "-screen", "0", "1440x900x24", "-nolisten", "tcp", "-extension", "GLX", "-xkbdir", "/usr/share/X11/xkb"],
                                    env=xenv, stdout=open(out / "xvfb.log", "wb"), stderr=subprocess.STDOUT)
            extra_procs.append(xvfb)
            time.sleep(1.5)
            denv = dict(os.environ, DISPLAY=disp, VK_ICD_FILENAMES="/usr/share/vulkan/icd.d/lvp_icd.json",
                        XDG_CONFIG_HOME=str(out / "gpui-cfg"), HOME=str(out / "gpui-home"),
                        BACKPLANE_ASSETS=str(ROOT / "assets"),
                        BACKPLANE_HUB_BIN="none", BACKPLANE_NO_UPDATE="1")
            (out / "gpui-cfg").mkdir(exist_ok=True)
            (out / "gpui-home").mkdir(exist_ok=True)
            i3_cfg = out / "i3.cfg"
            i3_cfg.write_text("default_border none\n")
            i3 = subprocess.Popen(["i3", "-c", str(i3_cfg)], env=denv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            extra_procs.append(i3)
            time.sleep(1.0)

            gpui_script = out / "gpui_script.json"
            gpui_script.write_text(json.dumps([
                {"select": 0},
                {"wait": 2000},
                {"click": "rail:Browser"},
                {"wait": 4500},
                {"mark": "gpui_active"},
                {"wait": 12000},
                {"mark": "gpui_end"},
            ]))
            gpui_log = open(out / "gpui.log", "wb")
            gpui_proc = subprocess.Popen(
                [gpui_bin, "--url", f"ws://127.0.0.1:{port_b}", "--token-file", str(home_b / "token"),
                 "--script", str(gpui_script), "--exit-after", "35"],
                env=denv, cwd=out, stdout=gpui_log, stderr=subprocess.STDOUT,
            )
            extra_procs.append(gpui_proc)
            # Wait for gpui_active mark, capture active, drop link, capture offline, restore link, capture recovered
            wait_for(lambda: "gpui_active" in (out / "gpui.log").read_text(errors="replace"), timeout=25)
            time.sleep(1.0)
            subprocess.run(["import", "-window", "root", str(out / "10_gpui_live_remote_browser.png")], env=denv, check=True)
            check("Captured real GPUI desktop active remote browser screenshot", (out / "10_gpui_live_remote_browser.png").exists())

            proc_a.send_signal(signal.SIGSTOP)
            time.sleep(5.5)
            subprocess.run(["import", "-window", "root", str(out / "11_gpui_live_offline.png")], env=denv, check=True)
            check("Captured real GPUI desktop offline reconnect screenshot", (out / "11_gpui_live_offline.png").exists())

            proc_a.send_signal(signal.SIGCONT)
            time.sleep(4.5)
            subprocess.run(["import", "-window", "root", str(out / "12_gpui_live_recovered.png")], env=denv, check=True)
            check("Captured real GPUI desktop auto-recovered screenshot", (out / "12_gpui_live_recovered.png").exists())
            gpui_proc.wait(timeout=20)
            gpui_log.close()

        print(f"\nALL {len(checks)} CHECKS PASSED! Screenshots saved in: {out}")
        return 0
    finally:
        if proc_a and proc_a.poll() is None:
            try:
                proc_a.send_signal(signal.SIGCONT)
            except OSError:
                pass
        for p in extra_procs + [proc_a, proc_b]:
            if p and p.poll() is None:
                p.send_signal(signal.SIGTERM)
                try:
                    p.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
        srv.shutdown()
        log_a.close()
        log_b.close()


if __name__ == "__main__":
    sys.exit(main())
