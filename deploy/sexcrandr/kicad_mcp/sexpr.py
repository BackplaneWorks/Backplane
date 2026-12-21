"""Fast, lossless S-expression parser and writer for KiCad 10 files."""
from __future__ import annotations

import re
import uuid
from typing import Any


class Sym(str):
    """Unquoted S-expression atom (symbol / keyword / number token)."""


_TOKEN_RE = re.compile(
    r'\s*(?:(\()|(\))|"((?:[^"\\]|\\.)*)"|([^\s()"]+))'
)

_UNESCAPE_RE = re.compile(r'\\(.)')


def _unescape(s: str) -> str:
    if "\\" not in s:
        return s
    def _sub(m: re.Match[str]) -> str:
        c = m.group(1)
        if c == "n":
            return "\n"
        if c == "r":
            return "\r"
        if c == "t":
            return "\t"
        return c
    return _UNESCAPE_RE.sub(_sub, s)


def parse(text: str) -> list[Any]:
    """Parse a KiCad S-expression document into nested lists of Sym/str."""
    stack: list[list[Any]] = [[]]
    pos = 0
    n = len(text)
    match = _TOKEN_RE.match
    while pos < n:
        m = match(text, pos)
        if not m:
            rest = text[pos:].strip()
            if rest:
                raise ValueError(f"Unexpected S-expression token at offset {pos}: {rest[:40]!r}")
            break
        pos = m.end()
        g1, g2, g3, g4 = m.groups()
        if g1 is not None:
            stack.append([])
        elif g2 is not None:
            if len(stack) <= 1:
                raise ValueError(f"Unmatched closing parenthesis at offset {pos}")
            done = stack.pop()
            stack[-1].append(done)
        elif g3 is not None:
            stack[-1].append(_unescape(g3))
        else:
            stack[-1].append(Sym(g4))
    if len(stack) != 1:
        raise ValueError(f"Unclosed S-expression: {len(stack) - 1} open parens")
    if not stack[0]:
        raise ValueError("Empty S-expression document")
    return stack[0][0]


def _escape_str(s: str) -> str:
    return (
        '"'
        + s.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
        + '"'
    )


def fmt_num(v: float | int) -> str:
    if isinstance(v, bool):
        return "yes" if v else "no"
    if isinstance(v, int):
        return str(v)
    s = f"{v:.6f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def dump(node: Any, indent: int = 0) -> str:
    """Serialize an S-expression AST to clean, KiCad-10-compatible text."""
    if isinstance(node, list):
        if not node:
            return "()"
        # Inline compact forms when no child is a list or for short (xy ...) lists
        simple = all(not isinstance(c, list) for c in node)
        if simple:
            return "(" + " ".join(dump(c) for c in node) + ")"
        head = node[0]
        if head == "pts" and all(isinstance(c, list) and len(c) == 3 and c[0] == "xy" for c in node[1:]):
            # Keep (pts (xy ...) ...) readable and compact
            tab = "\t" * (indent + 1)
            pts_str = " ".join(dump(c) for c in node[1:])
            if len(pts_str) < 100:
                return f"(pts {pts_str})"
            chunks = []
            cur: list[str] = []
            for c in node[1:]:
                cur.append(dump(c))
                if len(cur) == 4:
                    chunks.append(tab + " ".join(cur))
                    cur = []
            if cur:
                chunks.append(tab + " ".join(cur))
            return "(pts\n" + "\n".join(chunks) + "\n" + "\t" * indent + ")"

        pad = "\n" + "\t" * (indent + 1)
        out = ["(" + dump(head)]
        for c in node[1:]:
            if isinstance(c, list):
                out.append(pad + dump(c, indent + 1))
            else:
                out.append(" " + dump(c))
        out.append("\n" + "\t" * indent + ")")
        return "".join(out)
    if isinstance(node, Sym):
        return str(node)
    if isinstance(node, bool):
        return "yes" if node else "no"
    if isinstance(node, (int, float)):
        return fmt_num(node)
    if isinstance(node, str):
        return _escape_str(node)
    return str(node)


def find(node: list[Any], tag: str) -> list[list[Any]]:
    """Return all direct child lists whose first element equals `tag`."""
    return [c for c in node[1:] if isinstance(c, list) and c and c[0] == tag]


def first(node: list[Any], tag: str) -> list[Any] | None:
    """Return the first direct child list with head `tag`, or None."""
    for c in node[1:]:
        if isinstance(c, list) and c and c[0] == tag:
            return c
    return None


def scalar(node: list[Any], tag: str, default: Any = None) -> Any:
    """Return the first argument of direct child `(tag val)`, or default."""
    c = first(node, tag)
    if c is None or len(c) < 2:
        return default
    return c[1]


def as_float(val: Any, default: float = 0.0) -> float:
    try:
        return float(val)
    except (TypeError, ValueError):
        return default


def get_property(node: list[Any], name: str, default: str = "") -> str:
    """Get value of `(property "<name>" "<val>" ...)` child."""
    for p in find(node, "property"):
        if len(p) >= 3 and str(p[1]) == name:
            return str(p[2])
    return default


def set_property(node: list[Any], name: str, value: str, at: tuple[float, float, float] = (0, 0, 0), hide: bool = True) -> None:
    """Update or insert a KiCad 10 `(property ...)` child."""
    for p in find(node, "property"):
        if len(p) >= 3 and str(p[1]) == name:
            p[2] = str(value)
            return
    effects: list[Any] = [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]]]
    if hide:
        effects.append([Sym("hide"), Sym("yes")])
    node.append([
        Sym("property"),
        name,
        str(value),
        [Sym("at"), at[0], at[1], at[2]],
        effects,
    ])


def new_uuid(seed: str | None = None) -> str:
    """Generate a UUID4 (or deterministic UUID5 when `seed` is provided)."""
    if seed is not None:
        return str(uuid.uuid5(uuid.NAMESPACE_URL, f"kicad-mcp:{seed}"))
    return str(uuid.uuid4())


def refresh_uuids(node: Any, seen: set[str] | None = None, force: bool = False) -> int:
    """Ensure every `(uuid ...)` descendant in an S-expression AST is unique."""
    changed = 0
    if not isinstance(node, list) or not node:
        return 0
    if node[0] == "uuid" and len(node) >= 2:
        cur = str(node[1])
        if force or not cur or (seen is not None and cur in seen):
            nxt = new_uuid()
            while seen is not None and nxt in seen:
                nxt = new_uuid()
            node[1] = nxt
            if seen is not None:
                seen.add(nxt)
            return 1
        if seen is not None:
            seen.add(cur)
        return 0
    for child in node[1:]:
        if isinstance(child, list):
            changed += refresh_uuids(child, seen=seen, force=force)
    return changed
