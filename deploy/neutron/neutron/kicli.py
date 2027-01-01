"""The one place Neutron starts a program of KiCad's."""
from __future__ import annotations

import functools
import os
import shutil
import subprocess

from .errors import NeutronError


def cli_path() -> str | None:
    """NEUTRON_KICAD_CLI (set by the host), else kicad-cli on PATH."""
    return os.environ.get("NEUTRON_KICAD_CLI") or shutil.which("kicad-cli")


def run_cli(args: list[str], timeout: float = 90) -> subprocess.CompletedProcess[str]:
    exe = cli_path()
    if not exe:
        raise NeutronError("kicad-cli was not found. Install KiCad 9 or 10, or set NEUTRON_KICAD_CLI.")
    if args and args[0] == exe:
        args = args[1:]
    try:
        done = subprocess.run(
            [exe, *args], capture_output=True, text=True, encoding="utf-8", errors="replace",
            stdin=subprocess.DEVNULL, timeout=timeout, check=False,
        )
    except subprocess.TimeoutExpired:
        raise NeutronError(f"kicad-cli {' '.join(args[:3])} took longer than {timeout:.0f} s") from None
    except OSError as e:
        raise NeutronError(f"kicad-cli could not start: {e.strerror or e}") from None
    if done.returncode and "Failed to load" in done.stderr + done.stdout:
        # Its message is the same for a newer format as for a damaged file.
        raise NeutronError(f"kicad-cli {cli_version()} cannot load this file. If a newer KiCad wrote it, use that KiCad's kicad-cli (NEUTRON_KICAD_CLI).")
    return done


@functools.lru_cache(maxsize=4)
def _version(exe: str) -> str | None:
    try:
        p = run_cli(["version"], timeout=20)
    except NeutronError:
        return None
    lines = p.stdout.strip().splitlines()
    return lines[-1].strip() if p.returncode == 0 and lines else None


def cli_version() -> str | None:
    """Read once per program: starting kicad-cli takes about 0.1 s."""
    exe = cli_path()
    return _version(exe) if exe else None


def cli_major() -> int | None:
    v = cli_version() or ""
    head = v.split(".", 1)[0]
    return int(head) if head.isdigit() else None
