"""Recipes: named, parameterised procedures over the `nt` SDK.

A recipe is a Python function `(nt, **params)` or a plain script. It comes from one of three places, looked up in
this order: this session, the project's `.neutron/recipes/*.py`, and Neutron's built-ins. All three have the
same parameter schema, validation, transaction and entry in the planner, and are called as `nt.<name>(...)`.

A project file with a header holds one recipe, named after the file. In a file without one, every public function
whose first parameter is `nt` is a recipe.

Reading a recipe's description never runs it: the header of a file is a literal and is only parsed.
"""
from __future__ import annotations

import ast as pyast
import builtins
import pprint
import re
import symtable
import textwrap
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Any, Callable

from . import board, heal, safety
from .errors import NeutronError, unknown

if TYPE_CHECKING:
    from .sdk import Neutron

REQUIRED = object()
TYPES = {
    "ref": "a footprint on the board", "refs": "footprints on the board", "net": "a net on the board", "nets": "nets on the board",
    "layer": "a board layer", "layers": "board layers", "point": "[x, y] in mm or a pad 'U1.5'", "points": "a list of points",
    "number": "a number (mm unless said otherwise)", "integer": "a whole number", "boolean": "True or False", "string": "text",
    "path": "a path inside the project", "list": "a list", "object": "a dict", "any": "anything",
}
TYPE_ALIASES = {"int": "integer", "float": "number", "bool": "boolean", "str": "string", "dict": "object", "mm": "number", "tuple": "list", "array": "list"}
RESERVED = frozenset(("nt", "dry_run", "result"))
MAX_DEPTH = 12
NAME = r"[a-z][a-z0-9_]{0,59}"
MAX_SOURCE = 256 * 1024
# What a script or a recipe finds already imported.
GIVEN = ("nt", "neutron", "recipe", "math", "json", "sexpr", "NeutronError")


# ------------------------------------------------------------------ Schema

@dataclass
class Param:
    name: str
    type: str = "any"
    desc: str = ""
    default: Any = REQUIRED
    choices: list[Any] | None = None
    min: float | None = None
    max: float | None = None

    @property
    def required(self) -> bool:
        return self.default is REQUIRED

    def show(self) -> str:
        return self.name if self.required else f"{self.name}={self.default!r}"

    def spec(self) -> dict[str, Any]:
        out: dict[str, Any] = {"type": self.type}
        if not self.required:
            out["default"] = self.default
        for k in ("desc", "choices", "min", "max"):
            if getattr(self, k) not in (None, ""):
                out[k] = getattr(self, k)
        return out


def _type_of(value: Any) -> str:
    if isinstance(value, bool):
        return "boolean"
    if isinstance(value, int):
        return "number"
    return {float: "number", str: "string", list: "list", tuple: "list", dict: "object"}.get(type(value), "any")


def parse_params(raw: Any) -> list[Param]:
    """`{"ic": "ref", "offset": 1.5, "side": {"type": "string", "default": "F", "choices": ["F", "B"]}}`.

    A type name makes a required parameter, any other plain value is a default, a dict is the full form.
    """
    if raw is None:
        return []
    if isinstance(raw, (list, tuple)):
        raw = {(p if isinstance(p, str) else p.get("name")): ({} if isinstance(p, str) else {k: v for k, v in p.items() if k != "name"}) for p in raw}
    if not isinstance(raw, dict):
        raise NeutronError("params is a dict such as {'ic': 'ref', 'offset_mm': 1.0}")
    out = []
    for name, spec in raw.items():
        if not isinstance(name, str) or not name.isidentifier() or name in RESERVED or name.startswith("_"):
            raise NeutronError(f"{name!r} cannot be a parameter name")
        if isinstance(spec, str) and TYPE_ALIASES.get(spec, spec) in TYPES:
            out.append(Param(name, TYPE_ALIASES.get(spec, spec)))
            continue
        if not isinstance(spec, dict) or not (spec.keys() <= {"type", "desc", "description", "default", "choices", "enum", "min", "max", "required"}):
            out.append(Param(name, _type_of(spec), default=spec))
            continue
        default = spec.get("default", REQUIRED)
        if default is REQUIRED and spec.get("required") is False:
            default = None
        kind = str(spec.get("type") or ("any" if default is REQUIRED else _type_of(default)))
        kind = TYPE_ALIASES.get(kind, kind)
        if kind not in TYPES:
            raise unknown(f"type for parameter {name}", kind, TYPES)
        choices = spec.get("choices") or spec.get("enum")
        out.append(Param(name, kind, str(spec.get("desc") or spec.get("description") or ""), default, list(choices) if choices else None, spec.get("min"), spec.get("max")))
    # Required ones first, so that a positional reading of the signature is legal Python.
    return sorted(out, key=lambda p: not p.required)


