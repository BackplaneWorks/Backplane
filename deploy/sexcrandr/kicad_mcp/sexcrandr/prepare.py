"""Content-addressed scene preparation pipeline for sexcrandr."""

from __future__ import annotations

from concurrent.futures import Future, ThreadPoolExecutor
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

from .. import pcb as pcb_mod
from .. import safety, sexpr
from .integration import (
    extract_components_metadata,
    extract_layers_metadata,
    find_kicad_cli,
)

SCHEMA_VERSION = 4
_KICAD_WRL_CRASH_CACHE: dict[str, bool] = {}


def _kicad_cli_has_wrl_crash(kicad_cli: str) -> bool:
    """KiCad 10.99 / 11.0 (OCCT 7.9.3) segfaults on VRML models in `pcb export glb`."""
    cached = _KICAD_WRL_CRASH_CACHE.get(kicad_cli)
    if cached is not None:
        return cached
    crashes = False
    try:
        proc = subprocess.run(
            [kicad_cli, "--version"],
            check=False,
            capture_output=True,
            text=True,
            timeout=10,
        )
        ver = (proc.stdout or proc.stderr or "").strip()
        m = re.search(r"(\d+)\.(\d+)", ver)
        if m:
            major, minor = int(m.group(1)), int(m.group(2))
            crashes = major > 10 or (major == 10 and minor >= 99)
    except (OSError, subprocess.SubprocessError, ValueError):
        crashes = False
    _KICAD_WRL_CRASH_CACHE[kicad_cli] = crashes
    return crashes


def model_paths(pcb_path: Path, data: bytes) -> set[Path]:
    """Track explicit model references and KiCad's STEP substitutes for WRL."""
    # KiCad also reads the board's project settings during export.
    paths = {pcb_path.with_suffix(".kicad_pro")}
    for raw in re.findall(rb'\(model\s+"([^"]+)"', data):
        # Embedded models are part of the PCB digest. Their URIs are not
        # filesystem dependencies and Windows rejects the colon in stat().
        if raw.startswith(b"kicad-embed://"):
            continue
        name = raw.decode().replace("${KIPRJMOD}", str(pcb_path.parent))
        name = os.path.expandvars(name)
        if "$" in name:
            continue
        path = pcb_path.parent / Path(name).expanduser()
        if path.suffix.lower() not in {
            ".wrl",
            ".step",
            ".stp",
            ".iges",
            ".igs",
            ".glb",
            ".gltf",
            ".stpz",
        }:
            continue
        paths.add(path)
        if path.suffix.lower() == ".wrl":
            paths.update(
                path.with_suffix(ext) for ext in (".step", ".stp", ".STEP", ".STP")
            )
    return paths


def _compute_digest(
    pcb_path: Path,
    style_override: dict[str, Any],
    max_dim_px: int,
    include_dnp: bool,
    fallback_models: bool = True,
    assembly_realism: bool = True,
) -> str:
    h = hashlib.sha256()
    h.update(
        f"schema:{SCHEMA_VERSION}|materials:6|dim:{max_dim_px}|dnp:{include_dnp}|fallback:{fallback_models}|assembly:{assembly_realism}".encode()
    )
    h.update(json.dumps(style_override, sort_keys=True).encode())
    h.update(source_fingerprint(pcb_path)[0])
    return h.hexdigest()[:16]


def source_fingerprint(pcb_path: Path) -> tuple[bytes, set[Path]]:
    """Hash the same inputs for cache validation and live updates."""
    data = pcb_path.read_bytes()
    h = hashlib.sha256(data)
    # Identical board copies may share a cache directory but have different
    # source paths. The path in the manifest must always identify this board.
    h.update(os.fsencode(pcb_path))
    models = model_paths(pcb_path, data)
    for path in sorted(models):
        if path.is_file():
            with path.open("rb") as source:
                h.update(os.fsencode(path))
                h.update(hashlib.file_digest(source, "sha256").digest())
    return h.digest(), models | {pcb_path}


def _assembly_metadata(footprints, components):
    """Attach pad geometry only for the GLB pass, keeping the public manifest compact."""
    from .fallback_models import _pads

    result = []
    for fp, part in zip(footprints[1:], components, strict=True):
        item = part.copy()
        pads = sexpr.find(fp, "pad")
        if part["mount"] == "smd":
            if len(pads) == 2 and all(
                p[2:4] in (["smd", "rect"], ["smd", "roundrect"]) for p in pads
            ):
                item["lands"] = tuple(_pads(fp, part["rot_deg"], part["layer"]))
                item["corner_ratios"] = tuple(
                    float(sexpr.scalar(p, "roundrect_rratio", 0)) for p in pads
                )
            item["pad_count"] = len(pads)
            diode = part["ref"].upper().startswith("D")
            names = ("K", "1", "A1") if diode else ("1", "A1", "A")
            by_name = {str(p[1]).upper(): p for p in pads if len(p) > 1}
            for name in names:
                if name in by_name:
                    item["pin1_mm"] = pcb_mod._pad_world_pos(fp, by_name[name])
                    break
        result.append(item)
    return result


