"""MCP over stdio, one JSON message per line. The same program serves an agent directly and works for a host."""
from __future__ import annotations

import json
import os
import queue
import sys
import threading
from pathlib import Path
from typing import Any, BinaryIO, Callable

from . import __version__, shape
from .errors import NeutronError, unknown
from .runtime import Runtime

PROTOCOLS = ("2025-06-18", "2025-03-26", "2024-11-05")
MAX_LINE = 4 * 1024 * 1024
TOOLS: list[dict[str, Any]] = json.loads((Path(__file__).parent / "tools.json").read_text(encoding="utf-8"))


class Server:
    def __init__(self, root: str | Path | None = None) -> None:
        self.runtime = Runtime(root)
        self.running: Any = None
        self._send: Callable[[dict[str, Any]], None] = lambda _: None
        self._answers: queue.SimpleQueue[dict[str, Any]] = queue.SimpleQueue()
        self._asked = 0

    def ask_host(self, path: Path) -> str | None:
        """Ask a host that said it wants to know before the first write to a file: None, or why not."""
        self._asked += 1
        rid = f"write-{self._asked}"
        self._send({"jsonrpc": "2.0", "id": rid, "method": "neutron/write", "params": {"path": str(path)}})
        while (answer := self._answers.get()).get("id") != rid:
            pass  # the answer to a question a cancelled run asked
        if "error" in answer:
            return str((answer["error"] or {}).get("message") or "the host refused")
        return (answer.get("result") or {}).get("refused")

    # -- tools

    def call(self, name: str, args: dict[str, Any]) -> dict[str, Any]:
        """An MCP tool result."""
        spec = next((t for t in TOOLS if t["name"] == name), None)
        if spec is None:
            raise unknown("tool", name, [t["name"] for t in TOOLS])
        known = spec["inputSchema"]["properties"]
        extra = [k for k in args if k not in known]
        try:
            if extra:
                raise unknown("argument", extra[0], known)
            if name == "neutron_plan":
                return _text(self.runtime.plan(str(args.get("query") or ""), args.get("limit") or 8))
            report, images = self.runtime.execute(args.get("code", ""), args.get("timeout_s"), bool(args.get("dry_run")))
        except NeutronError as e:
            return _text(str(e), error=True)
        out = _text(shape.compact_json(report), error=not report["ok"])
        out["content"] += images
        return out

    # -- protocol

    def handle(self, msg: Any) -> dict[str, Any] | None:
        if not isinstance(msg, dict):
            return _error(None, -32600, "Invalid request")
        rid, method, params = msg.get("id"), msg.get("method"), msg.get("params") or {}
        if "id" not in msg:
            return None  # a notification, or an answer to something never asked
        try:
            if method == "initialize":
                want = params.get("protocolVersion")
                asks = ((params.get("capabilities") or {}).get("experimental") or {}).get("neutron/write") is not None
                self.runtime.cache.may_write = self.ask_host if asks else None
                res: Any = {
                    "protocolVersion": want if want in PROTOCOLS else PROTOCOLS[0], "capabilities": {"tools": {}},
                    "serverInfo": {"name": "neutron", "version": __version__},
                }
            elif method == "ping":
                res = {}
            elif method == "tools/list":
                res = {"tools": TOOLS}
            elif method == "tools/call":
                if not isinstance(params, dict) or not isinstance(params.get("arguments") or {}, dict):
                    return _error(rid, -32602, "arguments must be an object")
                self.running = rid
                res = self.call(str(params.get("name")), params.get("arguments") or {})
            else:
                return _error(rid, -32601, f"Unknown method {method!r}")
        except NeutronError as e:
            return _error(rid, -32602, str(e))
        except Exception as e:  # a bug here must not end the worker
            print(f"neutron: {type(e).__name__}: {e}", file=sys.stderr)
            return _error(rid, -32603, f"Neutron failed: {type(e).__name__}")
        finally:
            self.running = None
        return {"jsonrpc": "2.0", "id": rid, "result": res}

    def serve(self, reader: BinaryIO, writer: BinaryIO) -> None:
        """Answer until the input closes. A run still going then is stopped and rolled back."""
        inbox: queue.SimpleQueue[Any] = queue.SimpleQueue()
        lock = threading.Lock()

        def send(msg: dict[str, Any]) -> None:
            with lock:
                writer.write(json.dumps(msg, separators=(",", ":"), ensure_ascii=False).encode("utf-8", "replace") + b"\n")
                writer.flush()

        self._send = send

        def read() -> None:
            while line := reader.readline(MAX_LINE):
                if not line.strip():
                    continue
                try:
                    msg = json.loads(line)
                except ValueError:
                    inbox.put(ValueError())
                    continue
                if isinstance(msg, dict) and msg.get("method") == "notifications/cancelled":
                    if self.running is not None and (msg.get("params") or {}).get("requestId") == self.running:
                        self.runtime.limit.fire("Cancelled")
                elif isinstance(msg, dict) and msg.get("method") == "ping" and "id" in msg:
                    send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
                elif isinstance(msg, dict) and "method" not in msg and "id" in msg:
                    self._answers.put(msg)
                else:
                    inbox.put(msg)
            inbox.put(None)
            self.runtime.limit.fire("The client went away")

        threading.Thread(target=read, daemon=True).start()
        while (msg := inbox.get()) is not None:
            if isinstance(msg, ValueError):
                send(_error(None, -32700, "Not JSON"))
                continue
            for m in msg if isinstance(msg, list) else [msg]:
                answer = self.handle(m)
                if answer is not None:
                    try:
                        send(answer)
                    except BrokenPipeError:
                        return