def _params_of_def(fn: pyast.FunctionDef) -> list[Param]:
    """A schema read from `def name(nt, ic, cap: "ref", offset=1.0)`."""
    a = fn.args
    pos = [*a.posonlyargs, *a.args]
    defaults: dict[str, pyast.expr | None] = dict(zip([x.arg for x in pos][len(pos) - len(a.defaults):], a.defaults))
    defaults.update({x.arg: d for x, d in zip(a.kwonlyargs, a.kw_defaults) if d is not None})
    out: dict[str, Any] = {}
    for x in [*pos, *a.kwonlyargs]:
        if x.arg == "nt":
            continue
        kind = None
        if isinstance(x.annotation, pyast.Constant) and isinstance(x.annotation.value, str):
            kind = x.annotation.value
        elif isinstance(x.annotation, pyast.Name):
            kind = x.annotation.id
        kind = TYPE_ALIASES.get(kind or "", kind or "")
        spec: dict[str, Any] = {"type": kind} if kind in TYPES else {}
        d = defaults.get(x.arg)
        if d is not None:
            try:
                spec["default"] = pyast.literal_eval(d)
            except ValueError:
                raise NeutronError(f"The default of {x.arg} must be a literal") from None
        out[x.arg] = spec
    return parse_params(out)


@dataclass
class Recipe:
    name: str
    summary: str = ""
    params: list[Param] = field(default_factory=list)
    tags: list[str] = field(default_factory=list)
    scope: str = "builtin"
    source: str | None = None
    fn: Callable[..., Any] | None = None
    entry: str | None = None
    info: dict[str, Any] = field(default_factory=dict)
    path: Path | None = None
    shared: bool = False  # its file holds others too

    def signature(self) -> str:
        return f"{self.name}({', '.join(p.show() for p in self.params)})"

    def call_line(self) -> str:
        args = ", ".join(p.show() if not p.required else f"{p.name}=<{p.type}>" for p in self.params)
        if self.scope != "builtin" and taken(self.name):  # a file somebody wrote by hand
            return f'nt.run_recipe("{self.name}"{", " + args if args else ""})'
        return f"nt.{self.name}({args})"

    def describe(self) -> dict[str, Any]:
        out: dict[str, Any] = {"name": self.name, "scope": self.scope, "summary": self.summary, "call": self.call_line(), "params": {p.name: p.spec() for p in self.params}}
        if self.tags:
            out["tags"] = self.tags
        out.update(self.info)
        return out


# ------------------------------------------------------------------ Validation

def bind(rec: Recipe, given: dict[str, Any], nt: "Neutron") -> dict[str, Any]:
    """Check and repair the arguments of one run. Every problem is reported at once."""
    known = {p.name: p for p in rec.params}
    problems, out = [], {}
    extra = [k for k in given if k not in known]
    if extra:
        problems.append(str(unknown("parameter", extra[0], known)))
    missing = [p.name for p in rec.params if p.required and given.get(p.name) is None]
    if missing:
        problems.append(f"missing {', '.join(missing)}")
    for p in rec.params:
        v = given.get(p.name)
        if v is None and not p.required:
            v = p.default
        if v is None:
            out[p.name] = None
            continue
        try:
            out[p.name] = _value(p, v, nt)
        except NeutronError as e:
            problems.append(f"{p.name}: {e}")
    if problems:
        raise NeutronError(f"{rec.signature()}: {'; '.join(problems[:4])}")
    return out


