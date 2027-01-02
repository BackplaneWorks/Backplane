# /// script
# requires-python = ">=3.10"
# dependencies = ["websocket-client==1.9.2", "cbor2==6.4.0"]
# ///
"""Headless viewer and SolidCraft benchmark. See docs/mech-bench.md."""
import argparse
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import socket
import statistics
import subprocess
import tempfile
import threading
import time
import urllib.request
import zlib

HERE = Path(__file__).resolve().parent
now = time.perf_counter


def await_file(file, child):
    end = now() + 30
    while child.poll() is None and now() < end:
        if file.exists() and (data := file.read_text().strip()):
            return data
        time.sleep(.05)
    raise RuntimeError(f"Hub failed to produce {file.name} (exit {child.poll()})")


def relay(source, sink, mbps=0):
    """Pace downstream writes by bytes actually read. Idle time earns no credit."""
    deadline = 0
    try:
        while data := source.recv(16384):
            if mbps:
                deadline = max(deadline, now()) + len(data) * 8 / (mbps * 1e6)
                time.sleep(max(0, deadline - now()))
            sink.sendall(data)
    except OSError:
        pass
    finally:
        with contextlib.suppress(OSError):
            sink.shutdown(socket.SHUT_WR)


@contextlib.contextmanager
def connection(port, token, mbps):
    import websocket

    with contextlib.ExitStack() as stack:
        sock = None
        if mbps:
            upstream = stack.enter_context(socket.create_connection(("127.0.0.1", port)))
            upstream.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            sock, downstream = socket.socketpair()
            stack.enter_context(sock)
            stack.enter_context(downstream)
            for args in [(downstream, upstream), (upstream, downstream, mbps)]:
                threading.Thread(target=relay, args=args, daemon=True).start()
        # The shaped client sends the same Origin as a browser. The direct
        # desktop connection omits it and can use the local delivery path.
        ws = websocket.create_connection(
            f"ws://127.0.0.1:{port}/ws?data=1&enc=json&token={token}",
            suppress_origin=not mbps, timeout=10, socket=sock)
        with contextlib.closing(ws):
            yield ws


@contextlib.contextmanager
def hub(args, base):
    import websocket

    project, home, agents = (base / d for d in ("project", "hub", "agents"))
    for folder in (project / "mech", home, agents):
        folder.mkdir(parents=True)
    events = [
        {"$": "ProjectCreated", "id": "p1", "title": "Bench", "root": str(project), "at": 1},
        {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "CAD", "env": "local",
         "branch": "", "worktree": "", "provider": "claude", "model": "", "at": 2},
        {"$": "SettingSet", "key": "onboard.done", "value": "1", "at": 3},
    ]
    (home / "events.jsonl").write_text("".join(json.dumps(e) + "\n" for e in events))
    agent = agents / "claude"
    agent.write_text("""#!/usr/bin/env python3
import json, sys, runpy
from pathlib import Path
if "--mcp-config" in sys.argv:
    raw = sys.argv[sys.argv.index("--mcp-config")+1]
    config = json.loads(raw if raw.lstrip().startswith("{") else Path(raw).read_text())
    Path(__file__).with_name("endpoint").write_text(config["mcpServers"]["backplane"]["url"])
runpy.run_path(str(Path(__file__).with_name("standin_rows.py")), run_name="__main__")
""")
    agent.chmod(0o700)
    shutil.copy(HERE / "lib/standin_rows.py", agents)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    if port < 3799:
        raise RuntimeError("Unexpected ephemeral port")
    env = dict(PATH=os.environ["PATH"], HOME=str(base), TMPDIR=str(base),
               BACKPLANE_AGENTS=str(agents), BACKPLANE_NO_UPDATE="1",
               BACKPLANE_STEP2GLB=str(args.mesher), BACKPLANE_SOLIDCRAFT=str(args.solidcraft),
               SOLIDCRAFT_NO_TELEMETRY="1", SOLIDCRAFT_UPDATE_CHECK="0")
    cmd = [args.hub, "--home", home, "--host", "127.0.0.1", "--port", str(port),
           "--no-tailscale", "--foreground"]
    with subprocess.Popen(cmd, cwd=project, env=env,
                          stdout=subprocess.DEVNULL) as child:
        try:
            token = await_file(home / "token", child)
            end = now() + 20
            with contextlib.ExitStack() as stack:
                while True:
                    try:
                        ws = stack.enter_context(connection(port, token, args.mbps))
                        break
                    except (ConnectionRefusedError, websocket.WebSocketBadStatusException) as exc:
                        if getattr(exc, "status_code", 503) != 503 or now() >= end:
                            raise
                        time.sleep(.05)
                request(ws, "message.send", {"thread": "t1", "text": "zqshort"})
                yield project, ws, await_file(agents / "endpoint", child)
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    child.kill()


