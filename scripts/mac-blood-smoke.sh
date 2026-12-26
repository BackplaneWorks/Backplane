#!/bin/bash
# Run on a logged-in Mac, under mac-heavy. Supply absolute paths to test builds.
# HUB_BIN=... CLIENT_BIN=... BACKPLANE_KICAD_BLOOD=... scripts/mac-blood-smoke.sh BOARD.kicad_pcb
# Omit BACKPLANE_KICAD_BLOOD to test kicad-blood/ beside both binaries.
# Set MAC_STUDIO=1 with the renderer and preparation tools to test live Metal.
# Packaged QPP Studio requires KICAD10_3DMODEL_DIR and backplane-step2glb beside the hub.
# Append CHILD.kicad_sch PIN [STORED_PIN] to test root-to-child pin focus.
# Example for a repeated channel sheet: channel.kicad_sch U301.1 U201.1
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
if [ "$#" -gt 1 ]; then
    export MAC_RPC_JS="$root/test/kicad_embed/lib/hub_rpc.mjs"
    export MAC_JS_BIN="$(command -v bun || command -v node)"
fi
[ "$(uname -s)" = Darwin ] || { echo "Requires a macOS desktop" >&2; exit 2; }
: "${HUB_BIN:?}" "${CLIENT_BIN:?}"
. "$(dirname "$0")/lib-bptmp.sh"
unset KICAD_CLI BACKPLANE_KICAD_CLI BACKPLANE_KICAD_ENGINE BLOOD_KICAD_BRIDGE KICAD_BLOOD_LIB BACKPLANE_TEST_HUB_PID
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
exec python3 - "$@" <<'PY'
import json, math, os, re, shutil, socket, subprocess, sys, tempfile, time
from contextlib import ExitStack
from pathlib import Path
from urllib.request import urlopen

packaged = not os.environ.get("BACKPLANE_KICAD_BLOOD")
if packaged:
    os.environ.pop("BACKPLANE_KICAD_BLOOD", None)
    os.environ.pop("BACKPLANE_STEP2GLB", None)
    hub_runtime = Path(os.environ["HUB_BIN"]).resolve().parent / "kicad-blood"
    client_runtime = Path(os.environ["CLIENT_BIN"]).resolve().parent / "kicad-blood"
    for file in (hub_runtime / "blood-kicad-cli", hub_runtime / "kicad-blood-ipc",
                 hub_runtime / "share/backplane/api.desc", client_runtime / "libkicad_blood.dylib"):
        if not file.is_file():
            raise FileNotFoundError(file)

board = Path(sys.argv[1]).resolve(strict=True)
if board.suffix != ".kicad_pcb":
    raise ValueError(board)
out = Path(tempfile.mkdtemp(dir=os.environ["BP_TMP"], prefix="mac."))
print("Smoke artifacts", out, flush=True)
project = out / "project"
for name in ("home", "project", "hub", "run", "agents"):
    (out / name).mkdir(mode=0o700)
for source in (board, board.with_suffix(".kicad_pro"), board.with_suffix(".kicad_sch")):
    shutil.copyfile(source, project / source.name)
rules = board.with_suffix(".kicad_dru")
if rules.is_file():
    shutil.copyfile(rules, project / rules.name)
# Resolve project libraries from the scratch project even on a clean Mac.
for folder, dirs, files in os.walk(board.parent):
    dirs[:] = [d for d in dirs if not d.startswith(".") and not d.endswith("-backups")
               and d not in {"build", "backup", "backups"}]
    for name in files:
        if name.startswith(".") or not (name in {"fp-lib-table", "sym-lib-table"}
                                        or name.lower().endswith((".kicad_sch", ".kicad_sym", ".kicad_mod", ".step", ".stp"))):
            continue
        source = Path(folder) / name
        if not source.is_file() or source.is_symlink():
            continue
        dest = project / source.relative_to(board.parent)
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, dest)
os.environ.update(HOME=str(out / "home"), BACKPLANE_AGENTS=str(out / "agents"),
                  BACKPLANE_NO_UPDATE="1", XDG_RUNTIME_DIR=str(out / "run"),
                  GPUI_TEST_OCCLUDED_FRAMES="1", BACKPLANE_GPUI_HOLD="1", BACKPLANE_GPUI_RECTS="1")
