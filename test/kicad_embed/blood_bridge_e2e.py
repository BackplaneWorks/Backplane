#!/usr/bin/env python3
"""Every KiCad command line the hub runs, on Blood's CLI, with a recorder in place of the regular KiCad.

  blood_bridge_e2e.py RUNTIME BOARD.kicad_pcb ...

A command that Blood hands on (LEAK) needs a regular KiCad; one that fails does not work at all. Outputs go to a temporary folder."""
import os, re, shutil, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# refused by Blood until its output matches KiCad (a fab would build from it), and what it says then; take one out when it is allowed
HELD = {"odb": "ODB++ export is unverified"}


def commands():
    """The hub's templates (cad.rs), and the commands its other modules put together."""
    text = (ROOT / "native/host/crates/bp-kicad-core/src/cad.rs").read_text(encoding="utf-8")
    out = []
    for m in re.finditer(r'(?:Chk|Out) \{ id: "([^"]+)".*?argv: &\[(.*?)\]', text):
        argv = re.findall(r'"((?:[^"\\]|\\.)*)"', m[2])
        if argv[:1] == ["{cli}"]:
            out.append((m[1], argv[1:]))
    if len(out) < 10:
        sys.exit("cad.rs is not written the way this test reads it")
    glb = ["pcb", "export", "glb"]
    shown = ["--include-pads", "--include-soldermask", "--include-silkscreen"]
    layers = "F.Cu,B.Cu,F.Mask,F.SilkS,Edge.Cuts"
    return out + [
        # solidread.rs
        ("glb-bare", [*glb, "--no-components", *shown, "-f", "-o", "{out}/bare.glb", "{pcb}"]),
        ("glb-parts", [*glb, "--subst-models", *shown, "-f", "-o", "{out}/parts.glb", "{pcb}"]),
        ("glb-full", [*glb, "--subst-models", *shown, "--include-tracks", "--include-zones", "--cut-vias-in-body", "-f", "-o", "{out}/full.glb", "{pcb}"]),
        # checkrun.rs
        ("netlist-xml", ["sch", "export", "netlist", "--format", "kicadxml", "-o", "{out}/n.xml", "{sch}"]),
        ("netlist-sexpr", ["sch", "export", "netlist", "--format", "kicadsexpr", "-o", "{out}/n.net", "{sch}"]),
        # review/mod.rs
        ("review-gerbers", ["pcb", "export", "gerbers", "--board-plot-params", "-o", "{out}/review", "{pcb}"]),
        # vrender.rs
        ("view-sch", ["sch", "export", "svg", "-o", "{out}/svg", "{sch}"]),
        ("view-pcb", ["pcb", "export", "svg", "--mode-single", "--page-size-mode", "2", "--exclude-drawing-sheet", "-l", layers, "-o", "{out}/view.svg", "{pcb}"]),
    ]


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    cli = Path(sys.argv[1]).resolve() / ("blood-kicad-cli.exe" if os.name == "nt" else "blood-kicad-cli")
    boards = [Path(b).resolve() for b in sys.argv[2:]]
    out = Path(tempfile.mkdtemp(prefix="bridge-", dir=os.environ.get("BP_TMP")))
    env_base = {k: v for k, v in os.environ.items() if k in ("HOME", "LANG")}
    if os.name == "nt":
        # Windows CreateProcess needs an executable; a shell script cannot record a leak.
        recorder = out / "kicad-cli.exe"
        source = """
public class BridgeRecorder {
    public static int Main(string[] args) {
        System.IO.File.WriteAllLines(System.Environment.GetEnvironmentVariable("BRIDGE_LOG"), args);
        return 99;
    }
}
"""
        subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                        "$ErrorActionPreference='Stop'; Add-Type -OutputType ConsoleApplication "
                        "-OutputAssembly $env:RECORDER -TypeDefinition $env:RECORDER_SOURCE"],
                       env=dict(os.environ, RECORDER_SOURCE=source, RECORDER=str(recorder)), check=True)
        for key in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP", "BACKPLANE_STEP2GLB", "KICAD10_3DMODEL_DIR"):
            if key in os.environ:
                env_base[key] = os.environ[key]
        env_base["PATH"] = str(Path(env_base["SYSTEMROOT"]) / "System32")
    else:
        env_base["PATH"] = "/usr/bin:/bin"
        recorder = out / "kicad-cli"
        recorder.write_text('#!/bin/sh\necho "$@" >> "$BRIDGE_LOG"\nexit 99\n')
        recorder.chmod(0o755)
    env_base["BLOOD_KICAD_BRIDGE"] = str(recorder)
    control = out / "control"
    result = subprocess.run([recorder, "probe"], env=dict(env_base, BRIDGE_LOG=str(control)), timeout=15)
    if result.returncode != 99 or control.read_text().strip() != "probe":
        sys.exit("Bridge recorder self-test failed")

    def run(job):
        board, (name, argv) = job
        d = out / board.stem / name
        for sub in ("drawings", "gerbers"):
            (d / sub).mkdir(parents=True)
        fill = {"{out}": str(d), "{pcb}": str(board), "{sch}": str(board.with_suffix(".kicad_sch")), "{name}": board.stem}
        argv = [re.sub(r"\{(?:out|pcb|sch|name)\}", lambda m: fill[m[0]], a) for a in argv]
        env = dict(env_base, BRIDGE_LOG=str(d / "leak"))
        begun = time.monotonic()
        try:
            r = subprocess.run([cli, *argv], env=env, capture_output=True, text=True, timeout=150)
            code, said = r.returncode, (r.stderr or r.stdout).strip()[-160:]
        except subprocess.TimeoutExpired:
            code, said = "none", "no answer in 150 s"
        made = any(p.is_file() and p.stat().st_size for p in d.rglob("*") if p.name != "leak")
        if (d / "leak").exists():
            state = "LEAK"
        elif name in HELD:
            state = "HELD" if code == 2 and HELD[name] in said and not made else "FAIL"
        else:
            state = "PASS" if code in (0, 5) and made else "FAIL"
        return board.stem, name, state, f"{time.monotonic() - begun:.1f}s", "" if state == "PASS" else f"exit {code} {said}"

    jobs = [(b, c) for c in commands() for b in boards]
    bad = held = 0
    with ThreadPoolExecutor(6) as pool:
        for board, name, state, took, why in pool.map(run, jobs):
            held += state == "HELD"
            bad += state in ("LEAK", "FAIL")
            print(f"[{state}] {board}: {name} {took} {why}", flush=True)
    shutil.rmtree(out)
    print(f"{len(jobs)} commands: {len(jobs) - bad - held} on Blood alone, {held} refused until they match KiCad, {bad} not")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
