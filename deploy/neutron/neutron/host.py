"""Neutron in an ordinary script or shell: which folder it works in, and asking Backplane before a write when it runs under it.

Backplane gives an agent's shell three variables. `NEUTRON_ROOT` is the thread's project. `NEUTRON_HOST` and `NEUTRON_HOST_KEY` are an
address on this machine that answers one question, "may this thread write this file", and takes the document's lock and the turn's
snapshot when it may. Without them (a person's own terminal) nobody is asked.
"""
from __future__ import annotations

import json
import os
import urllib.error
import urllib.request
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .errors import NeutronError

if TYPE_CHECKING:
    from .safety import ProjectCache
    from .sdk import Neutron

WAIT_S = 60.0  # a lock and a snapshot take a moment
RUNNING: list["Neutron"] = []  # the `nt` of the script this worker runs now


def project_root() -> Path | None:
    r = os.environ.get("NEUTRON_ROOT")
    return Path(os.path.realpath(r)) if r else None


def root_for(folder: Path) -> Path:
    """The thread's project when `folder` is in it, else the folder itself."""
    folder, root = Path(os.path.realpath(folder)), project_root()
    return root if root and folder.is_relative_to(root) else folder


def _ask(url: str, key: str, path: Path) -> str | None:
    req = urllib.request.Request(url, json.dumps({"path": str(path)}).encode(), {"Content-Type": "application/json", "Authorization": f"Bearer {key}"})
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=WAIT_S) as r:
            answer = json.loads(r.read(65536))
    except urllib.error.HTTPError as e:
        return f"Backplane refused ({e.code})"
    except (OSError, ValueError):
        return "Backplane did not answer. Use neutron_exec."
    if not isinstance(answer, dict) or "refused" not in answer:
        return "Backplane gave no clear answer. Use neutron_exec."
    return answer["refused"]


def attach(cache: "ProjectCache") -> "ProjectCache":
    """Make writes in the thread's project ask Backplane first. A copy elsewhere is nobody else's."""
    url, key, root = os.environ.get("NEUTRON_HOST", ""), os.environ.get("NEUTRON_HOST_KEY", ""), project_root()
    if root is None:
        return cache
    if not url.startswith("http://127.0.0.1:"):
        cache.may_write = lambda path: "Backplane's address is missing. Use neutron_exec." if path.is_relative_to(root) else None
    else:
        cache.may_write = lambda path: _ask(url, key, path) if path.is_relative_to(root) else None
    return cache


def open_project(path: str | os.PathLike[str] | None = None) -> "Neutron":
    """`neutron.open()`: `nt` for the project here, or for a folder or KiCad file. In a running script, that script's own `nt`."""
    if RUNNING:
        nt = RUNNING[-1]
        if path is not None:
            nt.open(str(path))
        return nt
    from . import safety, sdk
    p = Path(path) if path is not None else Path.cwd()
    if not p.exists():
        raise NeutronError(f"{p} does not exist")
    p = Path(os.path.realpath(p))
    root = root_for(p if p.is_dir() else p.parent)
    nt = sdk.Neutron(attach(safety.ProjectCache(root)))
    if p != root and (p.is_file() or any(p.glob("*.kicad_pro"))):
        nt.open(str(p))
    return nt


_shared: Any = None


def shared() -> "Neutron":
    """`from neutron import nt`: one per process."""
    global _shared
    if RUNNING:
        return RUNNING[-1]
    if _shared is None:
        _shared = open_project()
    return _shared
