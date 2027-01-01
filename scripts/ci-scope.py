#!/usr/bin/env python3
"""How much of the hub's and the window's tests a change needs before it merges (docs/ci.md, "Only what the change needs").

scripts/ci-plan.py decides which stacks a change touches; this reads the change itself and narrows three things, and only when it is sure:
  crates     what a stack is built from: its directory, and what its build and tests read outside it (scripts/hub-outside-files.py), without a crate it only
             has as an optional dependency. A change inside one small crate that the hub does not link runs that crate's tests, not the hub's
  quiet      Rust files whose change is comments, blank lines or indentation alone: they count as not changed, so nothing is built for them
  systems    the systems whose own code changed. Linux always tests a changed stack; macOS and Windows are added before the merge only for code that is theirs:
             a path that says so, a manifest or build script, or changed lines that name the system or stand in an item or block that does
  hub tests  a nextest filter. The hub is one crate whose modules depend on one another in one cycle (48 of 61 reach every other), so a change of product code
             runs every hub test on Linux. A change of test files alone runs the tests of their modules, and of whoever uses their helpers.
             On macOS and Windows, which are slow and few, a change inside modules runs those modules' tests; anything wider runs all of them
What this leaves out runs on main after the merge: main's run tests everything on every system. A file that cannot be read or judged counts as changed in
every way.

    scripts/ci-scope.py BASE HEAD [--json]     what it says about a change
    scripts/ci-scope.py BASE HEAD --gate       the same for scripts/land-gate.sh, a line each: `quiet PATH`; `unread CRATE DIR`, a directory CRATE names and
                                               does not link; `host ARGS`, what to give `cargo test --locked --offline` in place of the whole suite
"""
import importlib.util
import json
from pathlib import Path
import re
import subprocess
import sys

MACOS, WINDOWS = "macos", "windows"
BOTH = frozenset((MACOS, WINDOWS))
# a manifest, a lock file, a build script: what is compiled differs by system
BUILD = re.compile(r"^native/.*(^|/)(Cargo\.(toml|lock)|build\.rs|\.cargo/.*|.*\.(c|cc|cpp|h|hpp|m|mm|rc|cmake)|CMakeLists\.txt)$")
PATHS = {WINDOWS: re.compile(r"(^|[/_.-])(win|windows|win32|winres|winvm|conpty|msvc|wsl)([/_.0-9-]|$)|\.ps1$|\.(iss|nsi|manifest)$", re.I),
         MACOS: re.compile(r"(^|[/_.-])(mac|macos|darwin|osx|apple|metal|cocoa)([/_.0-9-]|$)|\.(plist|entitlements)$", re.I)}
WORDS = {WINDOWS: re.compile(r"\bcfg!?\(.*\bwindows\b|\bnot\(unix\)|target_os\s*=\s*\"windows\"|\bwindows(_sys)?::|std::os::windows|\bwin32|CREATE_NO_WINDOW|conpty|powershell|\\\\\?\\", re.I),
         MACOS: re.compile(r"target_os\s*=\s*\"macos\"|target_vendor\s*=\s*\"apple\"|std::os::macos|\bosascript\b|\blaunchctl\b|/usr/bin/open\b|\bcocoa\b|\bobjc2?\b|\bkqueue\b")}
# "not this system" is everybody else's code too, and so is what stands beside `if cfg!(target_os = "linux")`. An item under #[cfg(target_os = "linux")] is not:
# no other system compiles it. Nor is cfg(unix): Linux runs it, and always does
ANY_CFG = re.compile(r"not\((any\(.*)?target_(os|family)|target_family|cfg!\(.*target_os\s*=\s*\"linux\"")
HUB = "native/host/src/"
HOST, WINDOW = "native/host", "native/gpui"
# prose: nothing is built for it, though a few tests read some of it (main's run does). One that is gone may be one a source includes
PROSE = re.compile(r"^docs/.*\.md$")
# tests that read the sources of the whole workspace: with every hub run, whatever its filter
RULES = "package(bp-plat)"


def git(*args):
    return subprocess.run(("git", *args), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True, timeout=120).stdout.decode("utf-8", "surrogateescape")


