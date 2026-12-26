#!/usr/bin/env python3
"""kicad_edit on several sheets of one schematic, through the root and through a sheet's own file.

  BACKPLANE_KICAD_BLOOD=<runtime> blood_sheets_e2e.py [--desktop] ROOT.kicad_sch ...

--desktop: the project's schematic is open in the Desktop editor (CLIENT_BIN, on its own Xvfb on Linux or the native macOS or Windows display) while the agent works.
Schematics are copied, never written."""
import glob, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time
from pathlib import Path

from blood_edit_e2e import ROOT, WINDOWS, Hub, check, failed, refs_in, remove_scratch, uses


def parts(sch):
    """Per sheet file, its parts: [(reference in the sheet's first use, symbol id)], for the sheets under the root."""
    out = {}
    for f, paths in uses(sch).items():
        first = {}
        for (uid, path), ref in refs_in(f.read_text()).items():
            if path in paths and re.fullmatch(r"[A-Z]+\d+", ref):
                first.setdefault(path, []).append((ref, uid))
        if first:
            out[f] = first
    return out


def field(f, uid, name):
    """A symbol's field in the saved file."""
    for block in re.split(r"\n\t(?=\(symbol\n)", f.read_text())[1:]:
        if f'\n\t\t(uuid "{uid}")' in block:
            got = re.search(rf'\(property "{name}" "([^"]*)"', block)
            return got and got.group(1)


def browser(hub, method, **params):
    """A request as the browser's editor sends it."""
    out = subprocess.run([hub.bun, ROOT / "test/kicad_embed/lib/hub_rpc.mjs", str(hub.port), hub.home / "token", json.dumps([{"m": method, "p": params, "timeout_ms": 40000}])], capture_output=True, encoding="utf-8", timeout=60)
    lines = out.stdout.splitlines()
    got = json.loads(lines[0]) if lines else {"ok": False, "error": out.stderr[-300:]}
    return {"ok": got["ok"] is True, "result": got.get("result"), "error": got.get("error")}


