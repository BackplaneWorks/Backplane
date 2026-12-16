#!/usr/bin/env python3
"""Linux smoke test of a worktree-built hub and four real loopback view sockets."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from collections import Counter
OPS = Counter()
from math import ceil
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "test/e2e/pairing"))
from settings_revoke import Hub, View


class MeasuredView(View):
    received = 0

    def frame(self):
        op, payload = super().frame()
        # All server frames, including the WebSocket header and any notices.
        n = len(payload)
        self.last_frame = n + (2 if n < 126 else 4 if n < 65536 else 10)
        self.received += self.last_frame
        return op, payload


def io(pid):
    counters = {}
    for line in Path(f"/proc/{pid}/io").read_text().splitlines():
        name, value = line.split(":")
        if name in ("rchar", "syscr", "read_bytes"):
            counters[name] = int(value)
    return counters


def request(client, thread, token, bodies=None):
    params = {"target": {"kind": "thread", "id": thread}, "client": {"kind": "desktop"},
              "session": {"sel": thread, "drafts": {"@ob.closed": "1"}, "open": {}},
              "viewDelta": {"version": 1, "token": token}}
    for _ in range(120):
        start = time.perf_counter_ns()
        size = client.received
        reply = client.request("view.open", params)
        elapsed = (time.perf_counter_ns() - start) // 1000
        if reply.get("ok"):
            break
        if client.rev != 1 or reply.get("error", {}).get("code") != "PRESENTER_UNAVAILABLE":
            raise ValueError((client.rev, reply.get("error")))
        client.rev -= 1
        time.sleep(0.25)
    else:
        raise TimeoutError("Policy replay")
    result = reply["result"]
    delta = result["viewDelta"]
    if not token:
        client.provider_ready = "noProvider" in result["shown"]
    if delta["token"] != str(client.rev):
        raise ValueError("Wrong revision")
    hit = bool(delta.get("base")) and "ops" in delta
    if hit and delta["base"] != token:
        raise ValueError("Wrong delta base")
    if not hit and len(result["shown"]["thread"]["entries"]) < 16:
        raise ValueError("Missing rows")
    if os.getenv("BP_TRACE_DELTA"):
        if not hasattr(client, "keysets"):
            client.keysets = {}
        keys = client.keysets.get(token, [])
        shown = result.get("shown")
        if hit:
            for op in delta["ops"]:
                if op[1] == ["shown"]:
                    shown = op[2]
                    print("shown replacement", keys, list(shown), file=sys.stderr)
        client.keysets[delta["token"]] = list(shown) if shown is not None else keys
    if hit and os.getenv("BP_TRACE_DELTA"):
        for kind, path, value in delta["ops"]:
            key = str(path[:3])
            OPS[key] += len(json.dumps(value, separators=(",", ":")))
    if bodies is not None:
        if token:
            if not hit:
                raise ValueError("Unexpected whole fallback during replay")
            picture = deepcopy(bodies[token])
            for kind, path, value in delta["ops"]:
                if not path:
                    raise ValueError("Delta replaced the entire picture")
                node = picture
                for k in path[:-1]:
                    node = node[k]
                if kind == "a":
                    old = node[path[-1]]
                    value = [deepcopy(old[x]) if tag == 0 else x for tag, x in value]
                elif kind != "s":
                    raise ValueError("Unexpected op in draft-free fixture")
                node[path[-1]] = value
        else:
            picture = {k: result[k] for k in ("shown", "session", "window", "overlay") if k in result}
        bodies[delta["token"]] = picture
    return elapsed, client.received-size, hit, client.last_frame


def verify(hub):
    # Independent replay. Keep Python allocation and equality work out of
    # the socket timing and RSS measurements.
    client = MeasuredView(hub)
    bodies, last, expected = {}, {}, {}
    try:
        for scenario, order in (("whole", list(range(8))), ("round_robin", list(range(8)) * 2),
                                ("aba", [0, 1] * 8), ("rev_minus_two", [2, 4, 6] * 5)):
            for t in order:
                thread = f"t{t}"
                offer = str(client.rev - 1) if scenario == "rev_minus_two" else last.get(t, "")
                request(client, thread, offer, bodies)
                token = str(client.rev)
                last[t] = token
                view = bodies[token]
                fields = (view["shown"]["thread"]["id"], view["shown"]["thread"]["entries"],
                          view["window"]["older"])
                if scenario == "whole":
                    expected[t] = fields
                    if t == 0 and os.getenv("BP_TIMELINE_SAMPLE"):
                        Path(os.environ["BP_TIMELINE_SAMPLE"]).write_text(json.dumps(fields[1], ensure_ascii=False, separators=(",", ":")))
                if fields != expected[t]:
                    raise ValueError(f"Changed row, identity or history cursor in {scenario} for {thread}")
            print(json.dumps(dict(scenario=scenario, verified=len(order))), flush=True)
        if request(client, "t0", "1")[2]:
            raise ValueError("Expected a whole reply beyond SENT_KEEP")
        print(json.dumps(dict(scenario="expired", full=1)), flush=True)
    finally:
        client.close()


def report(proc, scenario, count, phase, rows, before):
    if OPS:
        print(scenario, count, phase, OPS.most_common(8), file=sys.stderr)
        if phase == "warm":
            print(json.dumps(dict(ops=scenario, clients=count, fields=dict(OPS))), flush=True)
        OPS.clear()
    times = sorted(r[0] for r in rows)
    after = io(proc.pid)
    hits = sum(r[2] for r in rows)
    print(json.dumps(dict(scenario=scenario, clients=count, phase=phase,
                          requests=len(rows), deltas=hits, full=len(rows)-hits,
                          wire_bytes=sum(r[1] for r in rows),
                          reply_bytes=sum(r[3] for r in rows),
                          intervening_bytes=sum(r[1]-r[3] for r in rows),
                          p50_us=times[ceil(len(times)*0.5)-1], p95_us=times[ceil(len(times)*0.95)-1],
                          io={k: after[k]-v for k, v in before.items()})), flush=True)

    if phase == "warm" and os.getenv("BP_TRACE_ROUNDS"):
        print(json.dumps(dict(scenario=scenario, count=count,
                              us=[r[0] for r in rows], wire=[r[1] for r in rows])), file=sys.stderr)


def connected(proc, port):
    # Linux network namespace. These pairs are loopback-only and the test
    # listener owns this ephemeral port. 01 = established, 08 = close-wait.
    rows = Path(f"/proc/{proc.pid}/net/tcp").read_text().splitlines()[1:]
    return sum(int(r[1].split(":")[1], 16) == port and r[3] in ("01", "08")
               for r in map(str.split, rows))


def heap_samples(log):
    records = []
    for line in log.read_text(errors="replace").splitlines():
        if line.startswith("HEAP "):
            fields = dict(field.split("=") for field in line.split()[1:])
            records.append({key: int(value) for key, value in fields.items()})
    return records


def switches(proc, hub, port, heap_log):
    for count in (4, 5, 8):
        for name, span in (("aba", 2), ("round_robin", 8), ("rev_minus_two", 3)):
            clients = []
            try:
                for _ in range(count):
                    clients.append(MeasuredView(hub))
                tokens = [{} for _ in clients]
                with ThreadPoolExecutor(max_workers=count) as pool:
                    for phase, rounds in (("cold", span), ("warm", 16)):
                        before = io(proc.pid)
                        rows = []
                        for _ in range(rounds):
                            pending = []
                            for i, client in enumerate(clients):
                                # Disjoint bands, one outstanding request per socket.
                                start = {4:0, 5:128, 8:256}[count] + {2:0, 8:32, 3:96}[span]
                                thread = f"t{start + i*span + client.rev%span}"
                                offer = tokens[i].get(thread, "")
                                if name == "rev_minus_two" and client.rev >= 2:
                                    offer = str(client.rev - 1)
                                if phase == "warm" and not offer:
                                    raise ValueError("Lost client base")
                                pending.append((i, thread, pool.submit(request, client, thread, offer)))
                            for i, thread, future in pending:
                                rows.append(future.result())
                                tokens[i][thread] = str(clients[i].rev)
                        report(proc, name, count, phase, rows, before)
                sample(proc, f"{name}_{count}")
                if heap_log:
                    # The latest sample can precede the end of this phase.
                    # Publish its index instead of interpolating simultaneous values.
                    print(json.dumps(dict(through=f"{name}_{count}", ticks=len(heap_samples(heap_log)))))
            finally:
                for client in clients:
                    client.close()
            if any(client.s.fileno() >= 0 for client in clients):
                raise ValueError("Client did not close")
            start = time.monotonic()
            while connected(proc, port):
                if time.monotonic()-start > 2:
                    raise TimeoutError("Previous phase still connected")
                time.sleep(0.005)
            print(json.dumps(dict(closed=name, clients=count, established_or_closing=0)), flush=True)
    time.sleep(5)
    sample(proc, "after_disconnect_5s")


def fixture(home, visited):
    with (home / "events.jsonl").open("w", encoding="utf-8") as log:
        def emit(event, **fields):
            print(json.dumps({"$": event, **fields}, ensure_ascii=False, separators=(",", ":")), file=log)

        for p in range(96):
            emit("ProjectCreated", id=f"p{p}", title=f"Bench {p}", root="", at=1)
        if visited:
            # A companion workload, never used for the primary gate. Give
            # all projects stable recent visits within the debounce window.
            now = int(time.time())
            for p in range(96):
                emit("SettingSet", key=f"sidebar.visit.p{p}", value=str(now-p), at=now-p)
        for t in range(576):
            emit("ThreadCreated", id=f"t{t}", project=f"p{t % 96}", title=f"Board revision {t}",
                 env="local", provider="claude", model="", branch="", worktree="", at=2)
            for i in range(1024 if t < 8 else 96):
                role = "assistant" if i % 4 else "user"
                text = f"Review {t}/{i} — " + "Check traces and clearance. " * 4 + "\n\n"
                text += "".join(f"- R{j} net **P{t}** on layer `L{j % 4}` at ({i}, {j})\n"
                                for j in range(16 if role == "assistant" else 1))
                emit("MessagePosted", thread=f"t{t}", msg=f"m{t}-{i}", role=role, text=text, at=2_000_000_000+i)


def sample(proc, phase):
    raw = subprocess.check_output([sys.executable, ROOT / "scripts/memory-mappings.py", str(proc.pid)])
    data = json.loads(raw)
    del data["pid"]
    print(json.dumps(dict(phase=phase, **data)), flush=True)


def desktop_probe(proc, hub, home, root, client, xvfb, icd):
    warm = MeasuredView(hub)
    try:
        request(warm, "t0", "")
    finally:
        warm.close()
    # A private X socket chosen by Xvfb. No inherited DISPLAY or user session.
    env = dict(PATH=os.environ["PATH"], HOME=str(root), TMPDIR=str(root),
               XDG_RUNTIME_DIR=str(root), VK_DRIVER_FILES=str(icd), LIBGL_ALWAYS_SOFTWARE="1")
    server = subprocess.Popen([xvfb, "-displayfd", "1", "-screen", "0", "1280x800x24",
                               "-nolisten", "tcp", "-noreset"], cwd=root, env=env, stdout=subprocess.PIPE)
    wm = None
    try:
        env["DISPLAY"] = ":" + str(int(server.stdout.readline()))
        # GPUI waits for an initial configure notification from a WM.
        config = root / "i3.config"
        config.write_text("# i3 config file (v4)\nfont pango:monospace 8\n")
        wm = subprocess.Popen(["i3", "-c", config], env=env, cwd=root,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.3)
        if wm.poll() is not None:
            raise ValueError("Private window manager failed")
        steps = root / "steps.json"
        order = [0, 1, 0, 2, 3, 4, 5, 6, 7, 0, 1, 0]
        actions = []
        for i, index in enumerate(order):
            actions.append({"select": index})
            if i in (0, 5, 11):
                actions.extend([{"wait": 400}, {"scroll_state": f"before-{i}"},
                                {"scroll": -100000}, {"wait": 1200}, {"scroll_state": f"after-{i}"}])
        actions.append({"wait": 3000})
        steps.write_text(json.dumps(actions))
        cmd = [client, "--url", hub.base, "--token-file", home / "token", "--script", steps,
               "--exit-after", "80"]
        window = subprocess.Popen(cmd, env=env, cwd=root, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.PIPE, text=True)
        try:
            selections = []
            done = False
            scrolls = []
            for line in window.stderr:
                if not line.startswith("GPUI_METRIC "):
                    continue
                row = json.loads(line.split(" ", 1)[1])
                event = row["event"]
                if event in ("gpu", "first_frame", "usable", "input", "script_done"):
                    print("desktop", event, row.get("ok"), file=sys.stderr)
                if event == "usable":
                    sample(window, "desktop_usable")
                if event == "scroll":
                    scrolls.append({k: row[k] for k in ("name", "entries", "dups", "y", "max")})
                    print("scroll", scrolls[-1], file=sys.stderr)
                if event == "input" and row["step"] in {f"select:{i}" for i in order}:
                    if not row["ok"]:
                        raise ValueError("Offscreen select did not land")
                    step = row["step"]
                    if not selections or step != selections[-1]:
                        selections.append(step)
                        sample(window, f"desktop_select_{len(selections)}")
                if event == "script_done":
                    sample(window, "desktop_final")
                    print(json.dumps(dict(phase="scrollback", samples=scrolls)), flush=True)
                    done = True
            if window.wait(timeout=10) or not done or selections != [f"select:{i}" for i in order] or len(scrolls) != 6 or scrolls[1]["entries"] <= scrolls[0]["entries"] or any(r["dups"] for r in scrolls):
                raise ValueError(f"Desktop exit={window.returncode} done={done} selections={selections}")
        finally:
            if window.poll() is None:
                window.terminate()
                window.wait(timeout=10)
    finally:
        if wm and wm.poll() is None:
            wm.terminate()
            wm.wait(timeout=10)
        server.terminate()
        server.wait(timeout=10)


def exercise(binary, root, stress, options):
    home = root / "hub"
    agents = root / "standins"
    home.mkdir()
    agents.mkdir()
    fixture(home, options.visited)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    if port < 3799:
        raise RuntimeError("OS assigned a low port")
    env = dict(PATH=os.environ["PATH"], HOME=str(root), TMPDIR=str(root), BACKPLANE_NO_SCOPE="1", BP_TRACE_TRIM="1",
               BACKPLANE_AGENTS=str(agents), BACKPLANE_NO_UPDATE="1", BACKPLANE_COPY="1",
               QT_QPA_PLATFORM="offscreen")
    if options.heap:
        env["BP_TRACE_HEAP"] = "1"
    if options.without_tcache:
        env["GLIBC_TUNABLES"] = "glibc.malloc.tcache_count=0"
    args = [binary, "--home", home, "--port", str(port), "--host", "127.0.0.1",
            "--no-tailscale", "--foreground"]
    log = root / "stderr.log"
    with log.open("wb") as output:
        proc = subprocess.Popen(args, cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=output)
    clients = []
    try:
        for _ in range(600):
            if proc.poll() is not None:
                raise RuntimeError(f"Test hub exited with code {proc.returncode}")
            try:
                hub = Hub(f"http://127.0.0.1:{port}", (home / "token").read_text().strip())
                if hub.call("GET", "/hello")[0] == 200:
                    break
            except OSError:
                pass
            time.sleep(0.1)
        else:
            raise TimeoutError("Test hub did not become ready")
        sample(proc, "listener_ready")
        for _ in range(600):
            if b"policy state booted" in log.read_bytes():
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("Policy did not boot")
        sample(proc, "booted_ready")
        if options.startup:
            for _ in range(600):
                if b"search index:" in log.read_bytes():
                    break
                time.sleep(0.05)
            else:
                raise TimeoutError("Search index did not finish")
            sample(proc, "both_ready")
            time.sleep(5)
            sample(proc, "startup_idle_5s")
            print(json.dumps(dict(trim=[int(s.rsplit(" ",1)[-1]) for s in log.read_text(errors="replace").splitlines()
                                        if s.startswith("idle trim returned ")])), flush=True)
            return
        if options.verify:
            verify(hub)
            return
        if options.desktop:
            desktop_probe(proc, hub, home, root, options.desktop.resolve(), options.xvfb.resolve(), options.icd)
            return
        if stress:
            # A stand-in-only home starts with inventory unknown. Once
            # discovery finishes the hub adds noProvider to shown. Wait
            # for that transition on a disjoint thread before timing.
            probe = MeasuredView(hub)
            try:
                for _ in range(150):
                    request(probe, "t575", "")
                    if probe.provider_ready:
                        break
                    time.sleep(0.2)
                else:
                    raise TimeoutError("Stand-in inventory did not settle")
            finally:
                probe.close()
            switches(proc, hub, port, log if options.heap else None)
            if options.cooldown:
                # Keep all primary runs at five seconds. In a separate
                # metered run, follow the blocking pool past its idle timeout.
                def checkpoint(seconds):
                    print(json.dumps(dict(idle_seconds=seconds,
                                          threads=len(list(Path(f"/proc/{proc.pid}/task").iterdir())),
                                          ticks=len(heap_samples(log)),
                                          without_tcache=options.without_tcache)), flush=True)
                checkpoint(5)
                for delta, seconds in ((10, 15), (10, 25)):
                    time.sleep(delta)
                    sample(proc, f"after_disconnect_{seconds}s")
                    checkpoint(seconds)
            if options.heap:
                print(json.dumps(dict(heap=heap_samples(log))), flush=True)
            # Record only counts of synthetic sidebar visit events and how
            # many occurred per timestamp. Retain no event text or paths.
            stamps = Counter()
            with (home / "events.jsonl").open() as events:
                for line in events:
                    if "sidebar.visit." in line:
                        item = json.loads(line)
                        if item.get("key", "").startswith("sidebar.visit."):
                            stamps[item["value"]] += 1
            print(json.dumps(dict(previsited=options.visited, visits=sum(stamps.values()),
                                  groups=sorted(stamps.values(), reverse=True))), flush=True)
            return
        for _ in range(4):
            clients.append(MeasuredView(hub))
        rows = []
        before = io(proc.pid)
        for r in range(16):
            for j, client in enumerate(clients):
                rows.append(request(client, f"t{r*4+j}", str(r) if r else ""))
        if sum(r[2] for r in rows) != 60:
            raise ValueError("Expected 60 deltas")
        report(proc, "sequential", 4, "cold", rows, before)
        time.sleep(0.1)
        sample(proc, "views")
        time.sleep(5)
        sample(proc, "views_after_5s")
        time.sleep(20)
        sample(proc, "views_after_25s")
        if options.heap:
            heap = heap_samples(log)
            if not heap:
                raise ValueError("Build the diagnostic hub with --features memory-bench")
            print(json.dumps(dict(heap=heap)), flush=True)
        print(json.dumps(dict(trim=[int(s.rsplit(" ",1)[-1]) for s in log.read_text(errors="replace").splitlines()
                                    if s.startswith("idle trim returned ")])), flush=True)
    finally:
        for client in clients:
            client.close()
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=["debug", "fast", "release"], default="debug")
    parser.add_argument("--baseline", action="store_true", help="use the separate target/memory-reference build")
    parser.add_argument("--binary", type=Path, help="worktree-built hub under build/ or native/host/target/")
    parser.add_argument("--stress", action="store_true")
    parser.add_argument("--heap", action="store_true", help="separate instrumented hub only")
    parser.add_argument("--cooldown", action="store_true", help="extend a metered stress run to 25s idle")
    parser.add_argument("--without-tcache", action="store_true", help="glibc control for --cooldown")
    parser.add_argument("--startup", action="store_true")
    parser.add_argument("--visited", action="store_true", help="diagnostic, preseed project visits")
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--desktop", type=Path)
    parser.add_argument("--xvfb", type=Path, default=Path("/usr/bin/Xvfb"))
    parser.add_argument("--icd", type=Path, default=Path("/usr/share/vulkan/icd.d/lvp_icd.json"))
    args = parser.parse_args()
    if args.cooldown and not (args.heap and args.stress):
        parser.error("--cooldown requires --heap and --stress")
    if args.without_tcache and not args.cooldown:
        parser.error("--without-tcache requires --cooldown")
    target = ROOT / "native/host/target"
    if args.baseline:
        target = target / "memory-reference"
    work = ROOT / "build/memory"
    work.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=work) as temp:
        binary = args.binary or target / args.profile / "backplane-hub"
        if not any(binary.resolve().is_relative_to(p.resolve()) for p in
                   [ROOT / "build", ROOT / "native/host/target"]):
            parser.error("Expected a worktree-built binary")
        if args.desktop and not any(args.desktop.resolve().is_relative_to(p.resolve()) for p in
                                    [ROOT / "build", ROOT / "native/gpui/target"]):
            parser.error("Expected a worktree-built desktop")
        os.sync()
        exercise(binary.resolve(), Path(temp), args.stress, args)