_TOKEN = re.compile(r"""
    (?P<line>//[^\n]*) | (?P<block>/\*) | (?P<raw>\b(?:b|c)?r(?P<h>\#*)") | (?P<str>(?:\b[bc])?"(?:\\.|[^"\\])*")
  | (?P<char>(?:\bb)?'(?:\\(?:x[0-9A-Fa-f]{2}|u\{[^}]*\}|.)|[^'\\\n])') | (?P<ws>\s+) | (?P<word>\w+) | (?P<other>.)""", re.X | re.S)


def code(text):
    """A Rust source without its comments, blank space and indentation: a list of tokens. ValueError when it does not end cleanly."""
    out, at = [], 0
    while at < len(text):
        m = _TOKEN.match(text, at)
        kind, at = m.lastgroup, m.end()
        if kind == "line" or kind == "ws":
            continue
        if kind == "block":
            depth = 1
            while depth:
                n = re.compile(r"/\*|\*/").search(text, at)
                if not n:
                    raise ValueError("a comment without an end")
                depth += 1 if n.group() == "/*" else -1
                at = n.end()
            continue
        if m.group("raw"):
            end = text.find('"' + m.group("h"), at)
            if end < 0:
                raise ValueError("a raw string without an end")
            at = end + 1 + len(m.group("h"))
            out.append(text[m.start():at])
            continue
        out.append(m.group())
        if m.group() == '"':
            raise ValueError("a string without an end")
    return out


def quiet(path, before, after):
    """Only comments, blank lines or indentation changed in this Rust file."""
    if not path.endswith(".rs") or before is None or after is None:
        return False
    try:
        return code(before) == code(after)
    except ValueError:
        return False


def around(text, spans):
    """These lines (first, count) of a source, with the header line of every block around them, and the attributes right above a header or a line."""
    lines, keep = text.split("\n"), set()
    depth = [len(x) - len(x.lstrip()) if x.strip() else None for x in lines]
    for first, count in spans:
        keep.update(range(first - 1, first - 1 + count))
        at = first - 1 if count else first   # nothing of it is left here: the place between two lines
        here = min((d for d in depth[at:at + max(count, 1)] if d is not None), default=0)
        for i in range(min(at, len(lines)) - 1, -1, -1):
            if depth[i] is None:
                continue
            attribute = lines[i].lstrip().startswith("#[")
            if depth[i] < here or (attribute and depth[i] == here and i + 1 in keep):
                keep.add(i)
                # `} else {`: the branches before it, at the same depth, say which system this one is
                here = min(here, depth[i]) + (1 if lines[i].lstrip().startswith("}") else 0)
            if here == 0 and not attribute and not (i and lines[i - 1].lstrip().startswith("#[")):
                break
    return "\n".join(lines[i] for i in sorted(keep) if 0 <= i < len(lines))


def systems(path, context):
    """The systems besides Linux whose own code this is. context: around() of the change, or None when it is not known."""
    if BUILD.search(path):
        return BOTH
    found = {s for s in BOTH if PATHS[s].search(path)}
    if path.endswith(".rs"):
        if context is None or ANY_CFG.search(context):
            return BOTH
        found |= {s for s in BOTH if WORDS[s].search(context)}
    return frozenset(found)


def outside(root, crate):
    """What a crate's build and tests read outside its directory, or None when that cannot be told."""
    spec = importlib.util.spec_from_file_location("hub_outside_files", Path(root, "scripts/hub-outside-files.py"))
    mod = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(mod)
        found, missing = mod.outside_files(str(root), crate)
    except Exception:  # noqa: BLE001  whatever stops it, the answer is "not known"
        return None
    return None if missing else found


