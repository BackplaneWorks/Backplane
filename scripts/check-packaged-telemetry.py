"""Run the exact archive's hub twice. Never send release traffic or use real homes."""
import hashlib
import hmac
import http.server
import json
import os
from pathlib import Path
import runpy
import secrets
import subprocess
import sys
import tempfile
import time

read_hub = runpy.run_path(str(Path(__file__).with_name("backplane-verify-release-assets.py")))["telemetry_hub"]


def verify(archive):
    key = secrets.token_bytes(32)

    class Receiver(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            ts = self.headers["X-Backplane-Timestamp"]
            sig = "sha256=" + hmac.new(key, ts.encode() + b"." + body, hashlib.sha256).hexdigest()
            events = json.loads(body)["events"]
            self.server.accepted = (self.path == "/api/v1/events" and
                                    self.headers["X-Backplane-Key"] == "dev-probe" and
                                    hmac.compare_digest(sig, self.headers["X-Backplane-Signature"]) and
                                    any(e["e"] == "install" and e["ch"] == "dev" for e in events))
            self.send_response(202 if self.server.accepted else 400)
            self.end_headers()

    with tempfile.TemporaryDirectory() as tmp, http.server.HTTPServer(("127.0.0.1", 0), Receiver) as server:
        home = Path(tmp).resolve()
        hub = home / ("backplane-hub.exe" if os.name == "nt" else "backplane-hub")
        hub.write_bytes(read_hub(archive))
        hub.chmod(0o700)
        env = {k: v for k, v in os.environ.items() if not k.startswith("BACKPLANE_") and k not in
               ("CI", "DO_NOT_TRACK", "DISPLAY", "WAYLAND_DISPLAY")}
        agents = home / "agents"
        agents.mkdir()
        env.update(HOME=str(home), USERPROFILE=str(home), BACKPLANE_AGENTS=str(agents), NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
        if subprocess.check_output([hub, "--check-release-telemetry"], env=env, timeout=15).strip() != b"bp-telemetry-release-v1":
            raise SystemExit("release telemetry is disabled")
        (home / "events.jsonl").write_text(json.dumps({"$": "SettingSet", "key": "telemetry.notice", "value": "chosen", "at": 1}) + "\n")
        env.update(BACKPLANE_TELEMETRY_TEST="1", BACKPLANE_TELEMETRY_KEY=key.hex(),
                   BACKPLANE_TELEMETRY_KID="dev-probe", BACKPLANE_TELEMETRY_URL=f"http://127.0.0.1:{server.server_port}/api/v1/events")
        server.timeout = 1
        server.accepted = False
        child = subprocess.Popen([hub, "--home", home, "--port", "38479", "--no-tailscale", "--foreground", "--headless"], env=env)
        try:
            deadline = time.monotonic() + 60
            while not server.accepted and time.monotonic() < deadline and child.poll() is None:
                server.handle_request()
            if not server.accepted:
                raise SystemExit("packaged hub did not send a valid loopback install")
        finally:
            child.terminate()
            try:
                child.wait(10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
    print("Packaged release telemetry configured and signed loopback install received")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))
