"""Runs one script: transaction, time limit, bounded output, and errors that point at the script's own line."""
from __future__ import annotations

import ast as pyast
import contextlib
import io
import os
import re
import signal
import sys
import threading
import time
import traceback
from pathlib import Path
from typing import Any, Iterator

from . import host, recipes, safety, sdk, shape
from .errors import ExecTimeout, NeutronError, close
from .planner import plan

SCRIPT = "<script {}>"  # numbered, so that a function of an earlier call is traced to its own text
MAX_SOURCES = 100
DEFAULT_TIMEOUT, MAX_TIMEOUT = 60.0, 600.0
MAX_CODE = 256 * 1024
RESULT_CHARS, STDOUT_CHARS = 12_000, 4_000


class _Output(io.TextIOBase):
    """What a script prints, with the middle of a very long output dropped as it comes."""

    def __init__(self) -> None:
        self.head, self.tail, self.total = "", "", 0

    def writable(self) -> bool:
        return True

    def write(self, s: str) -> int:
        self.total += len(s)
        room = STDOUT_CHARS * 2 // 3 - len(self.head)
        if room > 0:
            self.head += s[:room]
            s_rest = s[room:]
        else:
            s_rest = s
        self.tail = (self.tail + s_rest)[-(STDOUT_CHARS // 3):]
        return len(s)

    def text(self) -> str:
        lost = self.total - len(self.head) - len(self.tail)
        return (self.head + (f"\n... {lost} characters left out ...\n" if lost > 0 else "") + self.tail).rstrip()


class _Limit:
    """Raises ExecTimeout in the main thread when time is up or the client cancels, again and again until the script stops."""

    def __init__(self) -> None:
        self.armed = False
        self.reason = ""
        self._stop = threading.Event()

    def _on_signal(self, *_: Any) -> None:
        if self.armed and self.reason:
            raise ExecTimeout(self.reason)

    def fire(self, reason: str) -> None:
        """From any thread."""
        if not self.armed:
            return
        self.reason = reason
        with contextlib.suppress(Exception):
            if hasattr(signal, "pthread_kill"):
                signal.pthread_kill(threading.main_thread().ident or 0, signal.SIGINT)
            else:
                import _thread
                _thread.interrupt_main()

    @contextlib.contextmanager
    def over(self, seconds: float) -> Iterator[None]:
        if threading.current_thread() is not threading.main_thread():
            yield
            return
        self.reason, self._stop = "", threading.Event()
        stop = self._stop

        def watch() -> None:
            if not stop.wait(seconds):
                while True:
                    self.fire(f"Stopped after {seconds:g} s")
                    if stop.wait(1.0):
                        return
        old = signal.signal(signal.SIGINT, self._on_signal)
        self.armed = True
        threading.Thread(target=watch, daemon=True).start()
        try:
            yield
        finally:
            self.armed = False
            stop.set()
            signal.signal(signal.SIGINT, old)


class Runtime:
    """One worker's state: the project root, the parsed files and the recipes of this session."""

    def __init__(self, root: str | Path | None = None) -> None:
        self.cache = safety.ProjectCache(root or Path.cwd())
        self.library = recipes.Library(self.cache)
        self.limit = _Limit()
        self.env: dict[str, Any] = {}  # what scripts define stays for the next one, as in a notebook
        self.sources: dict[str, str] = {}
        self.runs = 0

    def plan(self, query: str = "", limit: int = 8) -> str:
        return plan(self.library, query, limit)

    def execute(self, code: str, timeout_s: float | None = None, dry_run: bool = False) -> tuple[dict[str, Any], list[dict[str, Any]]]:
        """Run a script. Returns its report and the pictures it made."""
        started = time.perf_counter()
        out = _Output()
        self.runs += 1
        name = SCRIPT.format(self.runs)
        if isinstance(code, str) and len(code) <= MAX_CODE:
            self.sources[name] = code
            while len(self.sources) > MAX_SOURCES:
                del self.sources[next(iter(self.sources))]
        nt = sdk.Neutron(self.cache, self.library, self.sources)
        report: dict[str, Any] = {"ok": True}
        self.cache.recovered.clear()
        self.cache.asked.clear()
        before = dict(self.library.session)
        try:
            if not isinstance(code, str) or not code.strip():
                raise NeutronError("code is empty")
            if len(code) > MAX_CODE:
                raise NeutronError("The script is too long")
            seconds = DEFAULT_TIMEOUT if timeout_s is None else float(timeout_s)
            if not 0 < seconds <= MAX_TIMEOUT:
                raise NeutronError(f"timeout_s must be between 0 and {MAX_TIMEOUT:g}")
            body = _compile(code, name)
            if dry_run:
                with sdk.preview(nt) as (copy, changes):
                    value = self._run(body, copy, out, seconds)
                    report.update(dry_run=True, would_change=changes())
                    nt._images, nt._notes = copy._images, copy._notes
            else:
                txn = self.cache.transaction(_label(code))
                with txn:
                    value = self._run(body, nt, out, seconds)
                    changed = sdk.changes(txn)
                if changed:
                    report.update(changed=changed, checkpoint=txn.checkpoint)
            if value is not None:
                report["result"] = value
        except (Exception, ExecTimeout, SystemExit, KeyboardInterrupt) as e:
            self.library.session = before
            report = {"ok": False, "error": _explain(e, code, name, self)}
            undone = getattr(locals().get("txn"), "undone", None)
            if undone:
                report["rolled_back"] = undone
        if out.total:
            report["stdout"] = out.text()
        if nt._notes:
            report["notes"] = nt._notes[:8]
        if self.cache.recovered:
            report["recovered"] = self.cache.recovered[0]
        report["ms"] = round((time.perf_counter() - started) * 1000)
        return report, nt._images

    def _run(self, body: Any, nt: sdk.Neutron, out: _Output, seconds: float) -> Any:
        env = self.env
        for k in ("result", "_last"):
            env.pop(k, None)
        env.update(sdk.namespace(nt))
        host.RUNNING.append(nt)
        try:
            with contextlib.redirect_stdout(out), self.limit.over(seconds):
                exec(body, env)
                value = env.get("result", env.get("_last"))
                data = shape.jsonable(value)
        finally:
            host.RUNNING.pop()
        data, cut = shape.bound(data, RESULT_CHARS)
        if cut:
            nt._notes.append("The result was cut to fit. Use filter, limit and offset, or pick the fields you need.")
        return data


def _label(code: str) -> str:
    """A checkpoint's name: the script's first comment, else its first line."""
    first = next((ln.strip() for ln in code.splitlines() if ln.strip()), "script")
    return first.lstrip("# ")[:80]


def _compile(code: str, name: str) -> Any:
    """The script, with its last expression kept as the result."""
    tree = pyast.parse(code, name)
    if tree.body and isinstance(tree.body[-1], pyast.Expr):
        last = tree.body[-1]
        tree.body[-1] = pyast.copy_location(pyast.Assign([pyast.copy_location(pyast.Name("_last", pyast.Store()), last)], last.value), last)
    return compile(tree, name, "exec")


def _explain(e: BaseException, code: Any, name: str, run: Runtime) -> dict[str, Any]:
    """Type, message, the script's line and a hint. Never a traceback."""
    kind, msg = type(e).__name__, str(e)
    out: dict[str, Any] = {}
    lines = code.splitlines() if isinstance(code, str) else []
    where = [f for f in traceback.extract_tb(e.__traceback__) if f.filename in run.sources or f.filename.startswith("<recipe ")]
    if isinstance(e, SyntaxError):
        out = {"type": "SyntaxError", "message": e.msg, "line": e.lineno}
    elif isinstance(e, NeutronError):
        out = {"message": msg, **e.data}
    elif isinstance(e, ExecTimeout):
        out = {"type": "Timeout", "message": msg, "hint": "Split the work, or give a longer timeout_s."}
    elif isinstance(e, SystemExit):
        out = {"type": kind, "message": "The script called exit()"}
    elif isinstance(e, KeyError):
        out = {"type": kind, "message": f"No key {msg}"}
    else:
        msg = msg.replace("Neutron.", "nt.")
        out = {"type": kind, "message": msg[:600] or kind}
        call = re.match(r"nt\.(\w+)\(\)", msg)
        if isinstance(e, TypeError) and call and call[1] in sdk.PRIMS:
            out["hint"] = f"nt.{call[1]}{sdk.signature(call[1])}"
        if isinstance(e, NameError) and e.name:
            mine = [k for k in run.env if not k.startswith("_") and k not in recipes.GIVEN]
            near = close(e.name, [*recipes.GIVEN, *mine], cutoff=0.6)
            out["hint"] = f"Did you mean {near[0]}?" if near else f"Defined by earlier calls: {', '.join(mine[-20:]) or 'nothing (a new session starts empty)'}."
    lacks = re.search(r"No module named '(numpy|shapely|PIL|pymupdf|kipy)", msg)
    if lacks:
        out["hint"] = "This call needs a Python package. Install: " + (os.environ.get("NEUTRON_SETUP") or f'"{sys.executable}" -m pip install {"kicad-python" if lacks[1] == "kipy" else "numpy shapely pillow pymupdf"}')
    out["message"] = str(out["message"])[:1200]
    if where:
        f = next((x for x in reversed(where) if x.filename == name), where[-1])
        out["line"] = f.lineno
        inner = where[-1]
        if inner.filename in run.sources and inner.filename != name:
            text = run.sources[inner.filename].splitlines()
            out["in"] = f"{inner.name}() of an earlier call, line {inner.lineno}: {text[(inner.lineno or 1) - 1].strip()[:120]}"
        elif inner.filename != name:
            out["in"] = f"{inner.filename.strip('<>')} line {inner.lineno}"
    n = out.get("line")
    if isinstance(n, int) and 0 < n <= len(lines):
        out["code"] = lines[n - 1].strip()[:160]
    return {k: v for k, v in out.items() if v not in (None, "")}
