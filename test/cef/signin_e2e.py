#!/usr/bin/env python3
"""signin_e2e.py CLIENT HUB BROWSER: "Sign in with your browser" end to end on a private Xvfb (docs/browser-gpui-cef.md, Signing in).
A local site gives an HttpOnly session cookie and a local-storage token to BROWSER (an installed Chrome, Edge, Brave or Chromium), whose window then closes
itself, as a person would close it. The embedded page must come back signed in, by both, and a cookie of another site must stay behind.
With GOOGLE=1 the site opens Google's real sign-in page in a popup instead (needs the network): the line's button must send the site, not Google, to BROWSER,
and the session must reach the tab that opened the popup, which closes. Real browser, temp profiles, no account. Artifacts in $OUT (default: a new folder in $TMPDIR)."""
import http.server, json, os, pathlib, shutil, socket, subprocess, sys, tempfile, threading, time
client, hub, browser = map(os.path.abspath, sys.argv[1:4])
root = pathlib.Path(__file__).resolve().parents[2]
out = pathlib.Path(os.environ.get("OUT") or tempfile.mkdtemp(prefix="bp-signin-")); out.mkdir(parents=True, exist_ok=True)
def port():
    with socket.socket() as s: s.bind(("127.0.0.1", 0)); return s.getsockname()[1]
google = os.environ.get("GOOGLE") == "1"; starts = []
class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        ok = "sid=secret" in (self.headers.get("Cookie") or "")
        self.send_response(200); self.send_header("Content-Type", "text/html")
        if self.path == "/start": starts.append(1)
        if self.path == "/start" and len(starts) == 1:   # the embedded page's visit; the browser's own visit after it signs in
            body = "<title>start</title><body style='margin:0'><button style='width:400px;height:300px' onclick=\"window.open('https://accounts.google.com/')\">Sign in with Google</button>"
        elif self.path in ("/login", "/start"):
            self.send_header("Set-Cookie", "sid=secret; HttpOnly; Path=/; SameSite=Lax")   # a session cookie: it dies with the browser
            body = "<title>login</title><script>localStorage.token='tok';sessionStorage.close=1;setTimeout(()=>location.replace('/home'),500)</script>"
        elif self.path == "/home":
            # the browser's own window closes (session storage stays where it was made: the embedded page has none)
            body = "<title>home</title><script>document.title='cookie:%s token:'+(localStorage.token||'none');if(sessionStorage.close)setTimeout(()=>window.close(),3000)</script>" % ok
        else: body = ""
        self.end_headers(); self.wfile.write(body.encode())
site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site); threading.Thread(target=site.serve_forever, daemon=True).start()
url = f"http://localhost:{site.server_port}"
procs = []
def run(name, args, **env):
    e = {k: v for k, v in os.environ.items() if k not in ("BACKPLANE_AGENT_OWNER", "WAYLAND_DISPLAY")}; e.update(env)
    p = subprocess.Popen(args, env=e, stdout=open(out / f"{name}.log", "wb"), stderr=subprocess.STDOUT, start_new_session=True); procs.append(p); return p
