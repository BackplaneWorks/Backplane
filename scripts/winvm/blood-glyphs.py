"""Fingerprint complete Gerber layers with outline fonts on both platforms."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def fingerprints(runtime, boards):
    cli = runtime / ("blood-kicad-cli.exe" if os.name == "nt" else "blood-kicad-cli")
    env = os.environ.copy()
    env.pop("BLOOD_KICAD_BRIDGE", None)
    env.pop("BLOOD_KICAD_UNVERIFIED", None)
    # Only the paired exports see these additional fonts. The ordinary sweep
    # still exercises the platform's own installed font discovery.
    data = Path(__file__).resolve().parent / "glyph-data"
    fonts = {}
    if data.is_dir():
        env["XDG_DATA_HOME"] = data.as_posix()
        fonts = {p.name: hashlib.sha256(p.read_bytes()).hexdigest()
                 for p in (data / "fonts").glob("*.ttf")}
        if not fonts:
            raise ValueError("Empty glyph fixture")
    layers = export_layers(cli, boards, env)
    if fonts and os.name == "nt":
        verify_windows_roots(cli, boards, env, data / "fonts", layers)
    result = dict(revision=(runtime / "REVISION").read_text().strip(), layers=layers)
    if fonts:
        result["fixture_fonts"] = fonts
    return result


def verify_windows_roots(cli, boards, env, fonts, expected):
    # Set only the child process environment. Keep SystemRoot intact so the
    # Windows loader can find its DLLs. An empty control catches a CLI that
    # replays the board cache regardless of which font folders it sees.
    with tempfile.TemporaryDirectory(prefix="Font discovery ") as temp:
        root = Path(temp)
        base = env.copy()
        base.pop("XDG_DATA_HOME", None)
        base.update(HOME="", USERPROFILE="", WINDIR=str(root / "System"),
                    LOCALAPPDATA=str(root / "Local"))
        try:
            empty = export_layers(cli, boards, base)
        except subprocess.CalledProcessError as error:
            if error.returncode != 2:
                raise
        else:
            if empty == expected:
                raise ValueError("Empty font folders produced identical plots")
        for key, folder in [("WINDIR", "Fonts"),
                            ("LOCALAPPDATA", "Microsoft/Windows/Fonts")]:
            destination = Path(base[key]) / folder
            shutil.copytree(fonts, destination)
            actual = export_layers(cli, boards, base)
            if actual != expected:
                raise ValueError(f"{key} font discovery differs from XDG: {actual}")
            print(f"{key} discovery matched all four Gerber layers")
            shutil.rmtree(destination)


def export_layers(cli, boards, env):
    layers = {}
    for stem, names in [
        ("jetson-agx-thor-baseboard", ("User_Eco1", "User_Eco2")),
        ("tinytapeout-demo", ("F_Silkscreen", "B_Silkscreen")),
    ]:
        board, = boards.rglob(stem + ".kicad_pcb")
        with tempfile.TemporaryDirectory() as work:
            subprocess.run([cli, "pcb", "export", "gerbers", "-o", work, board],
                           check=True, timeout=180, env=env)
            for name in names:
                layer, = Path(work).glob(f"{stem}-{name}.*")
                data = layer.read_bytes().replace(b"\r\n", b"\n")
                regions = data.splitlines().count(b"G36*")
                if not regions or regions != data.splitlines().count(b"G37*"):
                    raise ValueError(f"Missing or incomplete regions on {layer.name}")
                layers[layer.name] = dict(regions=regions, sha256=hashlib.sha256(data).hexdigest())
    return layers


if __name__ == "__main__":
    runtime, boards, output = map(Path, sys.argv[1:])
    output.write_bytes(json.dumps(fingerprints(runtime.resolve(), boards.resolve()),
                                  sort_keys=True, indent=2).encode() + b"\n")