def _value(p: Param, v: Any, nt: "Neutron") -> Any:
    kind = p.type
    if kind in ("ref", "refs", "net", "nets", "layer", "layers"):
        ast = nt._board()
        if kind.startswith("ref"):
            v = heal.ref(ast, v) if kind == "ref" else [heal.ref(ast, x) for x in heal.as_list(v)]
        elif kind.startswith("net"):
            names = board.all_names(ast)
            v = heal.net(names, v) if kind == "net" else [heal.net(names, x) for x in heal.as_list(v)]
        else:
            have = heal.layers_on(ast)
            v = heal.layer(have, v) if kind == "layer" else [heal.layer(have, x) for x in heal.as_list(v)]
    elif kind == "point":
        v = nt._xy(v)
    elif kind == "points":
        if not isinstance(v, (list, tuple)):
            raise NeutronError("must be a list of points")
        v = [nt._xy(x) for x in v]
    elif kind in ("number", "integer"):
        f = heal.number(v, p.name)
        if kind == "integer" and f != int(f):
            raise NeutronError(f"must be a whole number, got {v!r}")
        v = int(f) if kind == "integer" or isinstance(v, int) else f
    elif kind == "boolean":
        if isinstance(v, str) and v.lower() in ("true", "yes", "on", "1", "false", "no", "off", "0"):
            v = v.lower() in ("true", "yes", "on", "1")
        elif not isinstance(v, (bool, int)):
            raise NeutronError(f"must be True or False, got {v!r}")
        v = bool(v)
    elif kind == "string":
        if isinstance(v, (dict, list, tuple)):
            raise NeutronError("must be text")
        v = str(v)
    elif kind == "path":
        nt._cache.path(str(v), nt._cache.project_dir())
        v = str(v)
    elif kind == "list":
        v = heal.as_list(v)
    elif kind == "object" and not isinstance(v, dict):
        raise NeutronError("must be a dict")
    if p.choices and v not in p.choices:
        same = [c for c in p.choices if str(c).lower() == str(v).lower()]
        if not same:
            raise unknown("value", str(v), map(str, p.choices))
        v = same[0]
    if isinstance(v, (int, float)) and not isinstance(v, bool):
        if p.min is not None and v < p.min:
            raise NeutronError(f"must be at least {p.min}, got {v}")
        if p.max is not None and v > p.max:
            raise NeutronError(f"must be at most {p.max}, got {v}")
    return v


# ------------------------------------------------------------------ Source files

def taken(name: str) -> bool:
    """Whether `nt` has a call of its own by this name."""
    from .sdk import Neutron
    return hasattr(Neutron, name)


def is_plain(v: Any) -> bool:
    """A value that can stand in a file as it prints: numbers, text, and lists or dicts of them."""
    try:
        text = repr(v)
        return len(text) <= 8000 and bool(pyast.literal_eval(text) == v)
    except (ValueError, SyntaxError, TypeError, MemoryError, RecursionError):
        return False


def check_name(name: Any) -> str:
    s = str(name)
    if not re.fullmatch(NAME, s):
        raise NeutronError(f"Recipe name {s!r} must be lower case letters, digits and _, starting with a letter")
    return s


def _parse(source: str) -> pyast.Module:
    if len(source) > MAX_SOURCE:
        raise NeutronError("The recipe is too long")
    try:
        return pyast.parse(source)
    except SyntaxError as e:
        raise NeutronError(f"Recipe line {e.lineno}: {e.msg}") from None
    except ValueError as e:
        raise NeutronError(f"Recipe: {e}") from None


def _header(tree: pyast.Module, name: str) -> tuple[dict[str, Any] | None, pyast.FunctionDef | None]:
    """The literal metadata of a source and its entry function, without running anything."""
    meta = None
    defs = [n for n in tree.body if isinstance(n, pyast.FunctionDef)]
    for n in tree.body:
        if isinstance(n, pyast.Assign) and len(n.targets) == 1 and isinstance(n.targets[0], pyast.Name) and n.targets[0].id == "RECIPE":
            meta = _literal(n.value, "RECIPE")
            if not isinstance(meta, dict):
                raise NeutronError("RECIPE must be a dict")
    entry = None
    for d in defs:
        for dec in d.decorator_list:
            call = dec if isinstance(dec, pyast.Call) else None
            target = call.func if call else dec
            if (target.id if isinstance(target, pyast.Name) else target.attr if isinstance(target, pyast.Attribute) else "") != "recipe":
                continue
            entry = d
            if call:
                meta = {**(meta or {}), **{k.arg: _literal(k.value, k.arg) for k in call.keywords if k.arg}}
                if call.args:
                    meta.setdefault("name", _literal(call.args[0], "name"))
            meta = meta or {}
    if entry is None:
        named = (meta or {}).get("entry") or name
        entry = next((d for d in defs if d.name == named), None)
        # A lone function with nothing after it is the recipe, whatever it is called.
        rest = [n for n in tree.body if not isinstance(n, (pyast.FunctionDef, pyast.Import, pyast.ImportFrom, pyast.Assign)) and not (isinstance(n, pyast.Expr) and isinstance(n.value, pyast.Constant))]
        if entry is None and len(defs) == 1 and not rest:
            entry = defs[0]
    return meta, entry


def _literal(node: pyast.expr, what: str) -> Any:
    try:
        return pyast.literal_eval(node)
    except (ValueError, TypeError):
        raise NeutronError(f"{what} in a recipe header must be a literal value") from None


def _tags(raw: Any) -> list[str]:
    return [str(t)[:40] for t in heal.as_list(raw)][:20]