def linked(root):
    """{crate directory: the directories of this repository's crates it is built with} for the hub's workspace and the window. An optional dependency no
    default feature turns on is left out: no build or test of ours has it. Raises when a manifest cannot be read."""
    import tomllib   # here: a Python without it (before 3.11) narrows nothing by crate and does the rest
    out = {}
    for manifest in [*Path(root, HOST, "crates").glob("*/Cargo.toml"), Path(root, HOST, "Cargo.toml"), Path(root, WINDOW, "Cargo.toml")]:
        m = tomllib.loads(manifest.read_text(encoding="utf-8"))
        features, on, todo = m.get("features", {}), set(), ["default"]
        while todo:
            f = todo.pop()
            if f not in on:
                on.add(f)
                todo += features.get(f, [])
        on |= {f.split("/")[0].removeprefix("dep:") for f in on if not f.partition("/")[0].endswith("?")}
        deps = set()
        for table in [m, *m.get("target", {}).values()]:
            for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
                for name, d in table.get(kind, {}).items():
                    if isinstance(d, dict) and "path" in d and (not d.get("optional") or name in on):
                        deps.add(str(Path(manifest.parent, d["path"]).resolve().relative_to(Path(root).resolve())))
        out[str(manifest.parent.relative_to(root))] = deps
    return out


def reaches(links, crates):
    """The crates built with one of these, themselves included."""
    found = set(crates)
    while True:
        more = {c for c, deps in links.items() if deps & found} - found
        if not more:
            return found
        found |= more


def crate_of(path):
    """The directory of the small crate (native/host/crates/NAME) a file belongs to, or None."""
    m = re.match(r"native/host/crates/[^/]+(?=/)", path)
    return m and m.group()


def module(path):
    """The hub's top module a file under native/host/src belongs to; None for main.rs, src/bin and what is elsewhere."""
    if not path.startswith(HUB) or not path.endswith(".rs"):
        return None
    top = path[len(HUB):].split("/")[0]
    top = top[:-3] if top.endswith(".rs") else top
    return None if top in ("main", "bin") or not re.fullmatch(r"\w+", top) else top


def is_test(path):
    name = path[len(HUB):] if path.startswith(HUB) else ""
    return bool(re.search(r"(^|/)tests/|(^|/|_)tests?\.rs$|_e2e\.rs$", name))


def hub_filter(paths, users, tests_only):
    """A nextest filter for these changed files, or "" for every test. paths: the changed files that count; users(module): the other modules whose sources
    name that module's tests. tests_only: the narrower rule of Linux (test files alone); otherwise whole modules will do."""
    mods = set()
    for p in paths:
        if not p.startswith("native/host/"):
            return ""   # an asset, a skill, a workflow: what it reaches is not known here
        m = module(p)
        if m is None or (tests_only and not is_test(p)):
            return ""
        mods.add(m)
    if not mods:
        return ""
    for m in list(mods):
        mods |= users(m)
    return " | ".join([RULES] + ["(package(backplane-hub) & test(/^%s::/))" % m for m in sorted(mods)])


