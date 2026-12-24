"""The errors a script or an agent sees. They say what to change, never how Neutron works inside."""
from __future__ import annotations

import difflib
from typing import Any, Iterable


class NeutronError(ValueError):
    """An actionable failure. `data` holds the small extra facts (failing op, suggestions)."""

    def __init__(self, message: str, **data: Any) -> None:
        super().__init__(message)
        self.data = {k: v for k, v in data.items() if v not in (None, [], {}, "")}


class ExecTimeout(BaseException):
    """Out of time. Not an Exception, so a script's own `except Exception` cannot swallow it."""


def close(word: str, options: Iterable[str], n: int = 3, cutoff: float = 0.5) -> list[str]:
    """The options most like `word`, compared without case. Substring hits count as close."""
    pool: dict[str, str] = {}
    for o in options:
        pool.setdefault(str(o).lower(), str(o))
    w = str(word).lower()
    hits = difflib.get_close_matches(w, pool, n=n, cutoff=cutoff)
    if len(w) >= 2:
        hits += [k for k in sorted(pool, key=len) if (w in k or (len(k) >= 3 and k in w)) and k not in hits]
    return [pool[h] for h in hits[:n]]


def unknown(kind: str, word: str, options: Iterable[str], show: int = 24) -> NeutronError:
    """"Unknown net 'GDN'. Did you mean GND? Valid: ..." with the list bounded."""
    opts = sorted({str(o) for o in options})
    near = close(word, opts)
    msg = f"Unknown {kind} {word!r}."
    if near:
        msg += f" Did you mean {' or '.join(near)}?"
    if len(opts) <= show:
        msg += f" Valid: {', '.join(opts) or 'none'}."
    elif not near:
        msg += f" {len(opts)} exist, e.g. {', '.join(opts[:8])}."
    return NeutronError(msg, suggestions=near)
