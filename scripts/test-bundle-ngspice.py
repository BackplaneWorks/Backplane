"""Smoke-test a staged or unpacked runtime with no installed solver on PATH."""
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

DECK = """XSPICE voltage divider
V1 src 0 10
R1 src mid 1k
R2 mid 0 1k
A1 mid out buffer
.model buffer gain(gain=2)
.dc V1 0 10 5
.print dc v(mid) v(out)
.end
"""


def smoke(root):
    exe = root / "bin" / ("ngspice_con.exe" if os.name == "nt" else "ngspice")
    models = sorted((root / "lib/ngspice").glob("*.cm"))
    if len(models) != 7:
        raise RuntimeError(f"Missing XSPICE models in {root}")
    with tempfile.TemporaryDirectory(prefix="solver test ") as tmp:
        env = {k: v for k, v in os.environ.items() if k.upper() in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP")}
        env.update(PATH="", HOME=tmp, USERPROFILE=tmp)
        deck = Path(tmp, "divider.cir")
        deck.write_text(DECK)
        for model in models:
            env["BP_CM_" + model.stem] = model.as_posix()
        commands = "".join(f"codemodel $BP_CM_{m.stem}\n" for m in models)
        for args, startup, data in [
            (["-b", deck.name], root / "share/backplane/spice", ""),
            (["-p"], Path(tmp), commands + "source divider.cir\nrun\nprint v(mid) v(out)\nquit\n"),
        ]:
            proc = subprocess.run([exe, *args], input=data, cwd=tmp, timeout=30,
                                  env=dict(env, SPICE_SCRIPTS=str(startup)), text=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            rows = [line.split() for line in proc.stdout.splitlines() if re.match(r"^2\s", line)]
            if (proc.returncode or not rows or list(map(float, rows[-1][1:])) != [10, 5, 10]
                    or re.search("error|failed|could not load", proc.stdout, re.I)):
                raise RuntimeError(f"{exe} {args} failed:\n{proc.stdout}")
            print(f"{exe} {args[0]} passed with empty PATH")


if __name__ == "__main__":
    smoke(Path(sys.argv[1]).resolve())
