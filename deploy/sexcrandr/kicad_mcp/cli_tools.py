"""Minimal standalone kicad-cli locator for Backplane's bundled sexcrandr prep helper."""
from __future__ import annotations

import os
import shutil
from pathlib import Path


def kicad_cli_path() -> str | None:
    if env := os.environ.get("KICAD_CLI"):
        if Path(env).is_file():
            return env
    # Prefer Backplane's own bundled KiCad runtime (supports 10.99+ files) before stock KiCad
    bp_root = Path.home() / "Library" / "Application Support" / "backplane" / "hub" / "kicad"
    if bp_root.is_dir():
        cands = sorted(bp_root.glob("*/KiCad.app/Contents/MacOS/kicad-cli"), reverse=True)
        for cand in cands:
            if cand.is_file():
                return str(cand)
    if found := shutil.which("kicad-cli"):
        return found
    for cand in (
        "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli",
        "/opt/homebrew/bin/kicad-cli",
        "/usr/local/bin/kicad-cli",
    ):
        if Path(cand).is_file():
            return cand
    return None
