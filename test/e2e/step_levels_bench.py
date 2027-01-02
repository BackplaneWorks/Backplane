# /// script
# requires-python = ">=3.10"
# dependencies = ["websocket-client==1.9.2", "cbor2==6.4.0"]
# ///
"""What a viewer shows of a STEP and when: the first picture, each level, the model, with the bytes sent for them. See docs/mech-bench.md."""
import argparse
import json
import os
from pathlib import Path
import shutil
import statistics
import tempfile
import time

import cbor2

from mech_bench import hub, now


def watch(ws, file, levels):
    """One opening: a row for the first thing drawn, the rough picture and the model, each [ms, triangles, bytes so far]."""
    key = f"2|{file.parent.parent}|{file}"
    params = dict(thread="t1", path=str(file), kind="3d", fresh=True, pack=True, places=True)
    if levels:
        params["levels"] = levels
    start = now()
    ws.send(json.dumps({"id": 1, "m": "viewer.watch", "p": params}))
    rows, size, parts = {}, 0, 0
    while "model" not in rows:
        ws.settimeout(240)
        raw = ws.recv()
        ms = (now() - start) * 1000
        msg = json.loads(raw) if isinstance(raw, str) else cbor2.loads(raw)
        if msg.get("t") == "reply" and not msg.get("ok"):
            raise RuntimeError(msg.get("error"))
        if msg.get(31, msg.get("key")) != key or "stage" in msg:
            continue
        if "none" in msg:
            rows["failed"] = msg["none"]
            break
        if "mesh" not in msg:
            continue
        size += len(raw)
        name = "part" if "part" in msg else "rough" if msg.get("level") == 0 else "model"
        # a copied part's triangles count where they stand
        n = msg["n"] * (len(msg["at"]) // 48 if name == "part" else 1)
        if "same" in msg:
            n = None
        rows.setdefault("first", [round(ms), n, size])
        if name == "part":
            parts += 1
        else:
            rows[name] = [round(ms), n, size]
    rows["parts"] = parts
    ws.send(json.dumps({"id": 2, "m": "viewer.watch", "p": dict(thread="t1", path="", kind="")}))
    while True:
        raw = ws.recv()
        msg = json.loads(raw) if isinstance(raw, str) else cbor2.loads(raw)
        if msg.get("t") == "reply" and msg.get("id") == 2:
            return rows


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("hub", type=lambda s: Path(s).resolve(strict=True))
    p.add_argument("mesher", type=lambda s: Path(s).resolve(strict=True))
    p.add_argument("steps", type=Path, nargs="+")
    p.add_argument("--runs", type=int, default=3)
    p.add_argument("--mbps", type=float, default=0)
    p.add_argument("--levels", type=int, default=0, help="the most triangles of the rough picture (0: a client that takes no levels)")
    args = p.parse_args()
    args.solidcraft = Path("/bin/false")
    out = {}
    for _ in range(args.runs):
        with tempfile.TemporaryDirectory(dir=os.environ["BP_TMP"]) as tmp:
            with hub(args, Path(tmp)) as (project, ws, _url):
                for k, step in enumerate(args.steps):
                    file = project / "mech" / f"case{k}.step"
                    shutil.copyfile(step, file)
                    time.sleep(.2)
                    for phase in ("cold", "warm"):
                        out.setdefault(f"{k}.{phase}", []).append(watch(ws, file, args.levels))
    for name, runs in out.items():
        row = {}
        for what in ("first", "rough", "model"):
            got = [r[what] for r in runs if what in r]
            if got:
                row[what] = [statistics.median(g[0] for g in got), got[0][1], got[0][2]]
        if "failed" in runs[0]:
            row["failed"] = runs[0]["failed"]
        print(json.dumps({"case": name, **row, "parts": runs[0]["parts"]}))


if __name__ == "__main__":
    main()
