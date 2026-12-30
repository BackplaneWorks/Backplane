"""Mount and launch the release image without install.sh or an existing Backplane home."""
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request


def run(*args, **kwargs):
    return subprocess.run(args, check=True, timeout=120, **kwargs)


def verify(item):
    run("codesign", "--verify", "--deep", "--strict", item)


def smoke(root, app, tag, older=None):
    root.mkdir()
    prefix = root / "test prefix" if older else root / ".local/share/backplane"
    hub = root / "hub"
    (root / "agents").mkdir()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = {k: v for k, v in os.environ.items() if not k.startswith("BACKPLANE_")}
    env.update(BACKPLANE_TELEMETRY="off", HOME=str(root), BACKPLANE_HOME=str(hub), BACKPLANE_GPUI_CONFIG=str(root / "config"),
               BACKPLANE_PORT=str(port), BACKPLANE_NO_TAILSCALE="1", BACKPLANE_NO_UPDATE="1",
               BACKPLANE_AGENTS=str(root / "agents"), BACKPLANE_GUARD_PROBE="1", BACKPLANE_GUARD_STABLE="4")
    guard = prefix / "backplane"
    pointer = prefix / "CURRENT"
    builds = prefix / "builds"
    build = builds / tag
    commit = (app / "Contents/Resources/build/COMMIT").read_text().strip()
    log = root / "client.log"
    if older:
        env["BACKPLANE_PREFIX"] = str(prefix)
        previous = "v" + run(older / "backplane", "--version", env=env, capture_output=True,
                             text=True).stdout.split()[-1].lstrip("v")
        builds.mkdir(parents=True)
        run("ditto", older, builds / previous)
        shutil.copy2(older / "backplane", guard)
        pointer.write_text(previous + "\n")
    try:
        if older:
            with (root / "guard.log").open("wb") as output:
                live = subprocess.Popen([guard, "hub", "run", "--home", hub, "--port", str(port),
                                         "--builds", prefix, "--default", "--", "--foreground", "--no-tailscale"],
                                        env=env, stdout=output, stderr=subprocess.STDOUT)
            for _ in range(120):
                assert live.poll() is None
                state = hub / "guard/status.json"
                if state.exists() and json.loads(state.read_text())["stable"]:
                    break
                time.sleep(.25)
            else:
                raise RuntimeError("previous guard did not stabilize")
        with log.open("wb") as output:
            client = subprocess.Popen([app / "Contents/MacOS/Backplane", "--exit-after", "60"],
                                      env=env, stdout=output, stderr=subprocess.STDOUT)
        try:
            for _ in range(240):
                if client.poll() is not None:
                    raise RuntimeError("client exited early")
                if (pointer.exists() and pointer.read_text().strip() == tag
                        and '"event":"usable"' in log.read_text(errors="replace")):
                    break
                time.sleep(.25)
            else:
                raise RuntimeError("no usable desktop or CURRENT")
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/hello", timeout=5) as response:
                hello = run(sys.executable, Path(__file__).with_name("cbor_hello.py"),
                            input=response.read(), capture_output=True).stdout.decode().strip()
            version, sha = hello.split()
            assert version == tag[1:] and commit.startswith(sha), hello
            assert (build / "COMMIT").read_text().strip() == commit
            assert (root / ".local/bin/backplane").samefile(guard)
            assert os.access(root / ".local/bin/backplane-app", os.X_OK)
            assert (hub / "guard/status.json").exists()
            if older:
                assert json.loads(state.read_text())["guardPid"] == live.pid
            print(root.name, "CURRENT", tag, "usable desktop and /hello", hello)
        finally:
            if client.poll() is None:
                client.terminate()
                client.wait(timeout=10)
    except Exception:
        if log.exists():
            print(log.read_text(errors="replace")[-1400:])
        raise
    finally:
        if guard.exists():
            run(guard, "hub", "stop", "--home", hub, env=env)
            if older:
                live.wait(timeout=15)


def check_selection(home, app, tag):
    # Stand-in clients make a downgrade or a rollback loop observable without opening a window.
    prefix = home / "custom prefix"
    env = dict(HOME=str(home), BACKPLANE_PREFIX=str(prefix), PATH="/usr/bin:/bin",
               BACKPLANE_AGENTS=str(home / "agents"), BACKPLANE_NO_TAILSCALE="1",
               BACKPLANE_NO_UPDATE="1", BACKPLANE_HOME=str(home / "hub"))
    for current in (tag, "v99999.0.0", "v0.0.0"):
        build = prefix / "builds" / current
        build.mkdir(parents=True, exist_ok=True)
        client = build / "backplane-gpui"
        client.write_text('#!/bin/sh\necho "$0"\n')
        client.chmod(0o755)
        pointer = prefix / "CURRENT"
        pointer.write_text(current + "\n")
        if current == "v0.0.0":
            (prefix / "BAD").write_text(tag + "\trolled back\n")
        before = pointer.stat().st_ino
        actual = run(app / "Contents/MacOS/Backplane", env=env, text=True, capture_output=True)
        assert actual.stdout.strip() == str(client)
        assert pointer.stat().st_ino == before and not (prefix / "backplane").exists()
    print("Preserved CURRENT for equal, newer and rolled-back builds")


def main(image, tag, older=None):
    verify(image)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        volume = root / "mount"
        volume.mkdir()
        run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", volume, image)
        try:
            assert os.readlink(volume / "Applications") == "/Applications"
            for f in (".DS_Store", ".background.tiff", ".VolumeIcon.icns"):
                assert (volume / f).stat().st_size > 0
            mounted = volume / "Backplane.app"
            verify(mounted)
            copy = root / "Applications/Backplane.app"
            run("ditto", mounted, copy)
            verify(copy)
            check_selection(root / "selection", mounted, tag)
            smoke(root / "fresh", copy, tag)
            if older:
                smoke(root / "upgrade", mounted, tag, Path(older).resolve())
        finally:
            run("hdiutil", "detach", volume)


if __name__ == "__main__":
    main(*sys.argv[1:])
