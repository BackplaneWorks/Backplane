#!/usr/bin/env python3
"""Run with BP_TMP, HUB_BIN, BACKPLANE_KICAD_BLOOD and paths to legacy ecc83-pp.kicad_pro demos.

Also accepts 7.0.11_via.kicad_pcb with a sibling project or the KiCad 7 demo in the same invocation.
Uses the stand-in agent over MCP. Only disposable copies are ever registered with the hub.
"""
from collections import Counter
import json
from hashlib import sha256
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "kicad_embed"))
from blood_edit_e2e import Hub, remove_scratch


def digest(doc):
    return sha256(doc.read_bytes()).hexdigest()


def version(doc):
    return re.search(rb'\(version\s+(\d+)\)', doc.read_bytes()[:512])[1].decode()


def check(hub, doc, operation):
    result = hub.edit(0, doc, operation, show=False)
    if "error" in result or "DEFERRED" in str(result):
        raise RuntimeError(str(result)[:800])
    return result


def inventory(hub, doc, kind):
    rows = check(hub, doc, {"find": {"kind": kind, "limit": 500}})["results"][0]["rows"]
    return Counter((item["ref"], item["value"]) for item in rows)


def probe(source, demo7):
    dnp = source.name == "7.0.11_via.kicad_pcb"
    if dnp:
        if version(source) != "20221018" or b"(attr smd dnp)" not in source.read_bytes():
            raise ValueError("Expected the unmodified KiCad 7 DNP fixture")
        pro = source.with_suffix(".kicad_pro")
        if not pro.is_file():
            if demo7 is None:
                raise ValueError("Include the KiCad 7 ECC83 project for the standalone DNP board")
            pro = demo7
        originals = [pro, source]
    elif source.name == "ecc83-pp.kicad_pro":
        originals = [source.with_suffix(".kicad_" + ext) for ext in ("pro", "pcb", "sch")]
    else:
        raise ValueError("Expected the single-sheet ecc83-pp demo or the DNP fixture")
    before = list(map(digest, originals))
    scratch = Path(tempfile.mkdtemp(prefix="legacy-", dir=os.environ["BP_TMP"]))
    try:
        project = scratch / "legacy demo"
        project.mkdir()
        # IPC requires a matching project even for the standalone DNP fixture.
        shutil.copyfile(originals[0], project / source.with_suffix(".kicad_pro").name)
        for doc in originals[1:]:
            shutil.copyfile(doc, project / doc.name)
        targets = [(project / doc.name, kind, count)
                   for doc, kind, count in zip(originals[1:],
                                               ("footprint", "symbol"), (1 if dnp else 15, 26))]
        # Match the metadata fixture used by the desktop editor tests.
        companion = Path(str(targets[0][0]) + ".backplane.json")
        metadata = {"format": "backplane-kicad-metadata", "version": 1, "items": {
            "00000000-0000-0000-0000-000054a581e5": {
                "custom_properties": {"backplane_note": "preserve-across-gui-save-and-plot"}
            }
        }}
        companion.write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        companion_hash = digest(companion)
        expected = {}
        for phase in ("edit", "reopen"):
            work = scratch / phase
            work.mkdir()
            hub = Hub(work, [project], BACKPLANE_NO_SCOPE="1")
            try:
                for doc, kind, count in targets:
                    items = inventory(hub, doc, kind)
                    if sum(items.values()) != count:
                        raise ValueError(f"Incomplete {kind} inventory: {items}")
                    if phase == "edit":
                        [(ref, old)] = [pair for pair in items if pair[0] == "R1"]
                        if old == "127k" or items[ref, old] != 1:
                            raise ValueError("Expected one unmodified R1")
                        reply = check(hub, doc, {"set": ref, "value": "127k"})
                        if dnp:
                            warning = reply.get("save_warning") or ""
                            if not reply.get("saved") or "R1" not in warning or "do not place" not in warning.lower():
                                raise ValueError(f"Missing DNP save warning: {reply!r}")
                            print("save_warning", warning, flush=True)
                        del items[ref, old]
                        items[ref, "127k"] = 1
                        expected[doc] = items
                    elif items != expected[doc]:
                        raise ValueError((kind, items - expected[doc], expected[doc] - items))
                    if version(doc) != version(source.parent / doc.name):
                        raise ValueError(f"{kind} changed file format")
                    print(phase, kind, version(doc), sum(items.values()), flush=True)
            finally:
                hub.stop()
            if not companion.is_file() or digest(companion) != companion_hash:
                raise ValueError(f"Board companion missing or changed after {phase}: {companion.name}")
            print(phase, "companion unchanged", companion_hash, flush=True)
    finally:
        remove_scratch(scratch)
        if list(map(digest, originals)) != before:
            raise RuntimeError("Source changed during test")
    print("PASS", source, flush=True)


if __name__ == "__main__":
    if not sys.argv[1:] or not all(os.environ.get(k) for k in ("BP_TMP", "HUB_BIN", "BACKPLANE_KICAD_BLOOD")):
        sys.exit(__doc__)
    runtime = Path(os.environ["BACKPLANE_KICAD_BLOOD"]).resolve(strict=True)
    manifest = json.loads((runtime / "manifest.json").read_bytes())
    if manifest["version"] != "10.99.0-bp.18.8":
        sys.exit(f"Unexpected eCAD package {manifest['version']}")
    os.environ["BACKPLANE_KICAD_BLOOD"] = str(runtime)
    print("eCAD", manifest["version"], "hub SHA256", digest(Path(os.environ["HUB_BIN"])), flush=True)
    sources = [Path(arg).resolve(strict=True) for arg in sys.argv[1:]]
    demo7 = next((p for p in sources if p.name == "ecc83-pp.kicad_pro"
                  and version(p.with_suffix(".kicad_pcb")) == "20221018"), None)
    for source in sources:
        probe(source, demo7)
