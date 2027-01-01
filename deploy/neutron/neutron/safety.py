"""Files: containment in the project root, atomic writes, checkpoints, transactions and the parsed-document cache."""
from __future__ import annotations

import gzip
import hashlib
import json
import os
import re
import secrets
import shutil
import stat
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Iterable

from . import board, sexpr
from .errors import NeutronError, unknown

DATA_DIR = ".neutron"
DESIGN_SUFFIXES = (".kicad_pro", ".kicad_sch", ".kicad_pcb", ".kicad_dru", ".kicad_sym", ".kicad_mod")
DESIGN_NAMES = ("sym-lib-table", "fp-lib-table", "datasheet-verification.json")
SKIP_DIRS = frozenset(("node_modules", "target", "__pycache__", "venv", "site-packages"))
MAX_DESIGN_FILES = 4000
MAX_CHECKPOINTS = 100


class ExternalModificationError(NeutronError):
    """A file changed on disk after the copy being saved was read."""


# ------------------------------------------------------------------ Containment

def is_link(p: Path) -> bool:
    """A symlink, a Windows junction or any other reparse point."""
    try:
        st = os.lstat(p)
    except OSError:
        return False
    return stat.S_ISLNK(st.st_mode) or bool(getattr(st, "st_file_attributes", 0) & 0x400)


def contain(root: Path | None, path: str | os.PathLike[str], base: Path | None = None) -> Path:
    """`path` as a real path inside `root`. `..`, links and anything outside the root are refused.

    A relative path is taken from `base` (default: the root). With no root (Neutron used as a plain
    library) the path is only made absolute.
    """
    raw = os.fspath(path)
    if not raw or "\0" in raw:
        raise NeutronError("Empty or invalid path")
    if ".." in re.split(r"[\\/]+", raw):
        raise NeutronError(f"Path {raw!r} contains '..'. Use a path inside the project folder.")
    p = Path(raw)
    if root is None:
        return (p if p.is_absolute() else (base or Path.cwd()) / p).resolve()
    real_root = Path(os.path.realpath(root))
    full = p if p.is_absolute() else (base or real_root) / p
    for r in dict.fromkeys((real_root, Path(os.path.abspath(root)))):
        try:
            rel = full.relative_to(r)
            break
        except ValueError:
            continue
    else:
        raise NeutronError(f"Path {raw!r} is outside the project folder")
    cur = real_root
    for part in rel.parts:
        cur = cur / part
        if is_link(cur):
            raise NeutronError(f"Path {raw!r} goes through a link ({part}). Use the real file inside the project folder.")
    return cur


def safe_name(name: str, what: str = "name") -> str:
    """A single file-name part: no separators, no leading dot."""
    s = str(name)
    if not re.fullmatch(r"[A-Za-z0-9_+()\-][A-Za-z0-9_.+()\- ]{0,119}", s) or s.endswith((".", " ")):
        raise NeutronError(f"Invalid {what} {s!r}. Use letters, digits and _ - . +")
    return s


