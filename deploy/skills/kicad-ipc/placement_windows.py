"""Optional read-only KiStack checks on Windows. Invoke with py -3.12 -I -B."""
import argparse
import errno
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import sysconfig

CHECKS = ("pin_sides.py", "placement_audit.py", "route_check.py")
# Load only the pinned packages and the skill's own modules. Even global site
# packages can contain a different protobuf or an incompatible native wheel.
CHILD = """
import runpy, sys
packages, scripts, script = sys.argv[1:4]
sys.path[:0] = [scripts, packages]
import ipc_board, grid_router, numpy, shapely
if script:
    sys.argv = sys.argv[3:]
    runpy.run_path(script, run_name='__main__')
"""


def environment(socket):
    env = {k: v for k, v in os.environ.items()
           if k.upper() not in ("PYTHONHOME", "PYTHONPATH", "VIRTUAL_ENV",
                                "KICAD_API_SOCKET", "KICAD_API_TOKEN")}
    env["KICAD_API_SOCKET"] = socket
    return env


def command(packages, scripts, script="", *args):
    return [sys.executable, "-I", "-S", "-B", "-X", "utf8", "-c", CHILD,
            str(packages), str(scripts), str(scripts / script) if script else "", *args]


def acquire(lock):
    import msvcrt

    # LK_LOCK gives up after ten seconds. Wait through a cold install
    # (180s) and both import checks (30s each) by another agent.
    deadline = time.monotonic() + 270
    while True:
        try:
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            return
        except OSError as exc:
            if exc.errno not in (errno.EACCES, errno.EAGAIN, errno.EDEADLK) or time.monotonic() >= deadline:
                raise
            time.sleep(0.25)


def dependencies(skill, cache, env):
    requirements = skill / "requirements.txt"
    key = hashlib.sha256(requirements.read_bytes()).hexdigest()[:16] + "-" + sys.implementation.cache_tag
    key += "-" + sysconfig.get_platform()
    packages = cache / key
    cache.mkdir(parents=True, exist_ok=True)

    def healthy(folder):
        if not folder.is_dir():
            return False
        try:
            result = subprocess.run(command(folder, skill / "scripts"), env=env,
                                    stderr=subprocess.DEVNULL, timeout=30)
            return result.returncode == 0
        except subprocess.TimeoutExpired:
            return False

    if healthy(packages):
        return packages

    # Serialize setup and repair. Windows releases the byte lock on close or
    # process exit, even if a previous install was interrupted.
    with (cache / (key + ".lock")).open("a+b") as lock:
        acquire(lock)
        if healthy(packages):
            return packages
        with tempfile.TemporaryDirectory(dir=cache) as work:
            stage = Path(work) / "packages"
            subprocess.run([sys.executable, "-I", "-m", "pip", "--isolated",
                            "--disable-pip-version-check", "install", "--quiet",
                            "--target", str(stage), "--ignore-installed", "--only-binary=:all:",
                            "--require-hashes", "-r", str(requirements)],
                           env=env, check=True, timeout=180)
            subprocess.run(command(stage, skill / "scripts"), env=env, check=True, timeout=30)
            if packages.exists():
                packages.rename(Path(work) / "broken")
            stage.rename(packages)
    return packages


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("socket", help="api_socket from kicad_ipc_status for the open board")
    parser.add_argument("script", choices=CHECKS)
    parser.add_argument("args", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if not args.socket.startswith("ipc://") or not args.socket[6:]:
        parser.error("pass the current local KiCad api_socket")
    if sys.platform != "win32" or sys.version_info < (3, 12) or not sys.flags.isolated:
        parser.error("use isolated Windows Python 3.12+ (-I) or native kicad_edit")
    home = Path(__file__).resolve().parents[3]
    skill = home / "kistack" / "skills" / "layout-placement"
    env = environment(args.socket)
    try:
        packages = dependencies(skill, home / "cache" / "placement", env)
        return subprocess.call(command(packages, skill / "scripts", args.script, *args.args), env=env)
    except (OSError, subprocess.SubprocessError) as exc:
        sys.exit(f"KiStack check unavailable ({exc}). Use native kicad_edit.")


if __name__ == "__main__":
    sys.exit(main())
