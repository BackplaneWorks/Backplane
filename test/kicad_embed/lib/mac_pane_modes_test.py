#!/usr/bin/env python3
"""mac_pane_e2e.py's docs and front modes judged on any system: the script's own statements, taken from its source and run on stand-ins (the whole
script needs a Mac's screen). python3 -I test/kicad_embed/lib/mac_pane_modes_test.py"""
import ast, os, pathlib, sys, types
SRC = pathlib.Path(__file__).resolve().parent.parent / "mac_pane_e2e.py"
TREE = ast.parse(SRC.read_text(encoding="utf-8"))
fails = 0


def expect(what, got, want):
    global fails
    print(("PASS " if got == want else "FAIL ") + what + ("" if got == want else f" (got {got!r}, want {want!r})")); fails += got != want


def run(nodes, env):
    exec(compile(ast.Module(body=nodes, type_ignores=[]), str(SRC), "exec"), env)
    return env


def docs_block(n):   # the block that judges it (the script names the mode earlier too, to make the project)
    return isinstance(n, ast.If) and isinstance(n.test, ast.Compare) and "MAC_MODE" in ast.dump(n.test) and any(isinstance(c, ast.Constant) and c.value == "docs" for c in n.test.comparators) \
        and any(isinstance(c, ast.Constant) and "docs-3-answered" in str(c.value) for c in ast.walk(n))


# docs, Allow pressed: the block and the functions defined before it beside it, as the script runs them
body = next(b for n in ast.walk(TREE) for b in [getattr(n, "body", None)] if isinstance(b, list) and any(docs_block(x) for x in b))
at = next(i for i, n in enumerate(body) if docs_block(n))
checks = []
proc = types.SimpleNamespace
windows = [(7, 99, "KiCad", (0, 0, 9, 9)), (1, 10, "Backplane", (0, 0, 9, 9))]   # number, pid, owner, bounds: front to back
env = {
    "os": proc(environ={"MAC_MODE": "docs", "DOCS_ANSWER": "allow"}), "json": __import__("json"), "FAILS": [], "RES": {},
    "subprocess": proc(run=lambda *a, **k: proc(stdout="")), "time": proc(sleep=lambda s: None, time=lambda: 0.0),
    "client": proc(pid=10), "hub": proc(pid=11), "cw": windows[1], "wins": lambda: windows, "shot": lambda n: None, "click": lambda x, y: None,
    "helper": lambda what: [{"owner": "UserNotificationCenter", "bounds": [0, 0, 300, 200], "layer": 0}], "wait_for": lambda f, s, step=0.1: f(),
    "client_log": lambda: "mac-permission-prompt", "hub_log": lambda: "waiting on a macOS prompt", "check": lambda ok, what: checks.append((bool(ok), what)),
}
end = None
try: run([n for n in body[:at] if isinstance(n, ast.FunctionDef) and n.name == "kicad_frame"] + [body[at]], env)
except SystemExit as e: end = e.code
except NameError as e: end = str(e)
expect("docs, Allow: the mode runs to its end", end, 0)
expect("docs, Allow: the editor over the pane is what is judged", [ok for ok, what in checks if "Allow: the editor opens" in what], [True])

# front: the loop over REPS, with what each look at the windows found
loop = next(n for n in ast.walk(TREE) if isinstance(n, ast.For) and "REPS" in ast.dump(n.iter) and "front" in {x.id for x in ast.walk(n) if isinstance(x, ast.Name)})


def tries(looks):
    it = iter(looks)
    e = {"REPS": len(looks), "good": 0, "why": [], "act": lambda: None, "front": lambda: next(it), "check": lambda ok, what: None,
         "tab": "PCB", "fold_on": False, "got": 611, "step": "edit"}
    run([loop], e); return e["good"], len(e["why"])


behind = "Backplane's window 1 [0, 0, 9, 9] is in front over the pane [0, 0, 9, 9]"
expect("front: a try with nothing wrong is good", tries([[], [], []]), (3, 0))
expect("front: a try with Backplane over KiCad is not good", tries([[], [behind], []]), (2, 1))
expect("front: KiCad off the pane every time is never good", tries([["KiCad's window [1] is not at the pane [2]"]] * 3), (0, 3))
try: tries([["another app's window 5 is in front over the pane"]]); stopped = False
except SystemExit: stopped = True
expect("front: another app's window over the pane stops the run", stopped, True)

# saving before Cmd+W waits for KiCad to say the document is saved: no condition that is true whatever happens
always = [n.lineno for n in ast.walk(TREE) if isinstance(n, ast.Call) and getattr(n.func, "id", "") == "wait_for" and n.args and isinstance(n.args[0], ast.Lambda)
          and isinstance(n.args[0].body, ast.BoolOp) and isinstance(n.args[0].body.op, ast.Or) and any(isinstance(v, ast.Constant) and v.value for v in n.args[0].body.values)]
expect("no wait_for waits for what is always true", always, [])
sys.exit(1 if fails else 0)
