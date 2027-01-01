#!/usr/bin/env python3
"""scripts/ci-scope.py: what a change is narrowed to, and that anything it cannot judge is tested in full."""
import importlib.util
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
ROOT = pathlib.Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("ci_scope", ROOT / "scripts/ci-scope.py")
scope = importlib.util.module_from_spec(spec)
spec.loader.exec_module(scope)

A = """// a file
pub fn plain() -> u32 {
    let s = "// not a comment"; /* one /* nested */ */
    if cfg!(windows) {
        other(1);
    }
    shared(2);
    r#"raw " // text"#.len() as u32
}

#[cfg(target_os = "macos")]
#[inline]
pub fn dock() {
    let a = 1;
    {
        badge(a);
    }
}

#[cfg(unix)]
mod sock {
    fn open() { bind(0); }
}
"""

BASE = {"scripts/hub-outside-files.py": (ROOT / "scripts/hub-outside-files.py").read_text(),
        "native/host/Cargo.toml": '[dependencies]\nbp-md = { path = "crates/bp-md" }\nbp-prof = { path = "crates/bp-prof", optional = true }\n[features]\ndefault = ["a"]\na = []\ndev = ["dep:bp-prof"]\n',
        "native/gpui/Cargo.toml": '[dependencies]\nbp-prof = { path = "../host/crates/bp-prof", optional = true }\n',
        "native/host/crates/bp-md/Cargo.toml": '[package]\nname = "bp-md"\n', "native/host/crates/bp-prof/Cargo.toml": '[package]\nname = "bp-prof"\n',
        "native/host/crates/on-prof/Cargo.toml": '[package]\nname = "on-prof"\n[target.\'cfg(unix)\'.dev-dependencies]\nbp-prof = { path = "../bp-prof" }\n'}