def prepare_scene(
    cache: safety.ProjectCache,
    pcb: str | None = None,
    project: str | None = None,
    soldermask: str | None = None,
    silkscreen: str | None = None,
    finish: str | None = None,
    max_dim_px: int = 4096,
    include_dnp: bool = False,
    force: bool = False,
    material_overrides: dict[str, str | dict[str, str]] | None = None,
    fallback_models: bool = True,
    assembly_realism: bool = True,
) -> dict[str, Any]:
    """Prepare cached GLB + PBR textures + procedural solder fillets + scene.json.

    Set assembly_realism=False to keep nominal placement and uniform MLCC pigment.
    """
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    pdir = cache.project_dir(project) if project else pcb_path.parent

    style_override: dict[str, Any] = {
        "soldermask": soldermask,
        "silkscreen": silkscreen,
        "finish": finish,
    }
    if material_overrides:
        style_override["material_overrides"] = material_overrides
    digest = _compute_digest(
        pcb_path,
        style_override,
        max_dim_px,
        include_dnp,
        fallback_models,
        assembly_realism,
    )
    scene_dir = pdir / ".kicad-mcp" / "sexcrandr" / digest
    manifest_path = scene_dir / "scene.json"
    if not manifest_path.resolve().is_relative_to(pdir.resolve()):
        raise ValueError("Scene cache is outside the board folder")

    def _emit_stage(step: int, total: int, message: str) -> None:
        print(f"SEXCRANDR_STAGE:{step}/{total}:{message}", file=sys.stderr, flush=True)

    if manifest_path.exists() and not force:
        try:
            manifest = json.loads(manifest_path.read_text())
            assets = manifest["assets"]
            required = {"board_glb", "components_glb", "solder_glb"} | {
                f"{side}_{layer}" for side in ("top", "bot")
                for layer in ("basecolor", "normal", "surface", "layers")
            }
            valid = (
                manifest["schema_version"] == SCHEMA_VERSION
                and manifest["digest"] == digest
                and manifest["pcb_file"] == str(pcb_path)
                and required.issubset(assets)
                and all(Path(name).name == name and (scene_dir / name).is_file()
                        and (scene_dir / name).stat().st_size for name in assets.values())
            )
        except (KeyError, TypeError, ValueError, OSError, AttributeError):
            valid = False
        if valid:
            _emit_stage(4, 5, "Loaded cached PCB scene...")
            manifest["cached"] = True
            manifest["scene_dir"] = str(scene_dir)
            manifest["scene_json"] = str(manifest_path)
            return manifest

    # Serving an existing scene and starting the MCP server need no NumPy.
    try:
        from . import fallback_models as fallback_mod
        from . import glb as glb_mod
        from . import solder as solder_mod
        from . import textures as tex_mod
        from . import wrl as wrl_mod
    except ModuleNotFoundError as exc:
        if exc.name != "numpy":
            raise
        raise RuntimeError(
            "Scene preparation requires the 'render' extra. Install troneda[render]."
        ) from exc

    _emit_stage(1, 5, "Exporting PCB outline & 3D board geometry...")

    scene_dir.parent.mkdir(parents=True, exist_ok=True)
    kicad_cli = find_kicad_cli()
    with tempfile.TemporaryDirectory(
        prefix=f".tmp_{digest}_", dir=scene_dir.parent
    ) as staging, ThreadPoolExecutor(max_workers=4) as workers:
        tmp_dir = Path(staging)
        # 1. Export board-only GLB and components-only GLB separately
        raw_board_glb = tmp_dir / "_board_raw.glb"
        raw_comp_glb = tmp_dir / "_components_raw.glb"
        board_glb = tmp_dir / "board.glb"
        comp_glb = tmp_dir / "components.glb"
        solder_glb = tmp_dir / "solder.glb"

        def _is_valid_glb(path: Path) -> bool:
            if not path.is_file() or path.stat().st_size < 12:
                return False
            with path.open("rb") as fh:
                return fh.read(4) == b"glTF"

        def _run_glb_export(cmd: list[str], out_glb: Path) -> None:
            proc = subprocess.run(cmd, check=False, capture_output=True, timeout=300)
            rc = getattr(proc, "returncode", 0) if proc is not None else 0
            if rc != 0 and not _is_valid_glb(out_glb):
                raise subprocess.CalledProcessError(
                    rc,
                    cmd,
                    output=getattr(proc, "stdout", None),
                    stderr=getattr(proc, "stderr", None),
                )

        def _write_empty_glb(out_glb: Path) -> None:
            glb_mod.write_glb(
                out_glb,
                {
                    "asset": {"version": "2.0"},
                    "scene": 0,
                    "scenes": [{"nodes": []}],
                    "nodes": [],
                    "meshes": [],
                    "materials": [],
                },
                b"",
            )

        def _comp_cmd_for(src_pcb: Path) -> list[str]:
            cmd = [
                kicad_cli,
                "pcb",
                "export",
                "glb",
                "--subst-models",
                "--no-board-body",
                "--force",
            ]
            if not include_dnp:
                cmd.append("--no-dnp")
            cmd += ["-o", str(raw_comp_glb), str(src_pcb)]
            return cmd

        def _export_components_wrl_safe() -> None:
            stripped_pcb = tmp_dir / "_no_wrl.kicad_pcb"
            wrl_mod.strip_wrl_models_for_export(pcb_path, stripped_pcb)
            proc = subprocess.run(
                _comp_cmd_for(stripped_pcb), check=False, capture_output=True, timeout=300
            )
            if not _is_valid_glb(raw_comp_glb):
                rc = getattr(proc, "returncode", 0) if proc is not None else 0
                # If all models were .wrl and stripped, KiCad exits with no assembly to write.
                if rc < 0:
                    raise subprocess.CalledProcessError(
                        rc,
                        _comp_cmd_for(stripped_pcb),
                        output=getattr(proc, "stdout", None),
                        stderr=getattr(proc, "stderr", None),
                    )
                _write_empty_glb(raw_comp_glb)
        board = Future()
        names_wrl = b".wrl" in pcb_path.read_bytes().lower()

        def export_components() -> bool:
            has_wrl = names_wrl and wrl_mod.has_unresolved_wrl_models(board.result(), pcb_path)
            if not (has_wrl and _kicad_cli_has_wrl_crash(kicad_cli)):
                try:
                    _run_glb_export(_comp_cmd_for(pcb_path), raw_comp_glb)
                    return False
                except subprocess.CalledProcessError:
                    if not has_wrl:
                        raise
            _export_components_wrl_safe()
            return True

        # Separate output files. Join workers before staging can be removed.
        # The exports read the board file themselves, so they run while it is parsed here.
        plot = workers.submit(tex_mod.plot_layers, pcb_path, tmp_dir, kicad_cli)
        assembly = workers.submit(export_components)
        body = workers.submit(
            _run_glb_export,
            [
                kicad_cli,
                "pcb",
                "export",
                "glb",
                "--board-only",
                "--force",
                "-o",
                str(raw_board_glb),
                str(pcb_path),
            ],
            raw_board_glb,
        )
        try:
            ast = cache.load(pcb_path).ast
        except BaseException as exc:
            board.set_exception(exc)
            raise
        board.set_result(ast)
        bbox_mm = pcb_mod.board_bbox(ast)
        if not bbox_mm:
            raise ValueError(f"Board {pcb_path} has no Edge.Cuts outline")
        detected_style = tex_mod.detect_board_style(ast)
        style = {
            "soldermask": soldermask or detected_style["soldermask"],
            "silkscreen": silkscreen or detected_style["silkscreen"],
            "finish": finish or detected_style["finish"],
        }
        raster = workers.submit(
            tex_mod.raster_layers, pcb_path, tmp_dir, bbox_mm, kicad_cli, max_dim_px, plot
        )
        body.result()

        # 2. Split board first so exact board surface Y (y_bot_mm / y_top_mm) is known
        #    for both direct WRL loading and procedural fallbacks.
        stackup = sexpr.first(sexpr.first(ast, "setup") or [], "stackup")
        board_meta = glb_mod.split_board_glb(raw_board_glb, board_glb, bbox_mm, stackup)

        _emit_stage(2, 5, "Exporting 3D components & procedural fallbacks...")

        if assembly.result():
            wrl_mod.append_wrl_models_to_glb(
                raw_comp_glb,
                ast,
                pcb_path,
                board_meta["y_bot_mm"],
                board_meta["y_top_mm"],
                include_dnp=include_dnp,
            )

        # The metadata extractor expects a legacy (at ...). Adapt nested KiCad
        # transforms without mutating the cached AST or the board on disk.
        footprints = ["kicad_pcb"]
        for fp in sexpr.find(ast, "footprint"):
            if not sexpr.first(fp, "at") and (at := fallback_mod.footprint_at(fp)):
                fp = [*fp, at]
            footprints.append(fp)
        components = extract_components_metadata(footprints)
        fallback_meta = fallback_mod.augment_raw_components_glb(
            raw_comp_glb,
            ast,
            board_meta["y_bot_mm"],
            board_meta["y_top_mm"],
            include_dnp=include_dnp,
            enabled=fallback_models,
        )
        solder = workers.submit(
            solder_mod.generate_solder_glb,
            pcb_ast=ast,
            out_glb=solder_glb,
            y_bot_mm=board_meta["y_bot_mm"],
            y_top_mm=board_meta["y_top_mm"],
            include_dnp=include_dnp,
            populated_refs=set(fallback_meta["populated_refs"]),
        )

        upgraded_mats = glb_mod.upgrade_components_glb(
            raw_comp_glb,
            comp_glb,
            components=_assembly_metadata(footprints, components),
            assembly_realism=assembly_realism,
            material_overrides=fallback_mod.finish_overrides(
                fallback_meta, components, material_overrides
            ),
        )
        raw_board_glb.unlink(missing_ok=True)
        raw_comp_glb.unlink(missing_ok=True)

        # 3. Synthesize high-DPI PBR textures (basecolor, surface, normal) for both faces
        _emit_stage(3, 5, "Synthesizing PBR soldermask, copper & silkscreen maps...")
        tex_meta = tex_mod.synthesize_board_textures(
            pcb_path=pcb_path,
            pcb_ast=ast,
            out_dir=tmp_dir,
            bbox_mm=bbox_mm,
            kicad_cli=kicad_cli,
            style=style,
            max_dim_px=max_dim_px,
            components=glb_mod.component_triangles(comp_glb),
            raster=raster.result(),
            board_y_mm=(board_meta["y_bot_mm"], board_meta["y_top_mm"]),
        )

        # 4. Generate Blender-free procedural reflowed solder fillets
        _emit_stage(4, 5, "Generating reflowed solder fillets...")
        solder_meta = solder.result()

        x0, y0, x1, y1 = bbox_mm
        layers = extract_layers_metadata(ast)
        manifest = {
            "schema_version": SCHEMA_VERSION,
            "digest": digest,
            "pcb_file": str(pcb_path),
            "board_bbox_mm": bbox_mm,
            "board_size_mm": [round(x1 - x0, 3), round(y1 - y0, 3)],
            "board_center_mm": [round((x0 + x1) * 0.5, 4), round((y0 + y1) * 0.5, 4)],
            "board_y_mm": [board_meta["y_bot_mm"], board_meta["y_top_mm"]],
            "thickness_mm": board_meta["thickness_mm"],
            "components": components,
            "layers": layers,
            "layer_count": len(layers),
            "prepare_options": {
                **style_override,
                "max_dim_px": max_dim_px,
                "include_dnp": include_dnp,
                "fallback_models": fallback_models,
                "assembly_realism": assembly_realism,
            },
            "style": style,
            "include_dnp": include_dnp,
            "assets": {
                "board_glb": "board.glb",
                "components_glb": "components.glb",
                "solder_glb": "solder.glb",
                **tex_meta["files"],
            },
            "textures": {
                "width_px": tex_meta["width_px"],
                "height_px": tex_meta["height_px"],
                "mm_per_px": tex_meta["mm_per_px"],
            },
            "solder": solder_meta,
            "fallback_models": fallback_meta,
            "component_materials_upgraded": upgraded_mats,
        }
        (tmp_dir / "scene.json").write_text(json.dumps(manifest, indent=2))

        if digest != _compute_digest(
            pcb_path,
            style_override,
            max_dim_px,
            include_dnp,
            fallback_models,
            assembly_realism,
        ):
            raise RuntimeError("Board or models changed during scene export")
        # New content is published with one rename. On a forced refresh of
        # identical inputs, keep every URL readable and replace the manifest last.
        try:
            tmp_dir.rename(scene_dir)
        except OSError:
            if not scene_dir.is_dir():
                raise
            for asset in tmp_dir.iterdir():
                if asset.name != "scene.json":
                    asset.replace(scene_dir / asset.name)
            (tmp_dir / "scene.json").replace(manifest_path)

    manifest["cached"] = False
    manifest["scene_dir"] = str(scene_dir)
    manifest["scene_json"] = str(manifest_path)
    return manifest
