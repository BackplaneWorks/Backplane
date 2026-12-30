#!/usr/bin/env python3
"""Linux, private Xvfb. Run with TMPDIR=$BP_TMP, SOLIDCRAFT_BIN_DIR and
BACKPLANE_SOLIDCRAFT_WEB set. Needs python-xlib, pillow, psutil and (web)
playwright with system Chrome. See --help. Prints one JSON record per sample.
"""

import argparse
import concurrent.futures
import contextlib
import itertools
import json
import math
import os
import runpy
import shutil
import signal
import subprocess
import threading
import time
import urllib.request
import zipfile
from pathlib import Path

import psutil

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
helpers = runpy.run_path(str(HERE / "solidcraft-coedit-e2e.py"))
now = time.monotonic


def report(**row):
    print(json.dumps(row), flush=True)


def until(read, seconds=60):
    end = now() + seconds
    while now() < end:
        value = read()
        if value:
            return value
        time.sleep(0.05)
    raise TimeoutError(read)


def sample(groups, run):
    def counters(group):
        times = [p.cpu_times() for p in group]
        return (
            sum(t.user + t.system for t in times),
            sum(p.num_ctx_switches().voluntary for p in group),
            round(sum(p.memory_info().rss for p in group) / 2**20),
        )

    start = {k: counters(g) for k, g in groups.items()}
    began = now()
    result = run()
    elapsed = now() - began
    for k, group in groups.items():
        cpu, switches, mib = counters(group)
        result[k] = {
            "cpu_pct": round(100 * (cpu - start[k][0]) / elapsed, 1),
            "main_voluntary_per_s": round((switches - start[k][1]) / elapsed),
            "rss_mib": mib,
        }
    return result


def web(args, url, token):
    from playwright.sync_api import sync_playwright

    with sync_playwright() as pw:
        browser = pw.chromium.launch(
            executable_path=shutil.which("google-chrome"), args=["--enable-unsafe-swiftshader"]
        )
        page = browser.new_page(viewport={"width": 2400, "height": 800})
        page.context.add_cookies([{"name": "bp_token", "value": token, "url": url}])
        cdp = browser.new_browser_cdp_session()
        page.on("pageerror", lambda err: report(page_error=str(err)))
        page.route(
            url + "/bench",
            lambda route: route.fulfill(content_type="text/html", body="<body></body>"),
            times=1,
        )
        page.add_init_script("""
          addEventListener("TrunkApplicationStarted", e => {
            window.engineMs = performance.now();
            window.testMemory = e.detail.wasm.memory;
          });
        """)
        page.goto(url + "/bench")
        page.unroute_all()
        page.set_content("""<body style="margin:0"><script>
        let messages=[];
        addEventListener("message", e => messages.push(e.data));
        </script></body>""")
        for i in range(1, args.count + 1):
            start = now()
            page.evaluate(
                """i => {
              messages=[];
              let f = document.createElement('iframe');
              f.width=790; f.height=780;
              f.src='/solidcraft-web/?webgl=1&thread=t'+i+'&path=mech/box'+i+'.sc';
              document.body.appendChild(f)
            }""",
                i,
            )
            page.wait_for_function("messages.some(m => /:(ready|error)$/.test(m.type))", timeout=90000)
            msg = page.evaluate("messages.find(m => /:(ready|error)$/.test(m.type))")
            assert msg["type"].endswith(":ready"), msg
            frame = page.frames[-1]
            data = frame.evaluate("""() => {
              const gl = document.querySelector('canvas').getContext('webgl2');
              return {engine_ms: Math.round(window.engineMs), renderer: gl?.getParameter(gl.getExtension('WEBGL_debug_renderer_info').UNMASKED_RENDERER_WEBGL),
                wasm: performance.getEntriesByType('resource').filter(r=>r.name.endsWith('.wasm')).map(r=>[r.decodedBodySize, r.duration]),
                api: window.wasmBindings && typeof window.solidcraft.execute}
            }""")
            report(web=i, ready_ms=round((now() - start) * 1000), **data)
            info = cdp.send("SystemInfo.getProcessInfo")["processInfo"]
            groups = {
                kind: [psutil.Process(p["id"]) for p in info if p["type"] == kind]
                for kind in ["GPU", "renderer"]
            }
            for visible in [i, 1] if i > 1 else [1]:
                page.evaluate(
                    """n => document.querySelectorAll('iframe').forEach(
                    (el,j) => el.style.display=j<n?'inline':'none')""",
                    visible,
                )
                page.wait_for_timeout(500)
                idle = sample(groups, lambda: page.wait_for_timeout(1500) or {})

                def wheel():
                    page.mouse.move(460, 410)
                    for step in range(8):
                        page.mouse.wheel(0, 50 if step % 8 < 4 else -50)
                        page.wait_for_timeout(50)
                    return {}

                report(web=i, visible=visible, idle=idle, zoom=sample(groups, wheel))
            page.evaluate("document.querySelectorAll('iframe').forEach(el=>el.style.display='inline')")
        # Verify independent wasm memories and save destinations after reuse.
        isolated = page.evaluate("""() => {
          const memories = Array.from(frames, f=>f.testMemory);
          return memories.every(Boolean) && new Set(memories).size === memories.length;
        }""")
        assert isolated
        for i, frame in enumerate(page.frames[1:], 1):
            await_save = """async i => {
              await solidcraft.execute('parameters.change', {name:'w',expression:(75+i)+' mm'});
              await window.__bpSolidCraft.save();
            }"""
            frame.evaluate(await_save, i)
            page.wait_for_function(
                "i=>messages.some(m=>m.type.endsWith(':saved') && m.thread==='t'+i)", arg=i
            )
            verify_box(args.out, i, 75 + i)
        report(web_saves=args.count, isolated=isolated)
        browser.close()