class Repo(unittest.TestCase):
    """A real repository with one change in it."""

    def change(self, files):
        """files: {path: (before, after)}; None: the file is not there."""
        with tempfile.TemporaryDirectory(prefix="ci-scope-") as d:
            env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t", "GIT_CONFIG_GLOBAL": os.devnull}
            run = lambda *a: subprocess.run(("git", "-C", d, *a), check=True, capture_output=True, env=env)   # noqa: E731
            run("init", "-q")
            for name, text in BASE.items():   # what says which crate is built from what; files may replace any of it
                files.setdefault(name, (text, text))
            for side in (0, 1):
                for path, texts in files.items():
                    p = pathlib.Path(d, path)
                    p.parent.mkdir(parents=True, exist_ok=True)
                    if texts[side] is None:
                        p.unlink(missing_ok=True)
                    else:
                        p.write_text(texts[side])
                run("add", "-A")
                run("commit", "-q", "--allow-empty", "-m", "x")
            was = os.getcwd()
            try:
                os.chdir(d)
                c = scope.Change("HEAD^", "HEAD", [f for f, (a, b) in files.items() if a != b])
                return {"gate": list(c.gate()), "window": c.reads("native/gpui"), "quiet": c.quiet, "systems": c.systems(["native/host/"]), "linux": c.hub(True), "elsewhere": c.hub(False)}
            finally:
                os.chdir(was)

    def host(self, before, after, name="native/host/src/files/a.rs"):
        return self.change({name: (before, after)})

    def test_comments_build_nothing(self):
        for after in (A.replace("// a file", "// another"), A.replace("/* one /* nested */ */", ""), A.replace("    let a = 1;", "\n        let a = 1;  // why")):
            self.assertEqual(self.host(A, after)["quiet"], {"native/host/src/files/a.rs"}, after)
        for after in (A.replace("// not a comment", "// still a string"), A.replace('// text"#', '// words"#'), A.replace("shared(2)", "shared(3)"), None, A + '"', A + "/*"):
            self.assertEqual(self.host(A, after)["quiet"], set(), after)

    def test_systems(self):
        none, both = set(), set(scope.BOTH)
        beside = 'fn a() {\n    if cfg!(target_os = "linux") {\n        b(1);\n    } else {\n        b(2);\n    }\n}\n'
        self.assertEqual(self.host(beside, beside.replace("b(2)", "b(3)"))["systems"], both)
        only = '#[cfg(target_os = "linux")]\nmod t {\n    fn a() { b(1); }\n}\n'   # nobody else compiles it
        self.assertEqual(self.host(only, only.replace("b(1)", "b(2)"))["systems"], none)
        for after, want in ((A.replace("shared(2)", "shared(3)"), none), (A.replace("other(1)", "other(2)"), {"windows"}), (A.replace("badge(a)", "badge(0)"), {"macos"}),
                            (A.replace("    let a = 1;\n", ""), {"macos"}), (A.replace("bind(0)", "bind(1)"), none), (A + '#[cfg(target_os = "windows")]\nfn w() {}\n', {"windows"}),
                            (A + '#[cfg(not(target_os = "linux"))]\nfn w() {}\n', both), (A.replace("#[inline]\n", ""), {"macos"})):
            self.assertEqual(self.host(A, after)["systems"], want, after)
        self.assertEqual(self.host("fn a() {}\n", "fn b() {}\n", "native/host/crates/bp-plat/src/plat/windows.rs")["systems"], {"windows"})
        self.assertEqual(self.host("fn a() {}\n", "fn b() {}\n", "native/host/src/tray/macos.rs")["systems"], {"macos"})
        for p in ("native/host/Cargo.toml", "native/host/Cargo.lock", "native/host/build.rs", "native/host/crates/bp-md/Cargo.toml"):
            self.assertEqual(self.host("a\n", "b\n", p)["systems"], both, p)

    def test_hub_tests(self):
        src = "native/host/src/"
        new = ("fn a() {}\n", "fn b() {}\n")
        got = self.change({src + "files/a.rs": new})
        self.assertEqual(got["linux"], "")
        self.assertIn("test(/^files::/)", got["elsewhere"])
        self.assertIn("package(bp-plat)", got["elsewhere"])
        # test files alone: their modules, and a module that uses their helpers
        got = self.change({src + "files/tests.rs": new, src + "net/x.rs": ("use crate::files::tests::home;\n",) * 2, src + "term/x.rs": ("use crate::files::open;\n",) * 2})
        self.assertIn("test(/^files::/)", got["linux"])
        self.assertIn("test(/^net::/)", got["linux"])
        self.assertNotIn("term", got["linux"])
        # anything wider: all
        for p in (src + "main.rs", src + "bin/bp-sh.rs", "native/host/crates/bp-md/src/lib.rs", "native/host/Cargo.toml", "skills/x/SKILL.md", "assets/a.svg"):
            got = self.change({p: new, src + "files/tests.rs": new})
            self.assertEqual((got["linux"], got["elsewhere"]), ("", ""), p)

    def test_a_crate_the_hub_does_not_link(self):
        new = ("fn a() {}\n", "fn b() {}\n")
        prof = "native/host/crates/bp-prof/src/lib.rs"
        got = self.change({prof: new})
        self.assertEqual(got["linux"], "package(bp-plat) | package(bp-prof) | package(on-prof)")   # itself, and the crate that is built with it
        self.assertIn("host\t-p bp-plat -p bp-prof -p on-prof", got["gate"])
        self.assertIn("unread\tgpui\tnative/host/crates/bp-prof", got["gate"])
        self.assertEqual(got["window"], [])
        # with a file of the hub's, or a manifest, or turned on by default: everything
        host = BASE["native/host/Cargo.toml"]
        for more in ({"native/host/src/a.rs": new}, {"native/host/crates/bp-prof/Cargo.toml": ('[package]\nname = "bp-prof"\n', '[package]\nname = "bp-prof"\nedition = "2021"\n')},
                     {"native/host/Cargo.toml": (host.replace("a = []", 'a = ["dev"]'),) * 2}, {"native/host/Cargo.toml": (host.replace("a = []", 'a = ["bp-prof/x"]'),) * 2},
                     {"native/host/Cargo.toml": ("not a manifest",) * 2}):
            got = self.change({prof: new, **more})
            self.assertEqual(got["linux"], "", more)
            self.assertFalse([x for x in got["gate"] if x.startswith("host")], more)

    def test_prose(self):
        got = self.change({"docs/a.md": ("a\n", "b\n"), "native/host/src/a.rs": ('const A: &str = include_str!("../../../docs/a.md");\n',) * 2})
        self.assertEqual((got["quiet"], got["gate"][0]), ({"docs/a.md"}, "quiet\tdocs/a.md"))
        self.assertEqual(self.change({"docs/a.md": ("a\n", None)})["quiet"], set())   # a source may include it
        self.assertEqual(self.change({"deploy/skills/a.md": ("a\n", "b\n")})["quiet"], set())

    def test_the_gate_names_modules(self):
        got = self.change({"native/host/src/files/tests.rs": ("fn a() {}\n", "fn b() {}\n")})
        self.assertIn("host\t-- plat::tests:: files::", got["gate"])

    def test_the_real_manifests(self):
        links = scope.linked(ROOT)
        crates = {c for c in links if "/crates/" in c}
        self.assertTrue(crates and set().union(*links.values()) - {"native/host/vendor/ed25519-compact"} <= set(links), links)
        self.assertEqual({c for c in crates if "native/host" not in scope.reaches(links, {c})}, {"native/host/crates/bp-prof"})
        self.assertIn("native/gpui", scope.reaches(links, {"native/host/crates/bp-plat"}))

    def test_helpers_used_elsewhere(self):
        self.assertEqual(scope.hub_filter(["native/host/src/files/tests.rs"], lambda m: {"net"}, True),
                         "package(bp-plat) | (package(backplane-hub) & test(/^files::/)) | (package(backplane-hub) & test(/^net::/))")

    def test_what_cannot_be_read_is_everything(self):
        c = scope.Change("no-such-commit", "nor-this", ["native/host/src/files/a.rs"])
        self.assertEqual(c.quiet, set())
        self.assertEqual(c.systems(["native/host/"]), set(scope.BOTH))
        self.assertEqual((c.hub(True), c.hub(False)), ("", ""))


if __name__ == "__main__":
    unittest.main()
