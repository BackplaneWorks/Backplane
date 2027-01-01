"""Optional KiCad 10 IPC API (`kicad-python` / `kipy`) bridge when KiCad GUI is running."""
from __future__ import annotations

from typing import Any

from .shape import strip_empty


def ipc_status() -> dict[str, Any]:
    """Check if `kipy` is installed and a running KiCad 10 IPC socket responds."""
    try:
        import kipy  # type: ignore
    except ImportError:
        return {"available": False, "kipy_installed": False, "reason": "kicad-python not installed"}
    try:
        kicad = kipy.KiCad(timeout_ms=1000)
        ver = str(kicad.get_version())
        docs = []
        try:
            for d in kicad.get_open_documents(kipy.proto.common.types.DocumentType.DOCTYPE_PCB):
                docs.append(getattr(d, "board_filename", str(d)))
        except Exception:
            pass
        return strip_empty({
            "available": True,
            "kipy_installed": True,
            "kicad_version": ver,
            "open_boards": docs,
        })
    except Exception as exc:
        return {
            "available": False,
            "kipy_installed": True,
            "reason": f"KiCad IPC not reachable (is KiCad 10 running with IPC API enabled?): {str(exc)[:140]}",
        }


def ipc_pull_live() -> dict[str, Any]:
    """Read compact footprint & net summary from the active board open in live KiCad 10."""
    try:
        import kipy  # type: ignore
    except ImportError:
        return {"ok": False, "error": "kicad-python not installed"}
    try:
        kicad = kipy.KiCad(timeout_ms=2000)
        board = kipy.board.Board(kicad) if hasattr(kipy, "board") else kicad.get_board()
        fps = board.get_footprints()
        tracks = board.get_tracks()
        vias = board.get_vias()
        return {
            "ok": True,
            "board": getattr(board, "name", "active"),
            "footprints": len(fps),
            "tracks": len(tracks),
            "vias": len(vias),
        }
    except Exception as exc:
        return {"ok": False, "error": f"IPC pull failed: {exc}"}


def ipc_push_live(save: bool = False) -> dict[str, Any]:
    """Trigger a board save or check live sync status via KiCad 10 IPC."""
    try:
        import kipy  # type: ignore
    except ImportError:
        return {"ok": False, "error": "kicad-python not installed"}
    try:
        kicad = kipy.KiCad(timeout_ms=2000)
        board = kicad.get_board()
        if save:
            board.save()
        return {"ok": True, "board": getattr(board, "name", "active"), "saved": save}
    except Exception as exc:
        return {"ok": False, "error": f"IPC push failed: {exc}"}