class Change:
    """A change read from git. Every read that fails makes the answer wider."""

    def __init__(self, base, head, paths):
        self.base, self.head, self.paths = base, head, paths
        self.rust = [p for p in paths if p.endswith(".rs") and p.startswith("native/")]
        self._context = None
        self.context("")   # first: in a clone without blobs this one diff fetches every changed file at once
        self.quiet = {p for p in self.rust if self._quiet(p)} | {p for p in paths if PROSE.match(p) and self._show(head, p) is not None}
        self.counted = [p for p in paths if p not in self.quiet]

        self.root = Path(git("rev-parse", "--show-toplevel").strip())
        try:
            self.links = linked(self.root)
        except Exception:  # noqa: BLE001
            self.links = None
        self._reads = {}

    def unread(self, crate):
        """The small crates that are not built into this one, whatever its manifest names."""
        return set() if self.links is None else {c for c in self.links if c.startswith(HOST + "/crates/") and crate not in reaches(self.links, {c})}

    def reads(self, crate):
        """Of the change, what this crate is built from or its tests read."""
        if crate not in self._reads:
            out = outside(self.root, crate)
            out = None if out is None else [o for o in out if o not in self.unread(crate)]
            self._reads[crate] = [p for p in self.counted if out is None or p.startswith(crate + "/") or any(p == o or p.startswith(o + "/") for o in out)
                                  or (crate == HOST and p.startswith(("skills/", "assets/")))]   # as scripts/ci-plan.py has it
        return self._reads[crate]

    def small(self):
        """The packages to test when the whole change to the hub's workspace is inside small crates the hub is not built with, else None."""
        crates = {crate_of(p) for p in self.reads(HOST)}
        if not crates or None in crates or any(BUILD.search(p) for p in self.reads(HOST)) or not crates <= self.unread(HOST):
            return None
        return sorted({c.rsplit("/", 1)[1] for c in reaches(self.links, crates) if crate_of(c + "/")} | {"bp-plat"})

    def _show(self, rev, path):
        try:
            return git("show", "%s:%s" % (rev, path))
        except (subprocess.SubprocessError, OSError):
            return None

    def _quiet(self, path):
        return quiet(path, self._show(self.base, path), self._show(self.head, path))

    def context(self, path):
        """The changed lines of a Rust file, old and new, each with the headers of the blocks around it and their attributes; None when not known."""
        if self._context is None:
            self._context = {}
            try:
                text = git("-c", "core.quotepath=off", "diff", "--no-renames", "--no-color", "--no-ext-diff", "-U0", self.base, self.head, "--", *self.rust) if self.rust else ""
                for part in re.split(r"(?m)^diff --git ", text)[1:]:
                    name = part.split("\n", 1)[0]
                    for p in self.rust:
                        if name == "a/%s b/%s" % (p, p):
                            hunks = re.findall(r"(?m)^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", part)
                            old, new = self._show(self.base, p), self._show(self.head, p)
                            self._context[p] = "\n".join(around(t, [(int(h[i]), int(h[i + 1] or 1)) for h in hunks]) for t, i in ((old, 0), (new, 2)) if t is not None)
            except (subprocess.SubprocessError, OSError):
                pass
        return self._context.get(path)

    def systems(self, under):
        """macOS and Windows, when code of theirs changed under one of these directories."""
        found = set()
        for p in self.counted:
            if p.startswith(tuple(under)):
                found |= systems(p, self.context(p))
        return found

    def users(self, mod):
        """The other top modules whose sources name crate::MOD::...test..."""
        try:
            hits = git("grep", "-lE", r"crate::%s::([a-z_0-9]+::)*[a-z_0-9]*test" % mod, self.head, "--", HUB)
        except subprocess.CalledProcessError as e:
            if e.returncode == 1:
                return set()
            raise
        return {m for m in (module(h.split(":", 1)[1]) for h in hits.splitlines()) if m and m != mod}

    def hub(self, tests_only):
        """The nextest filter for the hub's tests; "" for all of them."""
        try:
            small = self.small()
            if small:
                return " | ".join("package(%s)" % p for p in small)
            return hub_filter(self.reads(HOST), self.users, tests_only)
        except (subprocess.SubprocessError, OSError):
            return ""

    def gate(self):
        """What scripts/land-gate.sh asks."""
        yield from ("quiet\t" + p for p in sorted(self.quiet))
        yield from ("unread\t%s\t%s" % (c, d) for c in ("host", "gpui") for d in sorted(self.unread("native/" + c)))
        small, only = self.small(), self.hub(True)
        if small:
            yield "host\t" + " ".join("-p " + p for p in small)
        elif only:   # libtest takes parts of names, not a filter: every test whose path names one of these modules
            yield "host\t-- " + " ".join(["plat::tests::", *(m + "::" for m in re.findall(r"/\^(\w+)::/", only))])


def main():
    base, head = sys.argv[1:3]
    paths = [p for p in git("-c", "core.quotepath=off", "diff", "--no-renames", "--name-only", base, head).splitlines() if p]
    c = Change(base, head, paths)
    if "--gate" in sys.argv:
        print("\n".join(c.gate()))
        return
    say = {"changed": len(paths), "nothing_to_build": sorted(c.quiet), "hub_reads": len(c.reads(HOST)), "window_reads": len(c.reads(WINDOW)),
           "hub_systems": sorted(c.systems([HOST + "/"])), "window_systems": sorted(c.systems([WINDOW + "/"])),
           "hub_linux": c.hub(True) or "all", "hub_elsewhere": c.hub(False) or "all"}
    print(json.dumps(say, indent=None if "--json" in sys.argv else 2))


if __name__ == "__main__":
    main()