# ------------------------------------------------------------------ Atomic writes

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


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _replace(path: Path, data: bytes) -> os.stat_result:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.{secrets.token_hex(4)}.tmp")
    try:
        with open(tmp, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        if path.exists():
            shutil.copymode(path, tmp)
        os.replace(tmp, path)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    return path.stat()


def atomic_write_bytes(path: Path, data: bytes) -> FileStamp:
    """Temp file, fsync, rename. The open transactions note the old content first."""
    sha = _sha(data)
    for txn in _OPEN:
        txn.before_write(path, sha)
    st = _replace(path, data)
    return FileStamp(st.st_mtime_ns, st.st_size, sha)


def atomic_write_text(path: Path, text: str) -> FileStamp:
    return atomic_write_bytes(path, text.encode("utf-8"))


# ------------------------------------------------------------------ Checkpoints

def _private_dir(project_dir: Path) -> Path:
    """`.neutron/`, with everything but the recipes kept out of git."""
    d = project_dir / DATA_DIR
    if is_link(d):
        raise NeutronError(f"{DATA_DIR} is a link. Remove it to use Neutron here.")
    d.mkdir(parents=True, exist_ok=True)
    ignore = d / ".gitignore"
    if not ignore.exists():
        _replace(ignore, b"/checkpoints/\n/txn.json\n/lock\n")
    return d


class CheckpointManager:
    """Compressed copies of the files a run changed, in `<project>/.neutron/checkpoints`."""

    def __init__(self, project_dir: Path):
        self.project_dir = project_dir.resolve()
        self.root = self.project_dir / DATA_DIR / "checkpoints"
        self.index_path = self.root / "index.json"

    def _load_index(self) -> list[dict[str, Any]]:
        try:
            data = json.loads(self.index_path.read_text(encoding="utf-8"))
            return data if isinstance(data, list) else []
        except (OSError, ValueError):
            return []

    def _save_index(self, entries: list[dict[str, Any]]) -> None:
        _private_dir(self.project_dir)
        _replace(self.index_path, json.dumps(entries, separators=(",", ":")).encode())

    def newest(self) -> int:
        entries = self._load_index()
        return entries[-1]["seq"] if entries else 0

    def begin(self, label: str) -> str:
        entries = self._load_index()
        seq = (entries[-1]["seq"] + 1) if entries else 1
        cp_id = f"cp_{seq:04d}"
        _private_dir(self.project_dir)
        (self.root / cp_id).mkdir(parents=True, exist_ok=True)
        entries.append({"id": cp_id, "seq": seq, "label": label[:120], "ts": round(time.time(), 2), "files": []})
        while len(entries) > MAX_CHECKPOINTS:
            shutil.rmtree(self.root / entries.pop(0)["id"], ignore_errors=True)
        self._save_index(entries)
        return cp_id

    def add(self, cp_id: str, path: Path, data: bytes | None) -> None:
        """Keep `data` (None: the file did not exist) as `path`'s content at this checkpoint. The first copy stands."""
        rel = self._rel(path)
        entries = self._load_index()
        rec = next((e for e in entries if e["id"] == cp_id), None)
        if rec is None or any(f["rel"] == rel for f in rec["files"]):
            return
        entry: dict[str, Any] = {"rel": rel, "existed": data is not None}
        if data is not None:
            entry["blob"] = _sha(rel.encode())[:16] + ".gz"
            entry["size"] = len(data)
            _replace(self.root / cp_id / entry["blob"], gzip.compress(data, compresslevel=3, mtime=0))
        rec["files"].append(entry)
        self._save_index(entries)

    def drop(self, cp_id: str) -> None:
        self._save_index([e for e in self._load_index() if e["id"] != cp_id])
        shutil.rmtree(self.root / cp_id, ignore_errors=True)

    def create(self, label: str, files: Iterable[Path]) -> str:
        cp_id = self.begin(label)
        for p in files:
            self.add(cp_id, p, p.read_bytes() if p.is_file() else None)
        return cp_id

    def _rel(self, path: Path) -> str:
        try:
            return path.resolve().relative_to(self.project_dir).as_posix()
        except ValueError:
            raise NeutronError(f"{path.name} is outside the project folder and cannot be checkpointed") from None

    def list_checkpoints(self, limit: int = 20) -> list[dict[str, Any]]:
        return [
            {"id": e["id"], "label": e["label"], "ts": e["ts"], "files": [f["rel"] for f in e["files"]]}
            for e in reversed(self._load_index()[-max(1, limit):])
        ]

    def _last(self, entries: list[dict[str, Any]]) -> dict[str, Any] | None:
        """The newest change not undone yet: an undo and everything it took back are stepped over."""
        i = len(entries) - 1
        while i >= 0:
            m = re.fullmatch(r"undo (cp_\d+)", entries[i]["label"])
            if not m:
                return entries[i]
            while i >= 0 and entries[i]["id"] != m[1]:
                i -= 1
            i -= 1
        return None

    def read(self, cp_id: str | None = None) -> tuple[dict[str, Any], dict[Path, bytes | None]]:
        entries = self._load_index()
        rec = self._last(entries) if cp_id is None else next((e for e in entries if e["id"] == cp_id), None)
        if rec is None and cp_id is None:
            raise NeutronError("Nothing to undo in this project")
        if rec is None:
            raise unknown("checkpoint", str(cp_id), [e["id"] for e in entries])
        out: dict[Path, bytes | None] = {}
        for f in rec["files"]:
            dst = contain(self.project_dir, f["rel"])
            out[dst] = gzip.decompress((self.root / rec["id"] / f["blob"]).read_bytes()) if f["existed"] else None
        return rec, out

    def restore(self, cp_id: str | None = None) -> dict[str, Any]:
        """Put the files of the newest (or the given) checkpoint back."""
        rec, files = self.read(cp_id)
        done: list[str] = []
        for dst, data in files.items():
            rel = dst.relative_to(self.project_dir).as_posix()
            if data is not None:
                atomic_write_bytes(dst, data)
                done.append(rel)
            elif dst.exists():
                remove_file(dst)
                done.append(f"{rel} (removed)")
        return {"restored_id": rec["id"], "label": rec["label"], "files": done}


class outside_write:
    """`with outside_write(path):` round a program (kicad-cli) that writes a design file itself."""

    def __init__(self, path: Path) -> None:
        self.path = path.resolve()

    def __enter__(self) -> None:
        for txn in _OPEN:
            txn.before_write(self.path, None)

    def __exit__(self, *_: Any) -> None:
        now = _current(self.path)
        for txn in _OPEN:
            txn.written.setdefault(self.path, set()).add(_sha(now) if now is not None else None)
            if txn.parent is None and txn.cm:
                txn._journal()


def remove_file(path: Path) -> None:
    for txn in _OPEN:
        txn.before_write(path, None)
    path.unlink(missing_ok=True)


# ------------------------------------------------------------------ Transactions

def design_files(project_dir: Path) -> list[Path]:
    """KiCad's files and Neutron's own recipes under a project folder. Links and tool folders are left out."""
    out: list[Path] = []
    for top, dirs, names in os.walk(project_dir):
        t = Path(top)
        depth = len(t.relative_to(project_dir).parts)
        dirs[:] = sorted(
            d for d in dirs
            if not d.startswith(".") and d not in SKIP_DIRS and not d.endswith("-backups") and depth < 6 and not is_link(t / d)
        )
        for n in names:
            if (n.endswith(DESIGN_SUFFIXES) or n in DESIGN_NAMES) and not n.startswith((".", "_autosave-", "~")):
                p = t / n
                if not is_link(p):
                    out.append(p)
        if len(out) > MAX_DESIGN_FILES:
            raise NeutronError(f"More than {MAX_DESIGN_FILES} KiCad files under {project_dir.name}. Open the project's own folder.")
    recipes = project_dir / DATA_DIR / "recipes"
    if recipes.is_dir() and not is_link(recipes) and not is_link(recipes.parent):
        out += [p for p in sorted(recipes.glob("*.py")) if not is_link(p)]
    return out


class _Lock:
    """One writer per project, also between processes. Freed by the system when the holder dies."""

    def __init__(self, project_dir: Path, wait_s: float = 10.0):
        self.fh = open(_private_dir(project_dir) / "lock", "a+b")
        end = time.monotonic() + wait_s
        while True:
            try:
                self._take()
                return
            except OSError:
                if time.monotonic() >= end:
                    self.fh.close()
                    raise NeutronError("Another Neutron run is changing this project. Try again when it has finished.") from None
                time.sleep(0.05)

    def _take(self) -> None:
        if os.name == "nt":
            import msvcrt
            self.fh.seek(0)
            msvcrt.locking(self.fh.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(self.fh, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def release(self) -> None:
        if os.name == "nt":
            import msvcrt
            self.fh.seek(0)
            try:
                msvcrt.locking(self.fh.fileno(), msvcrt.LK_UNLCK, 1)
            except OSError:
                pass
        self.fh.close()


_OPEN: list["Transaction"] = []
_BYTES: dict[Path, tuple[int, int, bytes]] = {}


def _read_cached(p: Path) -> bytes:
    """A file's content, read again only when its time or size changed."""
    st = p.stat()
    hit = _BYTES.get(p)
    if hit and hit[0] == st.st_mtime_ns and hit[1] == st.st_size:
        return hit[2]
    data = p.read_bytes()
    _BYTES[p] = (st.st_mtime_ns, st.st_size, data)
    return data


def _current(p: Path) -> bytes | None:
    try:
        return _read_cached(p)
    except FileNotFoundError:
        _BYTES.pop(p, None)
        return None


class Transaction:
    """All or nothing for the design files of a project.

    Opening one reads what changed since the last run. The disk checkpoint, the project lock and the
    crash journal are only made at the first write, so a run that only reads leaves no trace. Nested
    transactions are savepoints of the outer one and share its checkpoint.
    """

    def __init__(self, cache: "ProjectCache", label: str):
        self.cache, self.label = cache, label
        self.before: dict[Path, bytes | None] = {}
        self.dirs: list[Path] = []
        self.docs: dict[Path, list[Any]] = {}
        self.written: dict[Path, set[str | None]] = {}
        self.parent = _OPEN[-1] if _OPEN else None
        self.cm: CheckpointManager | None = None
        self.checkpoint: str | None = None
        self._lock: _Lock | None = None
        self._newest: dict[Path, int] = {}
        self.undone: list[str] = []
        self.filled: dict[Path, list[Any]] = {}  # boards whose zones were filled in this run, as they were right after
        try:
            self.watch(cache.project_dir())
        except (NeutronError, FileNotFoundError):
            pass

    def __enter__(self) -> "Transaction":
        _OPEN.append(self)
        return self

    def __exit__(self, kind: Any, exc: Any, tb: Any) -> bool:
        try:
            if kind is None:
                self.commit()
            else:
                self.rollback()
        finally:
            if _OPEN and _OPEN[-1] is self:
                _OPEN.pop()
            self._close()
        return False

    # -- state

    def watch(self, project_dir: Path) -> None:
        d = project_dir.resolve()
        if d in self.dirs or not d.is_dir():
            return
        self.dirs.append(d)
        if self.parent is None:
            back = recover(d)
            if back:
                self.cache.recovered.append(back)
        self._newest[d] = CheckpointManager(d).newest()
        for p in design_files(d):
            if p not in self.before:
                self.before[p] = _read_cached(p)

    def _outer(self) -> "Transaction":
        t = self
        while t.parent:
            t = t.parent
        return t

    def _project_of(self, path: Path) -> Path:
        for d in sorted(self.dirs, key=lambda x: -len(x.parts)):
            if path.is_relative_to(d):
                return d
        for up in path.parents:
            if self.cache.root and up == self.cache.root.parent:
                break
            if any(up.glob("*.kicad_pro")):
                return up
        return self.cache.root or path.parent

    def before_write(self, path: Path, sha: str | None) -> None:
        """Called for every write of ours, before it happens."""
        path = path.resolve()
        self.cache.ask(path)
        fresh = path not in self.before
        if self.parent is None and self.cm is None:
            pdir = self._project_of(path)
            pdir.mkdir(parents=True, exist_ok=True)
            self._lock = _Lock(pdir)
            recover(pdir, held=True)
            self.cm = CheckpointManager(pdir)
            if self.cm.newest() != self._newest.get(pdir, self.cm.newest()):
                # Another run finished between our start and this write. Its version is what a rollback must keep.
                for p in list(self.before):
                    self.before[p] = _current(p)
            self.checkpoint = self.cm.begin(self.label)
        if fresh:
            self.before[path] = _current(path)
        doc = self.cache.peek(path)
        if doc is not None:
            self.docs.setdefault(path, doc)
        self.written.setdefault(path, set()).add(sha)
        if self.parent is None:
            assert self.cm and self.checkpoint
            if path.is_relative_to(self.cm.project_dir):
                self.cm.add(self.checkpoint, path, self.before[path])
                self._journal()

    def _journal(self) -> None:
        assert self.cm
        rows = {self.cm._rel(p): sorted(str(s) for s in w) for p, w in self.written.items() if p.is_relative_to(self.cm.project_dir)}
        _replace(self.cm.project_dir / DATA_DIR / "txn.json", json.dumps({"checkpoint": self.checkpoint, "written": rows}).encode())

    def checkpoint_id(self) -> str | None:
        """The one checkpoint a run and its nested recipes share."""
        return self._outer().checkpoint

    def changed(self) -> dict[Path, bytes | None]:
        """Files that differ from the start, with their content then (None: they are new)."""
        for d in self.dirs:
            for p in design_files(d):
                self.before.setdefault(p, None)
        return {p: old for p, old in self.before.items() if _current(p) != old}

    def commit(self) -> None:
        if self.parent is not None:
            for p, old in self.before.items():
                self.parent.before.setdefault(p, old)
            return
        diff = self.changed()
        # A script may have written with open() or kicad-cli: those files join the checkpoint now.
        if diff and self.cm is None:
            self.cm = CheckpointManager(self._project_of(next(iter(diff))))
            self.checkpoint = self.cm.begin(self.label)
        if self.cm and self.checkpoint:
            for p, old in diff.items():
                if p.is_relative_to(self.cm.project_dir):
                    self.cm.add(self.checkpoint, p, old)
            if not diff:
                self.cm.drop(self.checkpoint)
                self.checkpoint = None

    def rollback(self) -> list[str]:
        """Put every design file back. A version nobody here wrote is kept aside in `.neutron/checkpoints/displaced`."""
        undone: list[str] = []
        for p, old in self.changed().items():
            now = _current(p)
            ours = self.written.get(p, set()) | self._outer().written.get(p, set())
            if now is not None and _sha(now) not in ours:
                keep = _private_dir(self._project_of(p)) / "checkpoints" / "displaced"
                _replace(keep / f"{int(time.time())}-{p.name}", now)
            if old is None:
                p.unlink(missing_ok=True)
            else:
                _replace(p, old)
            self.cache.invalidate(p)
            for txn in _OPEN:
                txn.filled.pop(p, None)
            undone.append(p.name)
        self.undone = undone
        if self.parent is None and self.cm and self.checkpoint:
            self.cm.drop(self.checkpoint)
            self.checkpoint = None
        return undone

    def _close(self) -> None:
        if self._lock and self.cm:
            (self.cm.project_dir / DATA_DIR / "txn.json").unlink(missing_ok=True)
            self._lock.release()
            self._lock = None


def recover(project_dir: Path, held: bool = False) -> dict[str, Any] | None:
    """Undo a run whose process was killed half-way: its journal is still there and nobody holds the lock.

    A file changed by anyone else since then is left alone and named in `kept`.
    """
    journal = project_dir / DATA_DIR / "txn.json"
    if not journal.is_file() or is_link(journal.parent):
        return None
    lock = None
    if not held:
        try:
            lock = _Lock(project_dir, wait_s=0)
        except NeutronError:
            return None  # its writer is alive
    try:
        try:
            data = json.loads(journal.read_text(encoding="utf-8"))
            cm = CheckpointManager(project_dir)
            _, files = cm.read(data["checkpoint"])
        except (OSError, ValueError, KeyError):
            journal.unlink(missing_ok=True)
            return None
        restored, kept = [], []
        for p, old in files.items():
            rel = p.relative_to(cm.project_dir).as_posix()
            now = p.read_bytes() if p.is_file() else None
            if now == old:
                continue
            if now is not None and _sha(now) not in data["written"].get(rel, []):
                kept.append(rel)
            elif old is None:
                p.unlink(missing_ok=True)
                restored.append(rel)
            else:
                _replace(p, old)
                restored.append(rel)
        journal.unlink(missing_ok=True)
        if not kept:
            cm.drop(data["checkpoint"])
        return {"restored": restored, "kept": kept}
    finally:
        if lock:
            lock.release()


# ------------------------------------------------------------------ Document cache

class Doc(list):
    """A private copy of a document that remembers which version on disk it came from."""

    base_sha: str | None = None


def clone(node: Any) -> Any:
    """A deep copy of an S-expression. Its leaves are immutable, which makes this many times faster than copy.deepcopy."""
    return [clone(x) if isinstance(x, list) else x for x in node]


class ProjectCache:
    """Parsed KiCad files, read again whenever the file on disk changed."""

    def __init__(self, root: str | os.PathLike[str] | None = None) -> None:
        self._docs: dict[Path, CachedDoc] = {}
        self.root = Path(os.path.realpath(root)) if root else None
        self.active_project: Path | None = None
        # A host with its own locks answers here, before the first write to a file in each run: None, or why not.
        self.may_write: Callable[[Path], str | None] | None = None
        self.asked: set[Path] = set()
        self.focus: dict[str, Path] = {}
        self.recovered: list[dict[str, Any]] = []

    # -- paths

    def path(self, p: str | os.PathLike[str], base: Path | None = None) -> Path:
        """Any path a caller gives, contained in the root."""
        return contain(self.root, p, base)

    def ask(self, path: Path) -> None:
        if self.may_write is None or path in self.asked:
            return
        why = self.may_write(path)
        if why:
            raise NeutronError(f"{path.name} was not changed: {why}")
        self.asked.add(path)

    def set_project(self, project_path: str | os.PathLike[str]) -> Path:
        p = self.path(project_path)
        if p.is_dir():
            pros = sorted(p.glob("*.kicad_pro"))
            p = pros[0] if pros else p
        elif not p.is_file():
            raise unknown("project", str(project_path), [str(x) for x in self.projects()])
        self.focus = {}
        if p.suffix in (".kicad_pcb", ".kicad_sch"):
            # One folder may hold several boards: the named one is the board from now on.
            self.focus[p.suffix] = p
            same = p.with_suffix(".kicad_pro")
            p = same if same.is_file() else p.parent
        self.active_project = p
        for txn in _OPEN:
            txn.watch(self.project_dir())
        return p

    def projects(self) -> list[Path]:
        """The .kicad_pro files under the root, as relative paths."""
        if self.root is None:
            return []
        return [p.relative_to(self.root) for p in design_files(self.root) if p.suffix == ".kicad_pro"]

    def project_dir(self, path: str | Path | None = None) -> Path:
        if path:
            p = self.path(path)
            return p if p.is_dir() else p.parent
        if self.active_project is not None and not self.active_project.exists():
            self.active_project = None
        if self.active_project is None:
            found = self.projects()
            if len(found) == 1:
                assert self.root
                self.active_project = self.root / found[0]
            elif found:
                raise NeutronError(f"Several KiCad projects here. Call nt.open(...) with one of: {', '.join(map(str, found[:12]))}")
            else:
                raise NeutronError("No KiCad project here. Use nt.open(path), or nt.create(directory, name) to make one.")
        return self.active_project if self.active_project.is_dir() else self.active_project.parent

    def resolve_file(self, suffix: str, explicit_path: str | None = None, project: str | None = None) -> Path:
        if explicit_path:
            base = None
            if not Path(explicit_path).is_absolute():
                try:
                    base = self.project_dir(project)
                except NeutronError:
                    base = None
            p = self.path(explicit_path, base)
            if not p.is_file():
                near = [x.name for x in p.parent.glob(f"*{suffix}")] if p.parent.is_dir() else []
                raise unknown("file", str(explicit_path), near)
            if p.suffix != suffix:
                raise NeutronError(f"{p.name} is not a {suffix} file")
            return p
        if not project and suffix in self.focus and self.focus[suffix].is_file():
            return self.focus[suffix]
        pdir = self.project_dir(project)
        named = Path(project) if project else self.active_project
        if named is not None and named.suffix == ".kicad_pro":
            cand = pdir / f"{named.stem}{suffix}"
            if cand.is_file():
                return cand
        matches = [p for p in sorted(pdir.glob(f"*{suffix}")) if not p.name.startswith("_autosave-")]
        if not matches:
            raise NeutronError(f"No {suffix} file in {pdir.name}/")
        if len(matches) > 1 and not any((pdir / f"{m.stem}.kicad_pro").is_file() for m in matches[:1]):
            raise NeutronError(f"Several {suffix} files: {', '.join(m.name for m in matches[:10])}. Name one.")
        return matches[0]

    def out_path(self, path: str, base: Path) -> Path:
        """Where an export goes. Never over a design file."""
        p = self.path(path, base)
        if p.name.endswith(DESIGN_SUFFIXES) or p.name in DESIGN_NAMES:
            raise NeutronError(f"{p.name} is a design file. Choose another output name.")
        return p

    # -- documents

    def transaction(self, label: str) -> Transaction:
        return Transaction(self, label)

    def peek(self, path: Path) -> list[Any] | None:
        doc = self._docs.get(path)
        return doc.ast if doc else None

    def load(self, path: Path, allow_reload: bool = True) -> CachedDoc:
        rp = path.resolve()
        try:
            st = rp.stat()
        except OSError:
            self._docs.pop(rp, None)
            raise NeutronError(f"File not found: {rp.name}") from None
        cached = self._docs.get(rp)
        if cached and cached.stamp.mtime_ns == st.st_mtime_ns and cached.stamp.size == st.st_size:
            return cached
        raw = rp.read_bytes()
        stamp = FileStamp(st.st_mtime_ns, st.st_size, _sha(raw))
        if cached and cached.stamp.sha256 == stamp.sha256:
            cached.stamp = stamp
            return cached
        try:
            ast = sexpr.parse(raw.decode("utf-8"))
        except (ValueError, IndexError) as e:
            raise NeutronError(f"{rp.name} is not a readable KiCad file: {e}") from None
        if ast and ast[0] == "kicad_pcb":
            board.named_board(ast)
        doc = CachedDoc(rp, stamp, ast)
        self._docs[rp] = doc
        return doc

    def clone_ast(self, path: Path) -> list[Any]:
        """A copy to change and give to `save`."""
        doc = self.load(path)
        out = Doc(clone(doc.ast))
        out.base_sha = doc.stamp.sha256
        return out

    def save(self, path: Path, ast: list[Any], checkpoint_label: str | None = None, project_dir: Path | None = None) -> tuple[FileStamp, str | None]:
        """Write a document, unless its file changed on disk since `ast` was copied from it."""
        rp = path.resolve()
        if self.root is not None:
            self.path(rp)
        self.ask(rp)
        base = getattr(ast, "base_sha", None)
        if base is None and rp in self._docs:
            base = self._docs[rp].stamp.sha256
        if base is not None and rp.is_file() and _sha(rp.read_bytes()) != base:
            raise ExternalModificationError(f"{rp.name} changed on disk since it was read, so it was not overwritten. Read it again and repeat the edit.")
        stored = board.wire_board(ast) if ast[0] == "kicad_pcb" else ast
        text = sexpr.dump(stored) + "\n"
        cp_id = None
        if _OPEN:
            stamp = atomic_write_text(rp, text)
            cp_id = _OPEN[0].checkpoint
        else:
            if checkpoint_label:
                cp_id = CheckpointManager(project_dir or rp.parent).create(checkpoint_label, [rp])
            stamp = atomic_write_text(rp, text)
        # The stored copy keeps newly given net numbers, and belongs to the cache alone.
        kept = board.named_board(stored) if stored is not ast else clone(ast)
        self._docs[rp] = CachedDoc(rp, stamp, kept)
        if isinstance(ast, Doc):
            ast.base_sha = stamp.sha256
        return stamp, cp_id

    def invalidate(self, path: Path | None = None) -> int:
        if path is None:
            n = len(self._docs)
            self._docs.clear()
            return n
        return 1 if self._docs.pop(path.resolve(), None) is not None else 0

    def status(self) -> dict[str, Any]:
        return {
            "project": self.show(self.active_project) if self.active_project else None,
            "cached_files": [f"{p.name} ({d.stamp.size} B)" for p, d in sorted(self._docs.items())],
        }

    def show(self, path: Path) -> str:
        """A path as the caller would write it: relative to the root."""
        try:
            return path.relative_to(self.root).as_posix() if self.root else str(path)
        except ValueError:
            return str(path)