# Exercise discovery before Studio can populate a mesh cache. The package places
# the helper beside the hub, one directory above the CLI. Run outside both folders.
if packaged and os.environ.get("MAC_STUDIO") == "1" and board.stem == "quad_power_profiler":
    helper = hub_runtime.parent / "backplane-step2glb"
    if not os.access(helper, os.X_OK) or (hub_runtime / helper.name).exists():
        raise RuntimeError(f"Expected STEP helper only at {helper}")
    if not Path(os.environ["KICAD10_3DMODEL_DIR"]).is_absolute():
        raise ValueError("Use an absolute model directory")
    # Missing model files can be silently omitted before proxy warnings are emitted.
    models = re.findall(r'\(model\s+"\$\{KIPRJMOD\}/(3d/[^"]+\.st(?:ep|p))"',
                        (project / board.name).read_text(encoding="utf-8"), re.I)
    if not models or not all((project / model).is_file() for model in models):
        raise RuntimeError(f"Incomplete project-local STEP fixtures: {sorted(set(models))}")
    print("QPP local STEP models", len(set(models)), "placements", len(models), flush=True)
    parts = out / "parts.glb"
    work = out / "export"
    work.mkdir()
    run = subprocess.run([hub_runtime / "blood-kicad-cli", "pcb", "export", "glb",
                          "--subst-models", "--no-board-body", "--no-dnp",
                          "-o", parts, project / board.name], cwd=work, timeout=180,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    (out / "parts.log").write_text(run.stdout)
    run.check_returncode()
    boxes = [line for line in run.stdout.splitlines() if "using a box" in line.lower()]
    if boxes:
        raise RuntimeError(f"{len(boxes)} proxy warnings on QPP, first: {boxes[0]}")
    with parts.open("rb") as f:
        header = f.read(20)
        if header[:4] != b"glTF" or header[16:] != b"JSON":
            raise ValueError("Expected GLB parts")
        scene = json.loads(f.read(int.from_bytes(header[12:16], "little")))
    counts = [scene["accessors"][prim["indices"]]["count"]
              for mesh in scene["meshes"] for prim in mesh["primitives"]]
    if not counts or max(counts) <= 36:
        raise ValueError("No detailed QPP component mesh found")
    print("PASS packaged STEP discovery", len(scene["nodes"]), "nodes", parts.stat().st_size, "bytes", flush=True)

now = int(time.time() * 1000)
with (out / "hub/events.jsonl").open("w") as events:
    for event in [
        {"$":"ProjectCreated","id":"p1","title":"PCB","root":str(project),"at":now},
        {"$":"ThreadCreated","id":"t1","project":"p1","title":"Embedded KiCad","env":"local",
         "branch":"","worktree":"","provider":"claude","model":"","at":now}]:
        print(json.dumps(event), file=events)
with socket.socket() as probe:
    probe.bind(("127.0.0.1", 0))
    port = str(probe.getsockname()[1])
url = "http://127.0.0.1:" + port

def launch(stack, name, *args):
    log = stack.enter_context((out / (name+".log")).open("wb"))
    child = stack.enter_context(subprocess.Popen([os.environ[name+"_BIN"], *args],
                                                 stdout=log, stderr=subprocess.STDOUT))
    def stop():
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(5)
            except subprocess.TimeoutExpired:
                child.kill()
    stack.callback(stop)
    return child

def ready(child, check, attempts=300):
    for _ in range(attempts):
        if child.poll() is not None:
            raise RuntimeError((child.args, child.returncode))
        try:
            if check():
                return
        except OSError:
            pass
        time.sleep(.1)
    raise TimeoutError(child.args)

def check_camera(camera):
    # Initial fit at the editor's lower clamp often means layout collapsed.
    if not (0.001 < camera["px_per_mm"] < math.inf and all(map(math.isfinite, camera["center_mm"]))):
        raise ValueError(camera)
    # Clients before Blood 7fc9e56 omit viewport_px. A null value on newer
    # clients means the pane has never measured a drawable viewport.
    if "viewport_px" in camera:
        size = camera["viewport_px"]
        if not size or len(size) != 2 or not all(1 < n < math.inf for n in size):
            raise ValueError(camera)

def probe_pin(child, pin, stored_pin=None):
    def rpc(method, **params):
        steps = json.dumps([dict(method=method, params=params)])
        cmd = [os.environ["MAC_JS_BIN"], os.environ["MAC_RPC_JS"], port, token, steps]
        reply = json.loads(subprocess.check_output(cmd, timeout=30).splitlines()[0])
        if not reply["ok"]:
            raise RuntimeError(reply["error"])
        return reply["result"]

    target = (project / child).resolve(strict=True)
    target.relative_to(project)
    items = rpc("kicad.blood.scene", root=str(project), path=str(target))["items"]
    ref, number = (stored_pin or pin).split(".")
    item, = [i for i in items if i["kind"] == 21 and i["name"] == number
             and 0 <= i["parent"] < len(items) and items[i["parent"]]["ref"] == ref]
    part = items[item["parent"]]
    root_sheet = project / board.with_suffix(".kicad_sch").name
    result = rpc("editor.kicad.select", project=str(root_sheet), pins=[pin],
                 zoom=True, show="SCH", **{"from": "viewer"})
    assert result["via"] == "blood" and result["found"]["pins"] == [pin], result
    selected = request("selection.get")
    assert not selected["uuids"], selected
    focus, = selected["children"]
    assert focus["number"] == number and focus["parent"] == part["uuid"], focus
    actual = request("camera.get")
    check_camera(actual)
    center = [(item[a+"0"] + item[a+"1"]) / 2e6 for a in "xy"]
    assert math.dist(center, actual["center_mm"]) < 1e-5, (actual, center)
    print("PASS root to child", child, pin, actual, flush=True)


with ExitStack() as hub:
    server = launch(hub, "HUB", "--home", out/"hub", "--host", "127.0.0.1",
                    "--port", port, "--no-tailscale", "--foreground")
    token = out / "hub/token"
    ready(server, lambda: token.exists() and urlopen(url+"/hello", timeout=1).status == 200)
    if os.environ.get("MAC_STUDIO") == "1":
        os.environ.update(BACKPLANE_STUDIO_TIMING="1", BACKPLANE_GPUI_AUDIT="1",
                          BACKPLANE_GPUI_SNAP_DIR=str(out))
        script = out / "studio.json"
        script.write_text(json.dumps([{"select": 0}, {"wait": 2000}, {"click": "rail:3D"},
                                      {"wait": 16000}, {"pointer": "studio:top"}, {"wait": 4000},
                                      {"pointer": "studio:inspector"}, {"wait": 700},
                                      {"pointer": "studio:ev+"}, {"wait": 3500},
                                      {"pointer": "studio:inspector"}, {"wait": 700},
                                      {"pointer": "studio:export"}, {"wait": 40000}]))
        with ExitStack() as client:
            gui = launch(client, "CLIENT", "--url", url, "--token-file", token,
                         "--script", script, "--exit-after", "70")
            def captured():
                return any(f.stat().st_size > 1024 for f in out.glob("studio-*.png"))
            ready(gui, captured, 600)
            snapshot, = out.glob("studio-*.png")
            with snapshot.open("rb") as image:
                header = image.read(24)
            assert header.startswith(b"\x89PNG\r\n\x1a\n"), snapshot
            size = tuple(int.from_bytes(header[i:i+4], "big") for i in (16, 20))
            assert min(size) > 0 and max(size) >= 2560, size
            frames = [line.split() for line in (out / "CLIENT.log").read_text().splitlines()
                      if line.startswith("GPUI Studio frame ")]
            assert any(row[-3] == "0" for row in frames), frames
            traced = [row for row in frames if row[-3] == "32" and row[-1] == "top"]
            assert any(row[-1] == "hero" for row in frames), frames
            assert len({row[3] for row in traced}) >= 2, frames
            assert any('"id":"studio:ev+"' in line and '"dispatched":true' in line
                       for line in (out / "CLIENT.log").read_text().splitlines()), frames
            print("PASS live Metal", traced[-1], size, flush=True)
        (out/"CLIENT.log").rename(out/"studio.log")
    for rail, doc in (("Board", "pcb"), ("Schematic", "sch")):
        runtime = out / "run"
        script = out / (doc+".json")
        script.write_text(json.dumps([{"select":0},{"wait":2000},{"click":"rail:"+rail},
                                      {"wait":2500},{"click":"ui:Edit"},{"wait":60000}]))
        with ExitStack() as client:
            gui = launch(client, "CLIENT", "--url", url, "--token-file", token,
                         "--script", script, "--exit-after", "70")
            ready(gui, lambda: any(runtime.glob("backplane-blood/*.sock")))
            path, = runtime.glob("backplane-blood/*.sock")
            def request(command, **params):
                with socket.socket(socket.AF_UNIX) as conn:
                    conn.settimeout(10)
                    conn.connect(str(path))
                    conn.sendall((json.dumps(dict(id=1, cmd=command, document=doc, params=params))+"\n").encode())
                    reply = json.loads(conn.makefile().readline())
                    if not reply.get("ok"):
                        if command == "review.get" and reply.get("error") == f"{doc} is not open":
                            return None
                        raise RuntimeError(reply)
                    return reply["result"]
            if request("ping") != "pong":
                raise RuntimeError("Unexpected editor IPC response")
            # A socket exists before the canvas has measured its real viewport.
            def presented():
                frame = request("review.get", frame_stats_only=True)
                if frame and frame["complete"] and frame["presented"] > 0:
                    print("Presented", doc, frame, flush=True)
                    return True
                return False
            ready(gui, presented)
            camera = request("camera.get")
            check_camera(camera)
            print(rail, camera, flush=True)
            if doc == "sch" and len(sys.argv) > 2:
                probe_pin(*sys.argv[2:])
        log = (out/"CLIENT.log").rename(out/(doc+".log"))
        # The editor counts submitted frames even when Metal gives up before presentation.
        # Intermediate "scene too large" messages can be followed by a successful retry.
        if b"instance buffer size grew too large" in log.read_bytes():
            raise RuntimeError(f"Metal dropped a {doc} frame at the instance buffer limit. See {log}")
        if path.is_socket():
            path.unlink()
if packaged:
    cli = hub_runtime / "blood-kicad-cli"
    lines = (out / "HUB.log").read_text().splitlines()
    if not any("runtime ok " in line and f" at {cli};" in line for line in lines):
        raise RuntimeError(f"Hub did not confirm the packaged Blood runtime at {cli}")
    print("PASS packaged Blood discovery", cli)
PY
