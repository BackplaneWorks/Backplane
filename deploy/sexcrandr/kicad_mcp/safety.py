"""Atomic writes, external-modification conflict guard, checkpoints/undo, and AST cache."""
from __future__ import annotations

import copy
import gzip
import hashlib
import json
import os
import secrets
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from . import board, sexpr


class ExternalModificationError(RuntimeError):
    """Raised when a KiCad file changed on disk since our last read/write."""


@dataclass
class FileStamp:
    mtime_ns: int
    size: int
    sha256: str


@dataclass
class CachedDoc:
    path: Path
    stamp: FileStamp
    ast: list[Any]
    loaded_at: float = field(default_factory=time.time)


def file_stamp(path: Path) -> FileStamp:
    st = path.stat()
    data = path.read_bytes()
    return FileStamp(st.st_mtime_ns, st.st_size, hashlib.sha256(data).hexdigest())


def atomic_write_bytes(path: Path, data: bytes) -> FileStamp:
    """Write bytes atomically via temp file + fsync + os.replace."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.{secrets.token_hex(4)}.tmp")
    try:
        with open(tmp, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    except Exception:
        try:
            tmp.unlink(missing_ok=True)
        except OSError:
            pass
        raise
    st = path.stat()
    return FileStamp(st.st_mtime_ns, st.st_size, hashlib.sha256(data).hexdigest())


def atomic_write_text(path: Path, text: str) -> FileStamp:
    return atomic_write_bytes(path, text.encode("utf-8"))


class CheckpointManager:
    """Per-mutation compressed checkpoints stored in `<project_dir>/.kicad-mcp/checkpoints`."""

    def __init__(self, project_dir: Path):
        self.project_dir = project_dir.resolve()
        self.root = self.project_dir / ".kicad-mcp" / "checkpoints"
        self.index_path = self.root / "index.json"

    def _load_index(self) -> list[dict[str, Any]]:
        if not self.index_path.is_file():
            return []
        try:
            return json.loads(self.index_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return []

    def _save_index(self, entries: list[dict[str, Any]]) -> None:
        self.root.mkdir(parents=True, exist_ok=True)
        atomic_write_text(self.index_path, json.dumps(entries, indent=2))

    def create(self, label: str, files: list[Path]) -> str:
        """Snapshot the given existing files prior to a mutation."""
        entries = self._load_index()
        seq = (entries[-1]["seq"] + 1) if entries else 1
        cp_id = f"cp_{seq:04d}"
        cp_dir = self.root / cp_id
        cp_dir.mkdir(parents=True, exist_ok=True)
        saved: list[dict[str, Any]] = []
        for p in files:
            rp = p.resolve()
            try:
                rel = str(rp.relative_to(self.project_dir))
            except ValueError:
                rel = str(rp)
            existed = rp.is_file()
            entry = {"rel": rel, "abs": str(rp), "existed": existed}
            if existed:
                raw = rp.read_bytes()
                blob_name = hashlib.sha1(rel.encode("utf-8")).hexdigest()[:12] + ".gz"
                (cp_dir / blob_name).write_bytes(gzip.compress(raw, compresslevel=6))
                entry["blob"] = blob_name
                entry["sha256"] = hashlib.sha256(raw).hexdigest()[:12]
                entry["size"] = len(raw)
            saved.append(entry)
        rec = {
            "id": cp_id,
            "seq": seq,
            "label": label,
            "ts": round(time.time(), 2),
            "files": saved,
        }
        entries.append(rec)
        # Keep up to 100 recent checkpoints to bound disk use
        if len(entries) > 100:
            old = entries.pop(0)
            old_dir = self.root / old["id"]
            if old_dir.is_dir():
                for child in old_dir.iterdir():
                    child.unlink(missing_ok=True)
                try:
                    old_dir.rmdir()
                except OSError:
                    pass
        self._save_index(entries)
        return cp_id

    def list_checkpoints(self, limit: int = 20) -> list[dict[str, Any]]:
        entries = self._load_index()
        out = []
        for e in reversed(entries[-limit:]):
            out.append({
                "id": e["id"],
                "label": e["label"],
                "ts": e["ts"],
                "files": [f["rel"] for f in e["files"]],
            })
        return out

    def restore(self, cp_id: str | None = None) -> dict[str, Any]:
        """Restore the latest checkpoint (if cp_id is None) or a specific checkpoint."""
        entries = self._load_index()
        if not entries:
            raise ValueError("No checkpoints available to restore")
        target = None
        if cp_id is None:
            target = entries[-1]
        else:
            for e in entries:
                if e["id"] == cp_id:
                    target = e
                    break
        if target is None:
            raise ValueError(f"Unknown checkpoint id: {cp_id}")
        cp_dir = self.root / target["id"]
        restored: list[str] = []
        for f in target["files"]:
            dst = Path(f["abs"])
            if f["existed"]:
                raw = gzip.decompress((cp_dir / f["blob"]).read_bytes())
                atomic_write_bytes(dst, raw)
                restored.append(f["rel"])
            else:
                if dst.exists():
                    dst.unlink()
                    restored.append(f"{f['rel']} (removed)")
        return {"restored_id": target["id"], "label": target["label"], "files": restored}


class ProjectCache:
    """In-memory cached S-expression store with external-modification conflict checks."""

    def __init__(self) -> None:
        self._docs: dict[Path, CachedDoc] = {}
        self.active_project: Path | None = None

    def set_project(self, project_path: Path) -> Path:
        p = project_path.resolve()
        if p.is_file() and p.suffix == ".kicad_pro":
            self.active_project = p
            return p
        if p.is_dir():
            pros = sorted(p.glob("*.kicad_pro"))
            if pros:
                self.active_project = pros[0].resolve()
                return self.active_project
            # Allow pointing to a directory before project_create
            self.active_project = p
            return p
        raise FileNotFoundError(f"Project path not found: {project_path}")

    def project_dir(self, path: str | Path | None = None) -> Path:
        if path:
            p = Path(path).resolve()
            return p if p.is_dir() else p.parent
        if self.active_project is None:
            raise ValueError("No active KiCad project. Pass `project` or call `project_open` / `project_create`.")
        return self.active_project if self.active_project.is_dir() else self.active_project.parent

    def resolve_file(self, suffix: str, explicit_path: str | None = None, project: str | None = None) -> Path:
        if explicit_path:
            p = Path(explicit_path)
            if not p.is_absolute() and (project or self.active_project):
                p = self.project_dir(project) / p
            return p.resolve()
        pdir = self.project_dir(project)
        if self.active_project and self.active_project.is_file() and self.active_project.parent == pdir:
            cand = self.active_project.with_suffix(suffix)
            if cand.is_file():
                return cand
        matches = sorted(pdir.glob(f"*{suffix}"))
        if matches:
            return matches[0].resolve()
        raise FileNotFoundError(f"No *{suffix} file found in {pdir}")

    def load(self, path: Path, allow_reload: bool = False) -> CachedDoc:
        rp = path.resolve()
        if not rp.is_file():
            raise FileNotFoundError(f"File not found: {rp}")
        cur_st = rp.stat()
        cached = self._docs.get(rp)
        if cached is not None:
            if cached.stamp.mtime_ns == cur_st.st_mtime_ns and cached.stamp.size == cur_st.st_size:
                return cached
            cur_stamp = file_stamp(rp)
            if cur_stamp.sha256 == cached.stamp.sha256:
                cached.stamp = cur_stamp
                return cached
            if not allow_reload:
                raise ExternalModificationError(
                    f"File changed on disk underneath TronEDA: {rp.name}. "
                    "Call kicad_call(tool='project_reload') to discard cache and reload from disk."
                )
        raw = rp.read_text(encoding="utf-8")
        stamp = FileStamp(cur_st.st_mtime_ns, cur_st.st_size, hashlib.sha256(raw.encode("utf-8")).hexdigest())
        ast = sexpr.parse(raw)
        if ast[0] == "kicad_pcb":
            board.named_board(ast)
        doc = CachedDoc(path=rp, stamp=stamp, ast=ast)
        self._docs[rp] = doc
        return doc

    def check_conflict(self, path: Path) -> None:
        """Refuse writing if a previously cached file was modified externally."""
        rp = path.resolve()
        cached = self._docs.get(rp)
        if cached is None or not rp.is_file():
            return
        cur_st = rp.stat()
        if cur_st.st_mtime_ns == cached.stamp.mtime_ns and cur_st.st_size == cached.stamp.size:
            return
        cur_stamp = file_stamp(rp)
        if cur_stamp.sha256 != cached.stamp.sha256:
            raise ExternalModificationError(
                f"Refusing edit: {rp.name} was modified externally on disk (expected sha {cached.stamp.sha256[:10]}, "
                f"found {cur_stamp.sha256[:10]}). Call kicad_call(tool='project_reload') first."
            )

    def save(self, path: Path, ast: list[Any], checkpoint_label: str | None = None, project_dir: Path | None = None) -> tuple[FileStamp, str | None]:
        """Conflict-checked, checkpointed, atomic write of an AST back to disk."""
        rp = path.resolve()
        self.check_conflict(rp)
        cp_id = None
        if checkpoint_label:
            pdir = project_dir or (self.project_dir() if self.active_project else rp.parent)
            cp_id = CheckpointManager(pdir).create(checkpoint_label, [rp])
        stored = board.wire_board(ast) if ast[0] == "kicad_pcb" else ast
        text = sexpr.dump(stored) + "\n"
        stamp = atomic_write_text(rp, text)
        # Preserve newly allocated IDs across further edits in this session.
        if stored is not ast:
            ast = board.named_board(stored)
        self._docs[rp] = CachedDoc(path=rp, stamp=stamp, ast=ast)
        return stamp, cp_id

    def invalidate(self, path: Path | None = None) -> int:
        if path is None:
            n = len(self._docs)
            self._docs.clear()
            return n
        rp = path.resolve()
        return 1 if self._docs.pop(rp, None) is not None else 0

    def clone_ast(self, path: Path) -> list[Any]:
        return copy.deepcopy(self.load(path).ast)

    def status(self) -> dict[str, Any]:
        return {
            "active_project": str(self.active_project) if self.active_project else None,
            "cached_files": [
                {"file": p.name, "sha": d.stamp.sha256[:10], "size": d.stamp.size}
                for p, d in sorted(self._docs.items())
            ],
        }
