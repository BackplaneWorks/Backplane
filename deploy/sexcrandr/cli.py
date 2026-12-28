"""CLI entrypoint for Backplane's native sexcrandr host toolset."""
from __future__ import annotations

import argparse
import gc
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))


def main() -> int:
    parser = argparse.ArgumentParser(prog="sexcrandr-prep")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_prep = sub.add_parser("prepare")
    p_prep.add_argument("--pcb", required=True)
    p_prep.add_argument("--kicad-cli", default="")
    p_prep.add_argument("--force", action="store_true")

    p_wm = sub.add_parser("watermark")
    p_wm.add_argument("--png", required=True)
    p_wm.add_argument("--scene", required=True)
    p_wm.add_argument("--board", required=True)
    p_wm.add_argument("--renderer", required=True)
    p_wm.add_argument("--shot", default="hero")

    args = parser.parse_args()
    if args.cmd == "prepare":
        # A parsed board is millions of lists that stay until this short run
        # ends. Collecting among them again and again only costs time.
        gc.disable()
        from kicad_mcp import safety
        from kicad_mcp.sexcrandr.prepare import model_paths, prepare_scene

        pcb = Path(args.pcb).resolve()
        if args.kicad_cli:
            os.environ["KICAD_CLI"] = args.kicad_cli
        cache = safety.ProjectCache()
        # Record inputs before digest computation. The hub checks them again
        # after publication, including model candidates which do not exist yet.
        def stamp(path):
            try:
                st = path.stat()
            except FileNotFoundError:
                return None
            return [st.st_size, st.st_mtime_ns]

        inputs = {str(pcb): stamp(pcb)}
        inputs.update({str(p): stamp(p) for p in model_paths(pcb, pcb.read_bytes())})
        res = prepare_scene(cache, pcb=str(pcb), force=args.force)
        scene_json = Path(res["scene_json"]).resolve()
        meta = res
        print(
            json.dumps(
                {
                    "inputs": inputs,
                    "schema": meta["schema_version"],
                    "assets": list(meta["assets"].values()),
                    "scene_dir": str(scene_json.parent),
                    "scene_json": str(scene_json),
                    "board_size_mm": meta.get("board_size_mm"),
                    "layer_count": meta.get("layer_count", 0),
                    "component_count": len(meta.get("components", [])),
                    # parts with no 3D model, drawn as simple shapes
                    "standins": (meta.get("fallback_models") or {}).get("generated_refs", []),
                }
            )
        )
        return 0

    if args.cmd == "watermark":
        from kicad_mcp.sexcrandr.watermark import apply_watermark

        apply_watermark(
            Path(args.png),
            board_name=args.board,
            renderer=args.renderer,
            shot=args.shot,
            scene_json=Path(args.scene),
        )
        print(json.dumps({"watermarked": args.png}))
        return 0

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