class Desktop:
    """The schematic's editor (document "sch"), or the board's ("pcb"). `steps`: --script steps to run once it is open."""
    def __init__(self, hub, out, sch, document="sch", steps=None, extra_env=None):
        self.pids, self.out, self.document = [], out, document
        env = dict(os.environ, HOME=str(out / "user"), XDG_RUNTIME_DIR=str(out / "run"), BACKPLANE_NO_UPDATE="1", BACKPLANE_GPUI_ASSETS=str(ROOT / "assets"), BACKPLANE_GPUI_HOLD="1", **(extra_env or {}))
        for k in ("KICAD_BLOOD_LIB", "WAYLAND_DISPLAY", "I3SOCK", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(k, None)
        if WINDOWS:
            env.update(BACKPLANE_HOME=str(hub.home), BACKPLANE_AGENTS=str(out / "agents"),
                       GPUI_DISABLE_DIRECT_COMPOSITION="1", BACKPLANE_GPUI_SIZE="1000x700",
                       USERPROFILE=str(out / "user"), APPDATA=str(out / "user/Roaming"),
                       LOCALAPPDATA=str(out / "user/Local"))
        elif sys.platform == "darwin":
            # macOS can suspend display callbacks while the test window is occluded.
            env["GPUI_TEST_OCCLUDED_FRAMES"] = "1"
        else:
            xroot = next((r for r in (Path.home() / ".local/xvfb-root", Path.home() / ".cache/xvfb-root") if (r / "usr/bin/Xvfb").exists()), None)
            xenv = dict(env, LD_LIBRARY_PATH=f"{xroot}/usr/lib/x86_64-linux-gnu") if xroot else env
            r, w = os.pipe()
            self.run([shutil.which("Xvfb") or f"{xroot}/usr/bin/Xvfb", "-displayfd", str(w), "-screen", "0", "1700x1000x24", "-nolisten", "tcp", "-noreset"], xenv, "x.log", pass_fds=(w,))
            env["DISPLAY"] = ":" + os.read(r, 9).decode().strip()
            (out / "i3.conf").write_text(f"font pango:monospace 8\ndefault_border none\nipc-socket {out}/i3.sock\n")
            self.run(["i3", "-c", out / "i3.conf"], env, "i3.log")
            # a window opened while i3 is still starting is never shown
            for _ in range(200):
                if subprocess.run(["i3-msg", "-s", out / "i3.sock", "-t", "get_version"], env=env, capture_output=True).returncode == 0:
                    break
                time.sleep(0.1)
            else:
                self.stop()
                sys.exit(f"i3 did not start: {out}")
        (out / "script.json").write_text(json.dumps([{"select": 0}, {"wait": 2000}, {"click": "rail:Board" if document == "pcb" else "rail:Schematic", "within": 20000}, {"wait": 2500}, {"click": "ui:Edit", "within": 30000}, *(steps or []), {"wait": 600000}]))
        self.run([os.environ.get("CLIENT_BIN", ROOT / "native/gpui/target/debug/backplane-gpui"), "--url", f"http://127.0.0.1:{hub.port}", "--token-file", hub.home / "token",
                  "--script", out / "script.json", "--exit-after", "600"], env, "client.log")
        if WINDOWS:
            import nt
            # Hash exactly the canonical path that GPUI uses, including the verbatim prefix.
            h = 0xcbf29ce484222325
            for byte in nt._getfinalpathname(str(sch.with_suffix(".kicad_pro"))).encode("utf-8"):
                h = ((h ^ byte) * 0x100000001b3) & 0xffffffffffffffff
            self.sock = rf"\\.\pipe\backplane-blood-{h:016x}"
            self.env = env
            try:
                for _ in range(360):
                    if self.pids[-1].poll() is not None:
                        break
                    try:
                        frame = self.ask("review.get", frame_stats_only=True).get("result") or {}
                        if frame.get("complete") and frame.get("presented", 0) > 0:
                            return
                    except (FileNotFoundError, PermissionError):
                        pass
                    time.sleep(0.5)
                raise TimeoutError(f"Desktop {document} did not open: {out}")
            except BaseException:
                self.stop()
                raise
        for _ in range(240):
            if found := glob.glob(f"{out}/run/backplane-blood/*.sock"):
                self.sock = found[0]
                time.sleep(3)
                self.env = env
                return
            time.sleep(0.25)
        self.stop()
        sys.exit(f"the Desktop editor did not start: {out}")

    def run(self, argv, env, log, **kw):
        self.pids.append(subprocess.Popen(argv, env=env, stdout=open(self.out / log, "w"), stderr=subprocess.STDOUT, start_new_session=not WINDOWS, **kw))

    def ask(self, cmd, **params):
        if WINDOWS:
            import _winapi
            _winapi.WaitNamedPipe(self.sock, 1000)
            # GPUI uses newline-delimited JSON, not multiprocessing's framed messages.
            request = json.dumps({"id": 1, "cmd": cmd, "document": self.document, "params": params})
            code = ("import sys; p=open(sys.argv[1], 'r+b', buffering=0); "
                    "p.write(sys.stdin.buffer.read()); sys.stdout.buffer.write(p.readline())")
            return json.loads(subprocess.check_output([sys.executable, "-c", code, self.sock],
                                                      input=request.encode() + b"\n", timeout=30))
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(20)
            s.connect(self.sock)
            s.sendall(json.dumps({"id": 1, "cmd": cmd, "params": params}).encode() + b"\n")
            return json.loads(s.makefile().readline())

    def picture(self, name):
        # Only capture our private X server, never the Mac user's display.
        if WINDOWS or sys.platform == "darwin":
            return
        subprocess.run(["import", "-window", "root", self.out / name], env=self.env, check=False)

    def stop(self):
        for p in reversed(self.pids):
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(10)
                except subprocess.TimeoutExpired:
                    p.kill()


def sheets(hub, i, sch, desk):
    n = sch.stem + (" (Desktop)" if desk else "")
    by_file = parts(sch)
    # two sheets under the root, a repeated one first where there is one
    kids = sorted((f for f in by_file if f != sch), key=lambda f: -len(by_file[f]))[:2]
    if len(kids) == 1 and sch in by_file:
        kids.append(sch)
    if not check(f"{n}: has two sheets with parts", len(kids) == 2, list(by_file)):
        return
    (a, b), first = kids, lambda f: next(iter(by_file[f].values()))
    (ra, ua), (rb, ub) = first(a)[0], first(b)[0]
    r = hub.edit(i, sch, {"set": ra, "fields": {"E2E": "one"}}, {"set": rb, "fields": {"E2E": "two"}})
    check(f"{n}: one edit through the root changes {ra} and {rb} on two sheets, and saves both", "error" not in r and (field(a, ua, "E2E"), field(b, ub, "E2E")) == ("one", "two"), r)
    served = r.get("served_by")
    check(f"{n}: it went to the {'Desktop' if desk else 'headless server'}", served == ("embedded" if desk else "headless"), served)
    for f, (ref, uid) in ((b, first(b)[0]), (a, first(a)[0])):
        rows = hub.edit(i, f, {"find": {"kind": "symbol", "ref": ref}})
        got = {x["ref"] for x in rows.get("results", [{}])[0].get("rows", [])}
        check(f"{n}: {f.name}, by its own path, has its parts' references in this project", ref in got, rows)
        r = hub.edit(i, f, {"set": ref, "fields": {"E2E": f"own {ref}"}})
        check(f"{n}: and {ref} is edited and saved there", "error" not in r and field(f, uid, "E2E") == f"own {ref}", r)
        if f != sch:
            holds = lambda text: sorted(p.name for p in by_file.keys() | {sch} if text in p.read_text(encoding="utf-8"))
            for where, words in ((f, f"drawn on {f.stem}"), (sch, f"drawn above {f.stem}")):
                named = {"sheet": "/"} if where == sch else {}
                r = hub.edit(i, f, {"add": [{"text": {"text": words, "at": [20, 20]}}], **named})
                check(f"{n}: a text added through {f.name} is on {where.name} alone" + (", the sheet it names" if named else ""), "error" not in r and holds(words) == [where.name], (holds(words), r))
        # the browser's editor works on the sheet's own file
        root = str(sch.parent)
        r = browser(hub, "kicad.blood.edit", root=root, path=str(f), ops=[{"set": {"ref": ref, "fields": {"E2E": "web"}}}], message="E2E")
        check(f"{n}: the browser edits {ref} on {f.name}", r["ok"] and field(f, uid, "E2E") == "web", r)
        r = browser(hub, "kicad.blood.edit", root=root, path=str(f), ops=[{"undo": True}])
        back = browser(hub, "kicad.blood.edit", root=root, path=str(f), ops=[{"save": True}])
        check(f"{n}: and undoes it", r["ok"] and back["ok"] and field(f, uid, "E2E") == f"own {ref}", (field(f, uid, "E2E"), str(r)[:200], str(back)[:200]))
        r = browser(hub, "kicad.blood.scene", root=root, path=str(f))
        check(f"{n}: and shows it", r["ok"] and r["result"].get("items") and r["result"].get("dirty") in (0, False), str({k: v for k, v in (r["result"] or {}).items() if k not in ("items", "primitives", "points", "strings")})[:300] if r["ok"] else r)
    was = a.read_text(), b.read_text()
    r = hub.edit(i, sch, {"set": ra, "fields": {"E2E": "dropped"}}, {"set": rb, "fields": {"E2E": "dropped"}}, {"set": "ZZ9999", "value": "x"})
    check(f"{n}: an edit with a mistake in it is refused", "error" in r, r)
    r = hub.edit(i, sch, {"set": rb, "fields": {"E2E_NEXT": "kept"}})
    now = field(a, ua, "E2E"), field(b, ub, "E2E")
    check(f"{n}: nothing of it is left, also after the next save", a.read_text() == was[0] and "dropped" not in now and field(b, ub, "E2E_NEXT") == "kept", (now, r))
    if desk:
        # the person opens a sheet the agent has worked on: both have the same document from then on
        got = desk.ask("open", path=str(a))
        check(f"{n}: the person opens {a.name}", "error" not in got or not got["error"], got)
        r = hub.edit(i, sch, {"set": ra, "fields": {"E2E": "after"}})
        check(f"{n}: the agent's next edit is saved", "error" not in r and field(a, ua, "E2E") == "after", r)
        log = (desk.out / "client.log").read_text()
        check(f"{n}: every open sheet is served to agents", "not served to agents" not in log, [l for l in log.splitlines() if "served" in l][:2])
        desk.picture("desktop.png")


def main():
    args = [a for a in sys.argv[1:] if a != "--desktop"]
    if not args or not os.environ.get("BACKPLANE_KICAD_BLOOD"):
        sys.exit(__doc__)
    # a time limit's TERM still stops the hub, the editor and its display
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("stopped: out of time"))
    for sch in (Path(a).resolve() for a in args):
        out = Path(tempfile.mkdtemp(prefix="bs-", dir=os.environ.get("BP_TMP")))
        d = out / sch.stem
        # macOS openrsync lacks --prune-empty-dirs. Copy only the inputs
        # needed by the hierarchy and skip symlinks outside the fixture.
        for directory, children, names in os.walk(sch.parent):
            folder = Path(directory)
            children[:] = [n for n in children if not n.startswith(".") and not n.endswith("-backups")]
            for name in names:
                source = folder / name
                if name.startswith(".") or not name.endswith((".kicad_sch", ".kicad_pro", ".kicad_sym", "lib-table")) or source.is_symlink():
                    continue
                dest = d / source.relative_to(sch.parent)
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(source, dest)
        before, hub, desk = len(failed), Hub(out, [d]), None
        try:
            desk = Desktop(hub, out, d / sch.name) if "--desktop" in sys.argv else None
            sheets(hub, 0, d / sch.name, desk)
        finally:
            if desk:
                desk.stop()
            hub.stop()
        if len(failed) == before and not desk:
            remove_scratch(out)
        else:
            print(f"kept: {out}")
    sys.exit(f"{len(failed)} failed" if failed else print("all passed"))


if __name__ == "__main__":
    main()