def verify_box(out, i, width):
    with zipfile.ZipFile(out / f"p{i}/mech/box{i}.sc") as f:
        doc = json.loads(f.read("document.json"))
    assert doc["format"] == "solidcraft/107"
    assert doc["params"][0]["expr"] == f"{width} mm", doc["params"]


def gesture(display, child, mode):
    # Sample a patch of the actual viewport. Exclude cursor, toolbars and frame counter.
    from Xlib import X
    from Xlib.ext import xtest

    root = display.screen().root
    window = display.create_resource_object("window", child)
    pos = root.translate_coords(window, 0, 0)
    geo = window.get_geometry()
    x, y = geo.width * 3 // 5, geo.height // 2

    def move(offset):
        xtest.fake_input(display, X.MotionNotify, x=pos.x + x + offset, y=pos.y + y + offset // 2)

    def button(n, down):
        xtest.fake_input(display, X.ButtonPress if down else X.ButtonRelease, n)

    def pixels():
        return window.get_image(x - 145, y - 100, 240, 200, X.ZPixmap, 0xFFFFFFFF).data

    move(0)
    display.sync()
    time.sleep(0.25)
    prev = pixels()
    start = now()
    first = None
    changes = 0
    key = display.keysym_to_keycode(0xFFE1)
    if mode == "orbit":
        xtest.fake_input(display, X.KeyPress, key)
    if mode != "zoom":
        button(2, True)
    step = 0
    while (elapsed := now() - start) < 2:
        if elapsed >= step / 60:
            if mode == "zoom":
                if step % 3 == 0:
                    n = 4 if step % 30 < 15 else 5
                    button(n, True)
                    button(n, False)
            else:
                move(round(70 * math.sin(elapsed * 6)))
            step += 1
        current = pixels()
        if current != prev:
            changes += 1
            first = first or now()
        prev = current
        time.sleep(0.004)
    if mode != "zoom":
        button(2, False)
    if mode == "orbit":
        xtest.fake_input(display, X.KeyRelease, key)
    display.sync()
    return {"fps": round(changes / (now() - start), 1), "first_ms": first and round((first - start) * 1000)}


def orbit_trials(display, pane, groups, rounds, row):
    """Check rotation through the live camera, independently of pixel sampling."""
    port = pane["control_port"]
    token = helpers["read_proc_env_var"](pane["pid"], "SOLIDCRAFT_CONTROL_TOKEN")

    def camera():
        return helpers["sc_control"](port, token, "ui.camera", {})

    start = camera()
    reset = {k: start[k] for k in ("target", "pitch", "yaw", "distance")}
    for trial in range(rounds):
        if trial:
            helpers["sc_exec"](port, token, "view.apply", {"camera": reset})
            time.sleep(0.5)
        before = camera()
        active = sample(groups, lambda: gesture(display, pane["child"]["xid"], "orbit"))
        time.sleep(0.2)
        after = camera()
        angle = math.hypot(after["yaw"] - before["yaw"], after["pitch"] - before["pitch"])
        assert angle > 0.01 and active["first_ms"] is not None, (before, after, active)
        report(**row, orbit_trial=trial, angle_rad=round(angle, 4), active=active)


def discovery(display, disp, panes, during=None):
    # Count only QueryTree and GetProperty on GPUI's pane connections via X RECORD.
    # Do this separately so tracing doesn't perturb the CPU and latency samples.
    from Xlib.display import Display
    from Xlib.ext import record

    observer = Display(disp)
    counts = {15: 0, 20: 0}
    ctx = display.record_create_context(
        0,
        [p["container"]["xid"] for p in panes],
        [
            {
                "core_requests": (15, 20),
                "core_replies": (0, 0),
                "ext_requests": (0, 0, 0, 0),
                "ext_replies": (0, 0, 0, 0),
                "delivered_events": (0, 0),
                "device_events": (0, 0),
                "errors": (0, 0),
                "client_started": False,
                "client_died": False,
            }
        ],
    )
    display.sync()

    def count(reply):
        if reply.category != record.FromClient:
            return
        data = reply.data
        while data:
            if data[0] in counts:
                counts[data[0]] += 1
            size = int.from_bytes(data[2:4], "little") * 4
            assert size
            data = data[size:]

    thread = threading.Thread(target=observer.record_enable_context, args=(ctx, count))
    thread.start()
    try:
        if during:
            during()
        else:
            time.sleep(3)
    finally:
        display.record_disable_context(ctx)
        display.sync()
        thread.join(5)
    assert not thread.is_alive() and sum(counts.values())
    display.record_free_context(ctx)
    observer.close()
    return {"tree": counts[15], "property": counts[20]}


def gpu_sample(apps):
    if not shutil.which("nvidia-smi"):
        return None
    pids = {str(p.pid) for p in apps}
    lines = subprocess.run(
        ["nvidia-smi", "pmon", "-s", "um", "-c", "1"], check=False, capture_output=True, text=True
    ).stdout.splitlines()
    rows = [line.split() for line in lines if len(line.split()) >= 11 and line.split()[1] in pids]
    return [{"sm_pct": r[3], "fb_mib": r[9]} for r in rows]


def native(args, out, env, spawn, url, rpc):
    from Xlib import X
    from Xlib.display import Display

    xv, lib = helpers["find_xvfb"]()
    disp = f":{args.display}"
    assert not Path(f"/tmp/.X11-unix/X{args.display}").exists()
    spawn(
        "xvfb",
        [
            xv,
            disp,
            "-screen",
            "0",
            f"{1440 * args.count}x900x24",
            "-nolisten",
            "tcp",
            "-xkbdir",
            "/usr/share/X11/xkb",
        ],
        dict(env, LD_LIBRARY_PATH=lib),
    )
    time.sleep(1)
    desktop = dict(env, DISPLAY=disp)
    (out / "i3.conf").write_text(
        'font pango:monospace 8\ndefault_border none\nfor_window [class="backplane"] floating enable, resize set 1440 900\nfor_window [title="^SolidCraft"] floating enable\n'
    )
    spawn("wm", ["i3", "-c", out / "i3.conf"], desktop)
    time.sleep(0.5)
    display = Display(disp)
    root = display.screen().root
    # Other X clients (including hidden windows) participate in desktop discovery.
    for _ in range(args.windows):
        root.create_window(0, 0, 100, 100, 0, X.CopyFromParent)
    display.sync()
    clients, apps, panes, endpoints = [], [], [], []
    groups = {"client": clients, "solidcraft": apps}
    for i in range(1, args.count + 1):
        file = out / f"p{i}/mech/box{i}.sc"
        script = out / f"script{i}.json"
        script.write_text(
            json.dumps(
                [
                    {"click": f"thread:t{i}", "within": 15000},
                    {"wait": 500},
                    {"mark": "open"},
                    {"viewshow": ["mech", str(file)]},
                    {"solidcraft": {"wait_ready": 45000, "min_painted": 5, "tag": "ready"}},
                    {"wait": 600000},
                ]
            )
        )
        name = f"client{i}"
        proc = spawn(
            name,
            [
                args.client,
                "--url",
                url,
                "--token-file",
                out / "home/token",
                "--script",
                script,
                "--exit-after",
                "600",
            ],
            dict(
                desktop,
                BACKPLANE_GPUI_ASSETS=str(ROOT / "assets"),
                VK_ICD_FILENAMES="/usr/share/vulkan/icd.d/lvp_icd.json",
                LP_NUM_THREADS="2",
            ),
        )
        clients.append(psutil.Process(proc.pid))

        def metric(event, name=name):
            # The producer may still be writing the last line.
            lines = (out / name).read_text(errors="replace").split("\n")[:-1]
            for line in lines:
                if "GPUI_METRIC " in line:
                    m = json.loads(line.split("GPUI_METRIC ", 1)[1])
                    if m["event"] == event:
                        return m

        mark = until(lambda: metric("mark"))
        pane = until(lambda: metric("solidcraft"))
        assert pane.get("child", {}).get("painted") and pane["file"] == str(file), pane
        report(native=i, open_ms=round(pane["t_ms"] - mark["t_ms"]))
        move = f"[id={pane['toplevel']}] move position {(i - 1) * 1440} 0"
        subprocess.run(["i3-msg", move], check=True, env=desktop, stdout=subprocess.DEVNULL)
        apps.append(psutil.Process(pane["pid"]))
        panes.append(pane)
        endpoint = out / "endpoint"
        endpoint.unlink(missing_ok=True)
        rpc("turn.start", {"thread": f"t{i}", "text": "zqshort"})
        endpoints.append(
            until(lambda endpoint=endpoint: endpoint.exists() and endpoint.read_text().strip(), 15)
        )

        def command(j, tool, params):
            req = urllib.request.Request(
                endpoints[j],
                data=json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {"name": "solidcraft_" + tool, "arguments": params},
                    }
                ).encode(),
                headers={"Content-Type": "application/json"},
            )
            begin = now()
            with urllib.request.urlopen(req, timeout=60) as resp:
                reply = json.load(resp)
            assert "result" in reply and not reply["result"].get("isError"), str(reply)[:500]
            return round((now() - begin) * 1000, 1)

        command(i - 1, "inspect_design", {})
        if args.orbit_rounds and i < args.count:
            continue
        for visible in [i, 1] if i > 1 else [1]:
            for p in panes[1:]:
                w = display.create_resource_object("window", p["container"]["xid"])
                (w.map if visible == i else w.unmap)()
            display.sync()
            time.sleep(5)
            rects = []
            for p in panes[:visible]:
                child = display.create_resource_object("window", p["child"]["xid"])
                pos = root.translate_coords(child, 0, 0)
                geo = child.get_geometry()
                rects.append([pos.x, pos.y, geo.width, geo.height])
            assert all(a[0] + a[2] <= b[0] for a, b in itertools.pairwise(rects)), rects
            row = {"instances": i, "visible": visible}
            report(**row, rects=rects)
            report(**row, discovery_3s=discovery(display, disp, panes))
            if args.orbit_rounds:
                orbit_trials(display, panes[0], groups, args.orbit_rounds, row)
                # A separate traced gesture keeps X RECORD overhead out of FPS.
                trace = discovery(
                    display, disp, panes, lambda: gesture(display, panes[0]["child"]["xid"], "orbit")
                )
                report(**row, orbit_queries=trace)
                break
            report(**row, idle=sample(groups, lambda: time.sleep(3) or {}), gpu=gpu_sample(apps))
            for mode in ("orbit", "pan", "zoom"):
                report(
                    **row,
                    mode=mode,
                    active=sample(groups, lambda mode=mode: gesture(display, panes[0]["child"]["xid"], mode)),
                    gpu=gpu_sample(apps),
                )
            with concurrent.futures.ThreadPoolExecutor(i) as pool:
                for tool, params in [
                    ("execute", {"command": "document.revision"}),
                    ("inspect_design", {}),
                    ("screenshot", {}),
                    ("save", {}),
                ]:
                    times = [
                        list(pool.map(lambda j, tool=tool, params=params: command(j, tool, params), range(i)))
                        for _ in range(3)
                    ]
                    report(**row, tool=tool, ms=times)
        for p in panes[1:]:
            display.create_resource_object("window", p["container"]["xid"]).map()
        display.sync()
    for j in range(args.count):
        step = out / f"p{j + 1}/mech/out.step"
        command(j, "export", {"path": str(step), "format": "step"})
        verify_box(out, j + 1, 45 + 5 * j)
        assert step.read_bytes().startswith(b"ISO-10303-21")
    # Exercise root-event invalidation after the initial adoption has settled.
    # A floating transient must be retargeted to its own GPUI window only.
    from Xlib import Xatom

    dialogs = []
    for pane in panes:
        dialog = root.create_window(0, 0, 120, 120, 0, X.CopyFromParent, override_redirect=1)
        dialog.change_property(display.intern_atom("_NET_WM_PID"), Xatom.CARDINAL, 32, [pane["pid"]])
        dialog.set_wm_transient_for(display.create_resource_object("window", pane["child"]["xid"]))
        dialog.map()
        dialogs.append(dialog)
    display.sync()
    until(lambda: all(w.get_wm_transient_for().id == p["toplevel"] for w, p in zip(dialogs, panes)), 3)
    report(dialogs=len(dialogs), exports=len(apps), format=107)
    display.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("hub", type=lambda p: Path(p).resolve())
    parser.add_argument("client", type=lambda p: Path(p).resolve())
    parser.add_argument("out", type=lambda p: Path(p).resolve())
    parser.add_argument("--count", type=int, default=3)
    parser.add_argument("--windows", type=int, default=60)
    parser.add_argument("--port", type=int, default=3978)
    parser.add_argument("--display", type=int, default=187)
    parser.add_argument("--web", action="store_true")
    parser.add_argument(
        "--orbit-rounds", type=int, default=0,
        help="Focus on repeated camera-verified orbits with all native panes visible",
    )
    args = parser.parse_args()
    if args.orbit_rounds < 0 or (args.web and args.orbit_rounds):
        parser.error("--orbit-rounds needs a nonnegative count and native mode")
    out = args.out
    out.mkdir(mode=0o700)
    for d in ["home", "fake", "bin"]:
        (out / d).mkdir()
    cli = helpers["find_solidcraft_bin_dir"]()
    assert cli and args.port >= 3799
    url = f"http://127.0.0.1:{args.port}"
    env = dict(
        os.environ,
        HOME=str(out / "fake"),
        BACKPLANE_SOLIDCRAFT=cli,
        BACKPLANE_AGENTS=str(out / "bin"),
        BACKPLANE_NO_UPDATE="1",
        BACKPLANE_URL=url,
        BACKPLANE_VAULT_KEYRING="file",
        SHELL="/bin/sh",
        PATH=f"{out}/bin:{cli}:" + os.environ["PATH"],
    )
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"):
        env.pop(key, None)
    stub = out / "bin/claude"
    stub.write_text(
        """#!/usr/bin/env python3
import json,sys
a=sys.argv
if '--mcp-config' in a:
    c=a[a.index('--mcp-config')+1]
    url=json.loads(c if c.lstrip().startswith('{{') else open(c).read())['mcpServers']['backplane']['url']
    open({!r},'w').write(url)
    import runpy
    runpy.run_path({!r}, run_name="__main__")
""".format(str(out / "endpoint"), str(HERE / "lib/standin_rows.py"))
    )
    stub.chmod(0o700)
    with (out / "home/events.jsonl").open("w") as log:

        def event(kind, **fields):
            print(json.dumps({"$": kind, "at": int(time.time()), **fields}), file=log)

        event("SettingSet", key="onboard.done", value="1")
        for i in range(1, args.count + 1):
            proj = out / f"p{i}"
            (proj / "mech").mkdir(parents=True)
            helpers["build_box_sc"](
                str(Path(cli) / "solidcraft-cli"),
                str(proj / "make.json"),
                str(proj / f"mech/box{i}.sc"),
                40 + i * 5,
            )
            event("ProjectCreated", id=proj.name, title=proj.name, root=str(proj))
            event(
                "ThreadCreated",
                id=f"t{i}",
                project=proj.name,
                title=f"CAD {i}",
                env="local",
                branch="",
                worktree="",
                provider="claude",
                model="",
            )
            event("ThreadPinned", id=f"t{i}", pinned=True)
    with contextlib.ExitStack() as stack:

        def spawn(name, cmd, environ):
            with (out / name).open("wb") as log:
                p = subprocess.Popen(
                    cmd, cwd=out, env=environ, stdout=log, stderr=subprocess.STDOUT, start_new_session=True
                )

            def stop():
                if p.poll() is None:
                    os.killpg(p.pid, signal.SIGTERM)
                    p.wait(timeout=10)

            stack.callback(stop)
            return p

        hub = spawn(
            "hub",
            [
                args.hub,
                "--home",
                out / "home",
                "--port",
                str(args.port),
                "--host",
                "127.0.0.1",
                "--no-tailscale",
                "--foreground",
            ],
            env,
        )
        helpers["wait_hello"](args.port)
        assert hub.poll() is None
        token = (out / "home/token").read_text().strip()

        def rpc(method, params):
            return helpers["rpc"](args.port, token, method, params)

        if args.web:
            web(args, url, token)
        else:
            native(args, out, env, spawn, url, rpc)


if __name__ == "__main__":
    main()