def from_source(name: str, source: str, scope: str, path: Path | None = None) -> Recipe:
    tree = _parse(source)
    meta, entry = _header(tree, name)
    meta = meta or {}
    params = parse_params(meta["params"]) if "params" in meta else _params_of_def(entry) if entry else []
    summary = str(meta.get("summary") or (pyast.get_docstring(entry) if entry else "") or pyast.get_docstring(tree) or "").strip()
    return Recipe(name, " ".join(summary.split())[:300], params, _tags(meta.get("tags")), scope, source, entry=entry.name if entry else None, path=path)


def from_file(path: Path) -> list[Recipe]:
    """The recipes of a project file."""
    source = path.read_text(encoding="utf-8")
    tree = _parse(source)
    defs = [d for d in tree.body if isinstance(d, pyast.FunctionDef)]
    marked = [d for d in defs if any("recipe" in (getattr(x, "id", ""), getattr(x, "attr", "")) for x in (getattr(k, "func", k) for k in d.decorator_list))]
    header = any(isinstance(n, pyast.Assign) and any(getattr(t, "id", "") == "RECIPE" for t in n.targets) for n in tree.body)
    own = [d for d in defs if re.fullmatch(NAME, d.name) and (a := [*d.args.posonlyargs, *d.args.args]) and a[0].arg == "nt"]
    if header or marked or not own:
        return [from_source(path.stem, source, "project", path)]
    return [Recipe(d.name, " ".join((pyast.get_docstring(d) or "").split())[:300], _params_of_def(d), [], "project", source, entry=d.name, path=path, shared=len(own) > 1 or d.name != path.stem) for d in own]


def undeclared(source: str, declared: set[str]) -> list[str]:
    """Names a source reads but nothing defines: usually a parameter that was not declared."""
    table = symtable.symtable(source, "recipe", "exec")
    bound = {s.get_name() for s in table.get_symbols() if s.is_assigned() or s.is_imported() or s.is_namespace()}
    ok = bound | declared | set(GIVEN) | set(dir(builtins)) | {"result", "__name__", "__file__"}
    out: set[str] = set()

    def walk(t: symtable.SymbolTable) -> None:
        for s in t.get_symbols():
            if s.is_referenced() and s.is_global() and s.get_name() not in ok:
                out.add(s.get_name())
        for c in t.get_children():
            walk(c)
    for s in table.get_symbols():
        if s.is_referenced() and not s.is_assigned() and not s.is_imported() and not s.is_namespace() and s.get_name() not in ok:
            out.add(s.get_name())
    for c in table.get_children():
        walk(c)
    return sorted(out)


def render(rec_name: str, code: str, params: Any, summary: str, tags: Any, main: str | None = None) -> str:
    """The text of a recipe file. Code that carries its own header is kept as it is."""
    code = textwrap.dedent(code).strip("\n") + "\n"
    tree = _parse(code)
    meta, entry = _header(tree, main or rec_name)
    if meta is not None:
        if params is not None or summary or tags:
            raise NeutronError("This code already has a recipe header. Give params, summary and tags in one place.")
        return code
    head: dict[str, Any] = {"summary": " ".join(str(summary or (pyast.get_docstring(entry) if entry else "") or "").split())}
    schema = parse_params(params) if params is not None else _params_of_def(entry) if entry else []
    head["params"] = {p.name: p.spec() for p in schema}
    head["tags"] = _tags(tags)
    if main and main != rec_name:
        head["entry"] = main
    return f"RECIPE = {pprint.pformat(head, sort_dicts=False, width=110)}\n\n{code}"


# ------------------------------------------------------------------ The library of one session

BUILTINS: dict[str, Recipe] = {}


def builtin(summary: str, params: dict[str, Any] | None = None, tags: str = "", name: str | None = None, **info: Any) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Register one of Neutron's own recipes."""
    def add(fn: Callable[..., Any]) -> Callable[..., Any]:
        n = check_name(name or fn.__name__)
        BUILTINS[n] = Recipe(n, summary, parse_params(params), tags.split(), fn=fn, info=info)
        return fn
    return add