def _text(text: str, error: bool = False) -> dict[str, Any]:
    out: dict[str, Any] = {"content": [{"type": "text", "text": text}]}
    if error:
        out["isError"] = True
    return out


def _error(rid: Any, code: int, message: str) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": message}}


def private_pipes() -> tuple[BinaryIO, BinaryIO]:
    """Keep the protocol to ourselves: what a script or a library writes to stdout goes to stderr."""
    reader = os.fdopen(os.dup(0), "rb")
    writer = os.fdopen(os.dup(1), "wb")
    null = os.open(os.devnull, os.O_RDONLY)
    os.dup2(null, 0)
    os.close(null)
    os.dup2(2, 1)
    return reader, writer


def main(argv: list[str] | None = None) -> int:
    import argparse
    ap = argparse.ArgumentParser(prog="neutron", description="Neutron: a KiCad workbench for agents. Serves MCP on stdio unless a command is given.")
    ap.add_argument("--root", default=".", help="folder Neutron may work in (default: this one)")
    ap.add_argument("--version", action="version", version=f"neutron {__version__}")
    sub = ap.add_subparsers(dest="cmd")
    sub.add_parser("serve", help="serve MCP on stdio")
    ex = sub.add_parser("exec", help="run one script and print its report")
    ex.add_argument("script", help="Python code, or - to read it from stdin")
    ex.add_argument("--dry-run", action="store_true", help="work on a copy and report what would change")
    ex.add_argument("--timeout", type=float, default=None)
    pl = sub.add_parser("plan", help="find calls and recipes for a task")
    pl.add_argument("query", nargs="*", default=[])
    a = ap.parse_args(argv)
    if not Path(a.root).is_dir():
        ap.error(f"{a.root} is not a folder")
    if a.cmd == "plan":
        print(Runtime(a.root).plan(" ".join(a.query)))
        return 0
    if a.cmd == "exec":
        code = sys.stdin.read() if a.script == "-" else a.script
        report, _ = Runtime(a.root).execute(code, a.timeout, a.dry_run)
        print(json.dumps(report, indent=1, ensure_ascii=False))
        return 0 if report["ok"] else 1
    Server(a.root).serve(*private_pipes())
    return 0