def request(ws, method, params, key=None):
    import cbor2

    frames = []
    size = 0
    reply = model = None
    start = now()
    ws.send(json.dumps({"id": 1, "m": method, "p": params}))
    while reply is None or (key and model is None):
        left = 120 - (now() - start)
        if left <= 0:
            raise TimeoutError(method)
        ws.settimeout(left)
        raw = ws.recv()
        elapsed = (now() - start) * 1000
        msg = json.loads(raw) if isinstance(raw, str) else cbor2.loads(raw)
        if msg.get("t") == "reply" and msg.get("id") == 1:
            if not msg["ok"]:
                raise RuntimeError(msg.get("error"))
            reply = msg
        if key and msg.get(31, msg.get("key")) == key and msg.get(1, msg.get("t")) == "plot":
            if "none" in msg:
                raise RuntimeError(msg["none"])
            if "stage" in msg:
                continue
            # Defer compression until after the final frame's arrival. Cap the capture
            # even if a broken stream sends repeated part frames without a model.
            size += len(raw)
            if size > 512 * 1024**2 or len(frames) >= 100_000:
                raise ValueError("Geometry capture limit exceeded")
            frames.append(raw)
            if "box3" in msg:
                model = (elapsed, msg)
    if key:
        return metrics(*model, frames)


def metrics(ms, msg, frames):
    if msg.get("without") or "same" in msg or not msg["mesh"] or msg["n"] <= 0:
        raise ValueError("Incomplete or instanced model")
    return dict(ms=round(ms, 4), triangles=msg["n"], box=msg["box3"],
                mesh_sha256=hashlib.sha256(msg["mesh"]).hexdigest(),
                packed=msg.get("packed") == 1, frames=len(frames), wire_bytes=sum(map(len, frames)),
                zlib_bytes=sum(len(zlib.compress(f, 6)) for f in frames))


def load(ws, file):
    root = str(file.parent.parent)
    row = request(ws, "viewer.watch", dict(thread="t1", path=str(file), kind="3d", fresh=True, pack=True),
                  f"2|{root}|{file}")
    request(ws, "viewer.watch", dict(thread="t1", path="", kind=""))
    return row


def call(url, tool, **kwargs):
    payload = dict(jsonrpc="2.0", id=1, method="tools/call",
                   params=dict(name="solidcraft_call", arguments=dict(tool=tool, arguments=kwargs)))
    req = urllib.request.Request(url, json.dumps(payload).encode(), {"Content-Type": "application/json"})
    start = now()
    with urllib.request.urlopen(req, timeout=120) as response:
        body = response.read(16 * 1024**2 + 1)
        if len(body) > 16 * 1024**2:
            raise ValueError(f"Oversized MCP response to {tool}")
    ms = (now() - start) * 1000
    result = json.loads(body).get("result")
    if not result or result.get("isError"):
        raise RuntimeError(f"{tool} failed: {str(result)[:400]}")
    return dict(ms=round(ms, 4), wire_bytes=len(body), zlib_bytes=len(zlib.compress(body, 6)))


def run(args, project, ws, url):
    mech = project / "mech"
    step = mech / "case.step"
    shutil.copyfile(args.step, step)
    rows = {}

    def bench(file):
        cold = load(ws, file)
        warm = load(ws, file)
        if cold["mesh_sha256"] != warm["mesh_sha256"] or cold["triangles"] != warm["triangles"]:
            raise ValueError(f"{file.suffix} changed on reopen")
        rows[file.suffix[1:]] = dict(source_bytes=file.stat().st_size, cold=cold, warm=warm)

    bench(step)
    glb = mech / "derived.glb"
    subprocess.run([args.mesher, step, glb], check=True, stdout=subprocess.DEVNULL, timeout=120,
                   env={"HOME": str(project.parent), "PATH": os.environ["PATH"]})
    bench(glb)
    call(url, "new_design")
    call(url, "batch", commands=[
        dict(command="parameters.add", params=dict(name="w", expression="40 mm")),
        dict(command="solid.box", params=dict(length="w", width=25, height=12, name="Base")),
        dict(command="solid.cylinder", params=dict(radius=3, height=12, operation="cut", name="Hole")),
    ], verbose=False)
    sc = mech / "base.sc"
    call(url, "save", path="mech/base.sc")
    bench(sc)
    call(url, "export", path="mech/base.stl", format="stl")
    bench(mech / "base.stl")
    start = now()
    rows["edit"] = call(url, "set_parameter", name="w", expression="55 mm")
    elapsed = (now() - start) * 1000
    rows["edited"] = load(ws, sc)
    rows["edit"]["through_reload_ms"] = round(elapsed + rows["edited"]["ms"], 4)
    verify_edit(rows["sc"]["cold"], rows["edited"])
    return rows


