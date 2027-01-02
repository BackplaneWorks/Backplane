"""Check the archive's baked credentials offline, then exercise its real sender on loopback."""
import contextlib
import datetime
import hashlib
import hmac
import http.server
import json
import os
from pathlib import Path
import re
import runpy
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time

assets = runpy.run_path(str(Path(__file__).with_name("backplane-verify-release-assets.py")))
VERSION = r"[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}(-[0-9A-Za-z.]{1,32})?"
PREVIOUS = "0.0.0"
REQUIRED = {"install", "update", "active"}
COUNTERS = {"threads_created", "user_messages", "assistant_messages", "bot_messages", "bot_wakes",
            "input_tokens", "cache_read_tokens", "cache_write_tokens", "output_tokens", "usage_turns",
            "boards_created", "boards_ordered"}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


class Probe:
    """Receiver v1 restricted to identified events from the target desktop."""

    def __init__(self, target, version):
        self.os, self.arch = target.split("-")
        require(self.os in ("linux", "darwin", "windows") and self.arch in ("x64", "arm64"), "unknown target")
        require(re.fullmatch(VERSION, version), "invalid version")
        self.version = version
        self.key = secrets.token_bytes(32)
        self.nonces = set()
        self.accepted = set()
        self.identity = None

    def receive(self, path, headers, raw):
        require(path == "/api/v1/events" and headers["Content-Type"] == "application/json", "route or MIME")
        require(len(raw) <= 16384 and headers["X-Backplane-Key"] == "dev-probe", "size or key id")
        ts = headers["X-Backplane-Timestamp"]
        require(re.fullmatch("[0-9]+", ts) and abs(int(time.time()) - int(ts)) <= 300, "timestamp")
        sig = "sha256=" + hmac.new(self.key, ts.encode() + b"." + raw, hashlib.sha256).hexdigest()
        require(hmac.compare_digest(sig, headers["X-Backplane-Signature"]), "HMAC")
        body = json.loads(raw)
        require(set(body) == {"v", "ts", "nonce", "events"} and type(body["v"]) is int and body["v"] == 1
                and type(body["ts"]) is int and body["ts"] == int(ts), "envelope")
        nonce, events = body["nonce"], body["events"]
        require(re.fullmatch("[0-9a-f]{16}", nonce) and nonce not in self.nonces, "nonce")
        require(isinstance(events, list) and 1 <= len(events) <= 50, "batch size")
        today = datetime.datetime.now(datetime.timezone.utc).date()
        accepted, identity = self.accepted.copy(), self.identity
        for event in events:
            kind, uid = event["e"], event["id"]
            require(kind in REQUIRED | {"heartbeat", "usage"}, "unknown event")
            require(kind not in REQUIRED or kind not in accepted, "duplicate event")
            fields = {"e", "day", "id", "share", "ver", "ch", "os", "arch"}
            fields |= {"install": {"pow"}, "update": {"prev"}, "usage": {"counts"}}.get(kind, set())
            require(set(event) == fields and event["share"] is True and event["ch"] == "dev"
                    and event["ver"] == self.version and event["os"] == self.os and event["arch"] == self.arch,
                    "event fields or build stamp")
            require(re.fullmatch("[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", uid), "UUID")
            day = datetime.date.fromisoformat(event["day"])
            require(day.isoformat() == event["day"] and -1 <= (today - day).days <= 7, "UTC day")
            # A project action can also create a thread. Usage snapshots may
            # change during the probe and must never satisfy an activity check.
            if kind == "usage":
                counts = event["counts"]
                require(day <= today and isinstance(counts, dict) and set(counts) == COUNTERS
                        and all(type(n) is int and 0 <= n < 2**48 for n in counts.values()), "usage counts")
            if kind == "install":
                proof = event["pow"]
                require(re.fullmatch("[0-9a-f]{1,16}", proof), "proof format")
                digest = hashlib.sha256(f"bp-pow1:{uid}:{proof}".encode()).digest()
                require(int.from_bytes(digest, "big") < 1 << (256 - 18), "proof of work")
                identity = uid
            if kind == "update":
                require(event["prev"] == PREVIOUS, "previous version")
            require(uid == identity, "unregistered or changed id")
            accepted.add(kind)
        self.nonces.add(nonce)
        self.accepted, self.identity = accepted, identity


class Receiver(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        try:
            self.connection.settimeout(5)
            size = int(self.headers["Content-Length"])
            require(0 < size <= 16384, "request size")
            self.server.probe.receive(self.path, self.headers, self.rfile.read(size))
        except Exception as error:
            self.server.error = error
            self.send_response(400)
        else:
            self.send_response(202)
        self.end_headers()


def exercise(hub, home, env, server, upgrade):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    child = subprocess.Popen([hub, "--home", home, "--port", str(port), "--no-tailscale", "--foreground", "--headless"], env=env)
    try:
        deadline = time.monotonic() + 60
        acted = False
        probe = server.probe
        while time.monotonic() < deadline and child.poll() is None:
            server.handle_request()
            if server.error:
                raise server.error
            if upgrade and "update" in probe.accepted and not acted:
                # Use the desktop RPC path. Only an authenticated, successful action counts.
                sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "test/e2e/pairing"))
                from settings_revoke import Hub, View
                project = home.parent / "project"
                project.mkdir()
                view = View(Hub(f"http://127.0.0.1:{port}", (home / "token").read_text().strip()))
                try:
                    view.send({"id": 1, "m": "project.add", "p": {"path": str(project), "title": "probe"}})
                    require(view.until(lambda r: str(r.get("id")) == "1").get("ok") is True, "project.add failed")
                finally:
                    view.close()
                acted = True
            if (upgrade and acted and REQUIRED <= probe.accepted) or (not upgrade and "install" in probe.accepted):
                # Wait until the acknowledgement is durable before stopping the sender.
                if all(not json.loads((home / "telemetry" / name).read_bytes())["queue"]
                       for name in ("state.json", "state.backup.json")):
                    return
        raise SystemExit(f"packaged sender did not finish, received {sorted(probe.accepted)}")
    finally:
        child.terminate()
        try:
            child.wait(10)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()