code = 1
try:
    for d in ("home", "bin", "fakehome", "proj"): (out / d).mkdir(exist_ok=True)
    for a in ("claude", "codex", "grok", "muse"): (out / "bin" / a).write_text("#!/bin/sh\nexit 1\n"); (out / "bin" / a).chmod(0o755)
    (out / "home/events.jsonl").write_text("".join(json.dumps(e, separators=(",", ":")) + "\n" for e in [
        {"$": "ProjectCreated", "id": "p1", "title": "signin", "root": str(out / "proj"), "at": 1},
        {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "browser", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": 1}]))
    xv = shutil.which("Xvfb"); xlib = ""
    for d in (os.environ.get("XVFB_ROOT", ""), os.path.expanduser("~/.cache/xvfb-root"), os.path.expanduser("~/.local/xvfb-root")):
        if not xv and d and os.access(d + "/usr/bin/Xvfb", os.X_OK): xv, xlib = d + "/usr/bin/Xvfb", d + "/usr/lib/x86_64-linux-gnu"
    r, w = os.pipe(); os.set_inheritable(w, True)
    x = subprocess.Popen([xv, "-displayfd", str(w), "-screen", "0", "1440x900x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], pass_fds=[w], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env={**os.environ, "LD_LIBRARY_PATH": xlib}, start_new_session=True); procs.append(x)
    display = ":" + os.read(r, 16).decode().strip(); hp = port()
    common = dict(HOME=str(out / "fakehome"), XDG_CACHE_HOME=str(out / "fakehome/.cache"), BACKPLANE_NO_UPDATE="1")
    run("hub", [hub, "--home", str(out / "home"), "--port", str(hp), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], BACKPLANE_AGENTS=str(out / "bin"), **common)
    for _ in range(100):
        try: socket.create_connection(("127.0.0.1", hp), 1).close(); break
        except OSError: time.sleep(0.2)
    begin = [{"select": 0}, {"wait": 1500}, {"click": "rail:Browser"}, {"wait": 9000}, {"cef": {"goto": url + ("/start" if google else "/home")}}, {"wait": 4000}, {"cef": {"report": True}}]
    ask = [{"cef": {"click": [100, 100]}}, {"wait": 14000}] if google else [{"cef": {"signin": url + "/login"}}]
    (out / "script.json").write_text(json.dumps(begin + ask + [{"wait": 16000}, {"cef": {"report": True}}, {"wait": 500}]))
    rt = os.environ.get("BACKPLANE_CEF") or os.path.expanduser("~/.cache/backplane/cef-runtime/154.0.34")
    icd = next(iter(sorted(pathlib.Path("/usr/share/vulkan/icd.d").glob("lvp_icd*.json"))), "")
    c = run("client", [client, "--url", f"http://127.0.0.1:{hp}", "--token-file", str(out / "home/token"), "--script", str(out / "script.json"), "--exit-after", "70"], DISPLAY=display, LD_LIBRARY_PATH=rt, BACKPLANE_CEF=rt,
        BACKPLANE_CEF_NO_GPU="1", BACKPLANE_CEF_PROFILE=str(out / "cef-profile"), BACKPLANE_SIGNIN_BROWSER=browser, VK_ICD_FILENAMES=str(icd), LP_NUM_THREADS="2",
        BACKPLANE_GPUI_ASSETS=os.environ.get("E2E_ASSETS", str(pathlib.Path(client).parent / "assets")), **common)
    if google:   # the line's button, pressed as a person does (no window manager: the window and so the button are always at this place)
        for _ in range(200):
            if '"cef_address":"https://accounts.google.com' in (out / "client.log").read_text(errors="replace"): break
            time.sleep(0.2)
        time.sleep(3)
        if shutil.which("import"): subprocess.run(["import", "-display", display, "-window", "root", str(out / "refused.png")])
        subprocess.run([sys.executable, str(pathlib.Path(__file__).with_name("xinput.py")), "click", "1264", "111"], env={**os.environ, "DISPLAY": display})
    if shutil.which("import"):   # a picture while the sign-in window is open
        for _ in range(150):
            if (out / "signin-profile/Default").exists(): time.sleep(2); subprocess.run(["import", "-display", display, "-window", "root", str(out / "going.png")]); break
            time.sleep(0.2)
    c.wait(90)
    log = (out / "client.log").read_text(errors="replace")
    titles = [json.loads(l[l.index("{"):]).get("title") for l in log.splitlines() if '"non_white_samples"' in l]
    checks = [("the embedded page starts signed out", titles[:1] == ["start" if google else "cookie:False token:none"]),
              ("the browser's window closed and its session came back", '"cef_signin":"1 cookies"' in log),
              ("the embedded page is signed in, by cookie and by local storage", titles[-1:] == ["cookie:True token:tok"]),
              ("the profile is private", (out / "signin-profile").is_dir() and oct((out / "signin-profile").stat().st_mode)[-3:] == "700")]
    if google: checks.append(("the popup closed and its opener has the page", '"tabs":1' in [l for l in log.splitlines() if '"non_white_samples"' in l][-1]))
    for name, ok in checks: print("PASS" if ok else "FAIL", name)
    if not all(ok for _, ok in checks): print("titles", titles, "artifacts", out)
    code = 0 if all(ok for _, ok in checks) else 1
finally:
    for p in reversed(procs):
        if p.poll() is None: p.terminate()
    for p in procs:
        try: p.wait(5)
        except subprocess.TimeoutExpired: p.kill()
sys.exit(code)