def verify_edit(before, after):
    # box3 uses hundredths of a millimetre. A stale model can still have the right triangle count.
    if (before["mesh_sha256"] == after["mesh_sha256"] or
            abs(before["box"][3] - 4000) > 2 or abs(after["box"][3] - 5500) > 2):
        raise ValueError("Viewer did not receive the saved 40 to 55 mm edit")


def summary(runs):
    groups = {}
    for run in runs:
        for name, row in run.items():
            for phase in ("cold", "warm") if "cold" in row else (None,):
                sample = row[phase] if phase else row
                label = f"{name}.{phase}" if phase else name
                for metric in ("ms", "through_reload_ms", "wire_bytes", "zlib_bytes", "triangles"):
                    if metric in sample:
                        groups.setdefault(f"{label}.{metric}", []).append(sample[metric])
    return {key: statistics.median(values) for key, values in groups.items()}


def compare(report, baseline, speedup, max_wire):
    if report["step_sha256"] != baseline["step_sha256"] or report["schema"] != baseline["schema"]:
        raise ValueError("Incompatible benchmark or STEP fixture")
    if report.get("mbps", 0) != baseline.get("mbps", 0):
        raise ValueError("Mismatched downstream rates")
    old, new = baseline["median"], report["median"]
    if old.keys() != new.keys():
        raise ValueError("Mismatched metrics")
    ratios, failures = {}, []
    for key, value in new.items():
        if key.endswith("_bytes"):
            ratios[key] = value / old[key]
            if ratios[key] > max_wire:
                failures.append(key)
        elif key.endswith("ms"):
            ratios[key] = old[key] / value
            if ratios[key] < speedup:
                failures.append(key)
    return {"ratios": ratios, "failed": failures}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hub", "mesher", "solidcraft"):
        parser.add_argument(name, type=lambda s: Path(s).resolve(strict=True))
    parser.add_argument("--step", type=Path, default=HERE.parent / "files/fixtures/mesh/bracket.step")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--mbps", type=float, default=0, help="Pace browser WebSocket downloads in Mbit/s (0 for direct desktop)")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--min-speedup", type=float, default=0)
    parser.add_argument("--max-wire-ratio", type=float, default=float("inf"))
    args = parser.parse_args()
    if not math.isfinite(args.mbps) or args.mbps < 0:
        parser.error("Invalid downstream rate")
    if args.runs < 1 or not args.min_speedup >= 0 or not args.max_wire_ratio > 0:
        parser.error("Invalid runs or threshold")
    if not args.baseline and (args.min_speedup or args.max_wire_ratio != float("inf")):
        parser.error("Thresholds require --baseline")
    if not os.getenv("BP_TMP"):
        parser.error("Source scripts/lib-bptmp.sh first")
    digest = hashlib.sha256()
    with args.step.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    report = dict(schema=1, mbps=args.mbps, step_sha256=digest.hexdigest(), runs=[])
    for _ in range(args.runs):
        with tempfile.TemporaryDirectory(dir=os.environ["BP_TMP"]) as tmp:
            with hub(args, Path(tmp)) as session:
                report["runs"].append(run(args, *session))
    report["median"] = summary(report["runs"])
    if args.baseline:
        report["comparison"] = compare(report, json.loads(args.baseline.read_text()),
                                       args.min_speedup, args.max_wire_ratio)
    print(json.dumps(report, allow_nan=False))
    return int(bool(report.get("comparison", {}).get("failed")))


if __name__ == "__main__":
    raise SystemExit(main())
