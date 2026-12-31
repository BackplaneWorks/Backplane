"""Mount and launch the release image without install.sh or an existing Backplane home."""
import errno
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

TRANSIENT_RM_ERRNOS = frozenset({errno.ENOTEMPTY, errno.EBUSY, errno.ENOENT})


def run(*args, timeout=120, **kwargs):
    return subprocess.run(args, check=True, timeout=timeout, **kwargs)


def verify(item):
    run("codesign", "--verify", "--deep", "--strict", item)


def read_guard_pids(hub):
    """Return any live-candidate (guardPid, hubPid) recorded in hub/guard/status.json."""
    state = hub / "guard/status.json"
    if not state.exists():
        return set()
    try:
        data = json.loads(state.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return set()
    pids = set()
    for key in ("guardPid", "hubPid"):
        pid = data.get(key)
        if isinstance(pid, int) and not isinstance(pid, bool) and pid > 1 and pid != os.getpid():
            pids.add(pid)
    return pids


def process_command(pid):
    """Return the command line of `pid` (via ps), or None if exited/unreadable."""
    try:
        res = subprocess.run(
            ["ps", "-o", "args=", "-p", str(pid)],
            capture_output=True,
            text=True,
            timeout=5,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if res.returncode != 0:
        return None
    cmd = res.stdout.strip()
    return cmd or None


def is_owned_process(pid, markers, *, get_command=process_command):
    """Verify `pid` still exists AND its command line references this test's temp directory."""
    if not markers:
        return False
    cmd = get_command(pid)
    if not cmd:
        return False
    return any(marker in cmd for marker in markers)


def wait_for_pids(pids, markers, *, timeout=20.0, term_timeout=5.0, kill_timeout=2.0, interval=0.1,
                  get_command=process_command, kill_fn=os.kill, sleep=time.sleep, monotonic=time.monotonic):
    """Wait for owned guard/hub PIDs to exit; verify ownership before SIGTERM/SIGKILL and raise if any survive."""
    marker_set = {str(m) for m in markers if m}
    remaining = {
        p for p in pids
        if isinstance(p, int) and not isinstance(p, bool) and p > 1 and p != os.getpid()
    }
    if not remaining or not marker_set:
        return

    def live_owned(candidates):
        return {p for p in candidates if is_owned_process(p, marker_set, get_command=get_command)}

    def poll_until(deadline):
        nonlocal remaining
        while remaining:
            remaining = live_owned(remaining)
            if not remaining or monotonic() >= deadline:
                break
            sleep(interval)

    poll_until(monotonic() + timeout)
    if not remaining:
        return

    for pid in list(remaining):
        # Re-verify identity immediately before signalling so a recycled PID is never touched.
        if not is_owned_process(pid, marker_set, get_command=get_command):
            remaining.discard(pid)
            continue
        try:
            kill_fn(pid, signal.SIGTERM)
        except ProcessLookupError:
            remaining.discard(pid)
    poll_until(monotonic() + term_timeout)
    if not remaining:
        return

    for pid in list(remaining):
        if not is_owned_process(pid, marker_set, get_command=get_command):
            remaining.discard(pid)
            continue
        try:
            kill_fn(pid, signal.SIGKILL)
        except ProcessLookupError:
            remaining.discard(pid)
    poll_until(monotonic() + kill_timeout)
    if remaining:
        details = ", ".join(f"{p} ({get_command(p) or 'unknown'})" for p in sorted(remaining))
        raise RuntimeError(f"owned guard/hub processes did not exit after SIGKILL: {details}")


def stop_popen(proc, *, term_timeout=10.0, kill_timeout=5.0):
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=term_timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=kill_timeout)


def _remaining_entries(path, limit=20):
    if not path.exists():
        return []
    entries = []
    for root, dirs, files in os.walk(path):
        rel_root = Path(root).relative_to(path)
        for name in sorted(dirs) + sorted(files):
            entries.append(str(rel_root / name) if str(rel_root) != "." else name)
            if len(entries) >= limit:
                return entries
    return entries


def remove_tree(path, *, timeout=10.0, interval=0.1,
                rmtree=shutil.rmtree, sleep=time.sleep, monotonic=time.monotonic):
    """Remove a temp directory, retrying transient ENOTEMPTY/EBUSY/ENOENT races."""
    target = Path(path)
    deadline = monotonic() + timeout
    last_err = None
    while target.exists():
        try:
            rmtree(target)
            return
        except OSError as exc:
            if exc.errno not in TRANSIENT_RM_ERRNOS:
                raise
            last_err = exc
            if not target.exists():
                return
            if monotonic() >= deadline:
                remaining = _remaining_entries(target)
                detail = ", ".join(remaining) if remaining else "<none>"
                raise OSError(
                    exc.errno,
                    f"{exc.strerror} after {timeout:.1f}s retrying cleanup of {target}; remaining entries: {detail}",
                    exc.filename or str(target),
                ) from last_err
            sleep(interval)


def is_mounted(volume):
    try:
        return os.path.ismount(volume)
    except OSError:
        return False


def detach_volume(volume, *, attempts=4, interval=0.5, detach_timeout=30, runner=run, sleep=time.sleep):
    last_err = None
    for attempt in range(attempts):
        try:
            args = ["hdiutil", "detach", volume] if attempt < attempts - 1 else ["hdiutil", "detach", "-force", volume]
            runner(*args, timeout=detach_timeout)
            return
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as exc:
            last_err = exc
            if attempt + 1 < attempts:
                sleep(interval)
    raise last_err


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
    live = None
    client = None
    primary_exc = None
    markers = {str(root), str(root.resolve()), str(hub), str(prefix)}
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
    except BaseException as exc:
        primary_exc = exc
        if log.exists():
            print(log.read_text(errors="replace")[-1400:])
        raise
    finally:
        # `backplane hub stop` acknowledges "stopping" before the guard finishes stopping the hub
        # child and unpinning the build under `prefix` (native/guard/src/run.rs). Isolate every
        # teardown stage (including stopping `client`) so one failure never skips waiting on the
        # remaining processes and never masks a primary smoke failure.
        teardown_errors = []
        if client is not None:
            try:
                stop_popen(client)
            except Exception as exc:
                teardown_errors.append(exc)
        pids = read_guard_pids(hub)
        if guard.exists():
            try:
                run(guard, "hub", "stop", "--home", hub, env=env)
            except Exception as exc:
                teardown_errors.append(exc)
            pids |= read_guard_pids(hub)
        if live is not None:
            try:
                try:
                    live.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    stop_popen(live, term_timeout=5.0, kill_timeout=2.0)
            except Exception as exc:
                teardown_errors.append(exc)
            pids.discard(live.pid)
        try:
            wait_for_pids(pids, markers)
        except Exception as exc:
            teardown_errors.append(exc)
        if teardown_errors:
            if primary_exc is not None:
                for err in teardown_errors:
                    print(f"smoke teardown error (after primary failure): {err}", file=sys.stderr)
            else:
                raise teardown_errors[0]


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
    temp = Path(tempfile.mkdtemp(prefix="backplane-mac-dmg-"))
    volume = None
    attached = False
    primary_exc = None
    try:
        root = temp.resolve()
        volume = root / "mount"
        volume.mkdir()
        run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", volume, image)
        attached = True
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
    except BaseException as exc:
        primary_exc = exc
        raise
    finally:
        cleanup_err = None
        needs_detach = volume is not None and (attached or is_mounted(volume))
        safe_to_remove = True
        if needs_detach:
            try:
                detach_volume(volume)
            except Exception as exc:
                cleanup_err = exc
                safe_to_remove = False
            if safe_to_remove and is_mounted(volume):
                cleanup_err = RuntimeError(f"volume remained mounted after detach: {volume}")
                safe_to_remove = False
        if safe_to_remove:
            try:
                remove_tree(temp)
            except Exception as exc:
                if cleanup_err is None:
                    cleanup_err = exc
        else:
            print(f"skipping remove_tree({temp}): disk image volume was not detached cleanly", file=sys.stderr)
        if cleanup_err is not None:
            if primary_exc is not None:
                print(f"main cleanup error (after primary failure): {cleanup_err}", file=sys.stderr)
            else:
                raise cleanup_err


if __name__ == "__main__":
    main(*sys.argv[1:])