class Library:
    """The recipes one worker knows. Project files are parsed again only when they change."""

    def __init__(self, cache: safety.ProjectCache) -> None:
        self.cache = cache
        self.session: dict[str, Recipe] = {}
        self._files: dict[Path, tuple[int, int, list[Recipe] | str]] = {}
        self.version = 0
        from . import builtin_recipes as _  # noqa: F401  registers them

    def dir(self) -> Path | None:
        """The project's recipe folder, or None without a project."""
        try:
            return safety.contain(self.cache.project_dir(), f"{safety.DATA_DIR}/recipes")
        except NeutronError:
            return None

    def project(self) -> tuple[dict[str, Recipe], dict[str, str]]:
        """The project's recipes and, by file name, what is wrong with the unreadable ones."""
        good: dict[str, Recipe] = {}
        bad: dict[str, str] = {}
        d = self.dir()
        if d is None or not d.is_dir():
            return good, bad
        for p in sorted(d.glob("*.py")):
            if safety.is_link(p) or not re.fullmatch(NAME, p.stem):
                continue
            st = p.stat()
            hit = self._files.get(p)
            if hit is None or hit[:2] != (st.st_mtime_ns, st.st_size):
                parsed: list[Recipe] | str
                try:
                    parsed = from_file(p)
                except (NeutronError, OSError, UnicodeDecodeError) as e:
                    parsed = str(e)
                hit = self._files[p] = (st.st_mtime_ns, st.st_size, parsed)
                self.version += 1
            if isinstance(hit[2], str):
                bad[p.name] = hit[2]
                continue
            for r in hit[2]:
                if r.name in good:
                    bad[p.name] = f"{r.name}() is also in {good[r.name].path.name if good[r.name].path else 'another file'}, which is used"
                else:
                    good[r.name] = r
        return good, bad

    def all(self) -> dict[str, Recipe]:
        return {**BUILTINS, **self.project()[0], **self.session}

    def get(self, name: str) -> Recipe:
        have = self.all()
        rec = have.get(str(name))
        if rec is None:
            why = self.project()[1].get(f"{name}.py")
            if why:
                raise NeutronError(f"Recipe {name!r} cannot be read. {why}")
            raise unknown("recipe", str(name), have)
        return rec

    def save(self, name: str, code: str, params: Any, summary: str, tags: Any, scope: str, entry: str | None = None) -> tuple[Recipe, bool]:
        name = check_name(name)
        if name in BUILTINS:
            raise NeutronError(f"{name!r} is a built-in recipe. Choose another name.")
        if taken(name):
            raise NeutronError(f"nt.{name} is one of Neutron's own calls. Choose another name.")
        if scope not in ("project", "session"):
            raise NeutronError("scope is 'project' (kept in .neutron/recipes) or 'session'")
        text = render(name, code, params, summary, tags, entry)
        rec = from_source(name, text, scope)
        free = undeclared(text, {p.name for p in rec.params} if rec.entry is None else set())
        if free:
            raise NeutronError(f"Not defined in the recipe: {', '.join(free[:8])}. Declare them in params, e.g. params={{{free[0]!r}: 'any'}}.")
        if scope == "session":
            replaced = name in self.session
            self.session[name] = rec
            self.version += 1
            return rec, replaced
        d = self.dir()
        if d is None:
            self.cache.project_dir()  # says why there is no project
            raise NeutronError("No project to keep the recipe in")
        path = safety.contain(self.cache.project_dir(), f"{safety.DATA_DIR}/recipes/{name}.py")
        replaced = path.is_file()
        safety._private_dir(self.cache.project_dir())
        safety.atomic_write_text(path, text)
        rec.path = path
        self.session.pop(name, None)
        self.version += 1
        return rec, replaced

    def delete(self, name: str) -> str:
        rec = self.get(name)
        if rec.scope == "builtin":
            raise NeutronError(f"{name!r} is built in and cannot be deleted")
        if rec.scope == "session":
            del self.session[rec.name]
        elif rec.shared:
            raise NeutronError(f"{name!r} is one of several functions in .neutron/recipes/{rec.path.name if rec.path else ''}. Edit that file.")
        elif rec.path:
            safety.remove_file(rec.path)
        self.version += 1
        return rec.scope


def execute(rec: Recipe, args: dict[str, Any], nt: "Neutron", namespace: Callable[["Neutron"], dict[str, Any]]) -> Any:
    """Run a recipe's code with checked arguments and give back what it returns (or its `result`)."""
    if rec.fn is not None:
        return rec.fn(nt, **args)
    assert rec.source is not None
    env = namespace(nt)
    if rec.entry is None:
        env.update(args)
    code = compile(rec.source, f"<recipe {rec.name}>", "exec")
    env["recipe"] = _transparent
    exec(code, env)
    if rec.entry is None:
        return env.get("result")
    fn = env[rec.entry]
    wants = fn.__code__.co_varnames[: fn.__code__.co_argcount + fn.__code__.co_kwonlyargcount]
    return fn(nt, **args) if "nt" in wants else fn(**args)


def _transparent(*a: Any, **_: Any) -> Any:
    """`@recipe(...)` while a saved recipe runs: its header was read already."""
    return a[0] if len(a) == 1 and callable(a[0]) else (lambda fn: fn)