@contextlib.contextmanager
def scratch():
    """A temporary folder. The hub is ended hard, and a git it had just started in the probe's project may still write there for a moment: on Windows
    that failed the deletion, and with it a check that had passed. So deletion is tried for 15 s, and what is left then is named, not fatal."""
    tmp = tempfile.mkdtemp()
    try:
        yield tmp
    finally:
        for wait in (0, 0.5, 1.5, 3, 10):
            time.sleep(wait)
            for folder, _, files in os.walk(tmp):   # git's objects are read-only, and Windows deletes no such file
                for name in files:
                    with contextlib.suppress(OSError):
                        os.chmod(os.path.join(folder, name), 0o600)
            shutil.rmtree(tmp, ignore_errors=True)
            if not os.path.lexists(tmp):
                break
        else:
            print(f"::warning::left behind: {tmp}", flush=True)


def verify_hub(binary, target, version):
    probe = Probe(target, version)
    with scratch() as tmp, http.server.HTTPServer(("127.0.0.1", 0), Receiver) as server:
        root = Path(tmp).resolve()
        home = root / "home"
        home.mkdir()
        hub = root / ("backplane-hub.exe" if os.name == "nt" else "backplane-hub")
        hub.write_bytes(binary)
        hub.chmod(0o700)
        env = {k: v for k, v in os.environ.items() if not k.startswith("BACKPLANE_") and k not in
               ("CI", "DO_NOT_TRACK", "DISPLAY", "WAYLAND_DISPLAY", "TM_KID", "TM_KEY")}
        agents = root / "agents"
        agents.mkdir()
        env.update(HOME=str(root), USERPROFILE=str(root), LOCALAPPDATA=str(root), APPDATA=str(root),
                   BACKPLANE_AGENTS=str(agents), NO_PROXY="127.0.0.1", no_proxy="127.0.0.1",
                   HTTPS_PROXY="http://127.0.0.1:1", https_proxy="http://127.0.0.1:1")
        # This command exits before the runtime starts. Never give the server process the CI secrets.
        check_env = dict(env, TM_KID=os.environ["TM_KID"], TM_KEY=os.environ["TM_KEY"])
        result = subprocess.check_output([hub, "--check-release-telemetry", "--match-release-env"], env=check_env, timeout=15)
        require(result.strip() == f"bp-telemetry-release-v1 matched {version}".encode(), "baked config or version")
        (home / "events.jsonl").write_text(json.dumps({"$": "SettingSet", "key": "telemetry.notice", "value": "chosen", "at": 1}) + "\n")
        env.update(BACKPLANE_TELEMETRY_TEST="1", BACKPLANE_TELEMETRY_KEY=probe.key.hex(),
                   BACKPLANE_TELEMETRY_KID="dev-probe", BACKPLANE_TELEMETRY_URL=f"http://127.0.0.1:{server.server_port}/api/v1/events")
        server.timeout, server.probe, server.error = 0.2, probe, None
        exercise(hub, home, env, server, False)
        # Model an upgrade of this same home. No synthetic events are put into the queue.
        for name in ("state.json", "state.backup.json"):
            file = home / "telemetry" / name
            state = json.loads(file.read_bytes())
            require(state["id"] == probe.identity and state["ver"] == version, "install state")
            state["ver"] = PREVIOUS
            file.write_text(json.dumps(state))
        exercise(hub, home, env, server, True)
    require(REQUIRED <= probe.accepted, "incomplete packaged telemetry")
    return sorted(probe.accepted & REQUIRED)


def verify(archive, target, version):
    events = verify_hub(assets["telemetry_hub"](archive), target, version)
    with archive.open("rb") as stream:
        receipt = {"sha256": assets["digest"](stream), "target": target, "version": version,
                   "events": events, "credentials": "matched"}
    if target == "darwin-arm64":
        # mac-dmg.sh re-signs the embedded hub separately from the update archive.
        image = archive.with_name(f"backplane-v{version}-{target}.dmg")
        with tempfile.TemporaryDirectory() as mount:
            volume = Path(mount).resolve()
            subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", volume, image],
                           check=True, timeout=120)
            try:
                embedded = volume / "Backplane.app/Contents/Resources/build/backplane-hub"
                verify_hub(embedded.read_bytes(), target, version)
            finally:
                subprocess.run(["hdiutil", "detach", volume], check=True, timeout=120)
        with image.open("rb") as stream:
            receipt["dmg_sha256"] = assets["digest"](stream)
    archive.with_name(f"telemetry-{target}.json").write_text(json.dumps(receipt))
    print(f"{target} {version} packaged credentials matched, loopback install/update/active 3/3")


if __name__ == "__main__":
    verify(Path(sys.argv[1]), sys.argv[2], sys.argv[3])
