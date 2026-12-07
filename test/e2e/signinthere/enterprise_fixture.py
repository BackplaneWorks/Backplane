"""Loopback Enterprise API and relay for the enrolled-browser Machines E2E.

Run with HUB_BINARY NEW_TEMP_DIRECTORY. Read the startup JSON, leave stdin open
during the browser test, then close it to stop the service and destination hub.
"""
import asyncio
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import runpy
import shlex
import sys
import threading
import time
from urllib.parse import urlsplit

VM = "3c6d47ec-5871-485b-9ea4-4d656df7948a"
PAIR = f"/v1/vms/{VM}/pairing"


async def relay():
    # Production launches this adapter with the real --peer-listen argument.
    root = Path(sys.argv[2])
    address = sys.argv[sys.argv.index("--peer-listen") + 1]
    host, port = address.rsplit(":", 1)
    assert host == "127.0.0.1"
    destination = int((root / "destination-port").read_text())

    async def forward(reader, writer):
        remote, upstream = await asyncio.open_connection("127.0.0.1", destination)

        async def copy(source, dest):
            while block := await source.read(65536):
                dest.write(block)
                await dest.drain()
            dest.write_eof()

        try:
            await asyncio.gather(copy(reader, upstream), copy(remote, writer))
        finally:
            upstream.close()
            writer.close()

    async with await asyncio.start_server(forward, host, int(port)) as server:
        await server.serve_forever()


def serve():
    root = Path(sys.argv[2]).resolve()
    fixture = runpy.run_path(str(Path(__file__).with_name("there.py")))
    peer = fixture["start"]("cloud-verification-hub")
    try:
        rpc = lambda method, **params: fixture["rpc"](peer, method, params)
        assert fixture["wait"](lambda: rpc("machines.page").get("rows"), 60)
        (root / "destination-port").write_text(str(urlsplit(peer.base).port))
        shim = root / "enterprise-relay"
        shim.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, "-I", str(Path(__file__).resolve()), "relay", str(root)]) + ' "$@"\n')
        shim.chmod(0o700)

        class Service(BaseHTTPRequestHandler):
            attempts = 0

            def log_message(self, *_):
                pass

            def handle_request(self):
                if self.headers.get("Authorization") != "Bearer bpe_u_browser_fixture":
                    return 401, {}
                path = urlsplit(self.path).path
                if path == "/v1/me":
                    return 200, {"tenantName": "Hardware Lab", "role": "member"}
                vm = {"id": VM, "name": "Hardware Lab Cloud Hub", "state": "running", "tunnelState": "online", "region": "us-east"}
                if path == "/v1/vms":
                    return 200, [vm]
                if path == f"/v1/vms/{VM}/wake":
                    return 200, vm
                if self.command == "POST" and path == PAIR:
                    Service.attempts += 1
                    time.sleep(2)
                    if Service.attempts == 1:
                        return 503, {"error": {"message": "Cloud Hub pairing service is temporarily unavailable. Try again."}}
                    return 200, {"id": "fixture-exchange"}
                if self.command == "GET" and path == PAIR:
                    return 200, {"state": "code", "code": rpc("machines.code")["code"]}
                if self.command == "PUT" and path == PAIR + "/check":
                    body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                    requests = rpc("machines.requests").get("requests", [])
                    match = next((r for r in requests if r.get("check") == body.get("check")), None)
                    if body.get("id") != "fixture-exchange" or not match:
                        return 403, {}
                    rpc("machines.approve", request=match["id"])
                    return 200, {}
                return 404, {}

            def dispatch(self):
                code, data = self.handle_request()
                content = json.dumps(data).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(content)))
                self.end_headers()
                self.wfile.write(content)

            do_GET = do_POST = do_PUT = dispatch

        with ThreadingHTTPServer(("127.0.0.1", 0), Service) as api:
            threading.Thread(target=api.serve_forever, daemon=True).start()
            print(json.dumps({"url": f"http://127.0.0.1:{api.server_port}", "relay": str(shim), "vmId": VM}), flush=True)
            sys.stdin.readline()
            api.shutdown()
    finally:
        fixture["stop"]("cloud-verification-hub")


if __name__ == "__main__":
    if sys.argv[1] == "relay":
        asyncio.run(relay())
    else:
        serve()
