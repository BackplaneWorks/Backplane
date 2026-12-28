#!/usr/bin/env python3
"""kicad_edit through a live hub on Blood: zones, texts, shapes and moved footprints on boards, and sheets used more than once in schematics.

  BACKPLANE_KICAD_BLOOD=<runtime> blood_edit_e2e.py BOARD.kicad_pcb ...

Boards are copied, never written; several boards can run at once, each in its own process. The hub (HUB_BIN, default the debug build) has a temporary home and only the stand-in agent."""
import json, math, os, re, shutil, signal, socket, stat, subprocess, sys, tempfile, time
from collections import Counter
from pathlib import Path

WINDOWS = os.name == "nt"
ROOT = Path(__file__).resolve().parents[2]
CALL = r"""
import fs from 'node:fs';
const [port, home, thread, said, args] = process.argv.slice(2);
const open = () => new Promise((ok) => {
  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?data=1&enc=json`, { headers: { Authorization: 'Bearer ' + fs.readFileSync(home + '/token', 'utf8').trim() } });
  ws.onopen = () => ok(ws); ws.onerror = () => ok(null);
});
// the hub listens a moment before it takes clients
let ws = null;
for (const end = Date.now() + 20000; !ws && Date.now() < end;) { ws = await open(); if (!ws) await Bun.sleep(100) }
if (!ws) throw Error('no connection');
// the stand-in's posted reply is cut short: its log has the whole answer
const answers = () => fs.existsSync(said) ? fs.readFileSync(said, 'utf8').split('\n').filter((l) => l.startsWith('MCPCALL kicad_edit ')) : [];
const before = answers().length;
const log = () => fs.readFileSync(home + '/events.jsonl', 'utf8').split('\n').filter(Boolean);
const from = log().length;
ws.send(JSON.stringify({ id: 1, m: 'message.send', p: { thread, text: 'mode:stream mcpcall:' + JSON.stringify({ name: 'kicad_edit', arguments: JSON.parse(args) }) } }));
for (const end = Date.now() + 90000; Date.now() < end; await Bun.sleep(50)) {
  let done = false, failure = '';
  for (const l of log().slice(from)) {
    let e; try { e = JSON.parse(l) } catch { continue }
    if (e.thread !== thread) continue;
    if (e.$ === 'ActivityLogged' && e.tone === 'error') failure = e.summary;
    if (e.$ === 'TurnChanged' && ['failed', 'cancelled'].includes(e.state)) {
      console.log(JSON.stringify({error:failure || e.state})); process.exit(1);
    }
    if (e.$ === 'TurnChanged' && ['completed', 'failed', 'cancelled'].includes(e.state)) done = true;
  }
  const got = answers()[before];
  if (got && done) { console.log(got.slice(19)); process.exit(0) }
}
console.log('{"error":"no answer in 90 s"}'); process.exit(1);
"""


def remove_scratch(out):
    def retry_git_object(func, path, exc_info):
        # Git makes loose objects read-only on Windows. Only retry unlinking
        # regular files under the temporary project's own object store.
        p = Path(path)
        if (not WINDOWS or func is not os.unlink or not isinstance(exc_info[1], PermissionError)
                or "/.git/objects/" not in ("/" + p.relative_to(out).as_posix())
                or not stat.S_ISREG(p.lstat().st_mode)):
            raise exc_info[1]
        p.chmod(stat.S_IWRITE)
        func(path)

    # On Windows an unlinked Git object can still be pending deletion when
    # rmtree removes its parent. Rescan only for that transient cleanup error.
    for attempt in range(5):
        try:
            return shutil.rmtree(out, onerror=retry_git_object)
        except OSError as err:
            if (not WINDOWS or getattr(err, "winerror", None) != 145 or attempt == 4
                    or not err.filename or "/.git/objects/" not in
                    ("/" + Path(err.filename).relative_to(out).as_posix() + "/")):
                raise
            time.sleep(0.05 * 2**attempt)


def refs_in(text):
    """{(symbol id, sheet path): reference} as KiCad reads a sheet file."""
    out = {}
    for block in re.split(r"\n\t(?=\(symbol\n)", text)[1:]:
        uid = re.search(r'\n\t\t\(uuid "([^"]+)"', block)
        for path, ref in re.findall(r'\(path "([^"]+)"\s*\(reference "([^"]+)"', block):
            out[uid.group(1), path] = ref
    return out


def uses(sch):
    """{sheet file: {its paths of sheet ids}} under a root schematic."""
    out = {}

    def walk(f, path):
        out.setdefault(f, set()).add(path)
        for block in re.split(r"\n\t(?=\(sheet\n)", f.read_text(encoding="utf-8"))[1:]:
            uid, name = re.search(r'\n\t\t\(uuid "([^"]+)"', block), re.search(r'"Sheet ?file" "([^"]+)"', block)
            if (sub := (f.parent / name.group(1)).resolve()).is_file():
                walk(sub, f"{path}/{uid.group(1)}")

    walk(sch, "/" + re.search(r'\n\t\(uuid "([^"]+)"', sch.read_text(encoding="utf-8")).group(1))
    return out


class Hub:
    def __init__(self, out, dirs, **more_env):
        self.out, self.home = out, out / "hub"
        for d in ("hub", "agents", "user", "run"):
            (out / d).mkdir(mode=0o700)
        now = int(time.time() * 1000)
        with open(self.home / "events.jsonl", "w") as f:
            for i, d in enumerate(dirs):
                print(json.dumps({"$": "ProjectCreated", "id": f"p{i}", "title": d.name, "root": str(d), "at": now}), file=f)
                print(json.dumps({"$": "ThreadCreated", "id": f"t{i}", "project": f"p{i}", "title": d.name, "env": "local", "branch": "",
                                  "worktree": "", "provider": "claude", "model": "", "at": now + 1}), file=f)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.bun = shutil.which("bun") or str(Path.home() / ".bun/bin/bun")
        if WINDOWS:
            # Avoid cmd.exe quoting and command length limits for the stand-in prompt.
            subprocess.run([self.bun, "build", "--compile", ROOT / "test/tools/claude_standin.ts",
                            "--outfile", out / "agents/claude.exe"], check=True)
        else:
            standin = out / "agents/claude"
            standin.write_text(f'#!/bin/sh\nexport BP_STANDIN_MCPCALL_MAX=4000000 FAKE_LOG="{out}/said.log"\nexec "{self.bun}" "{ROOT}/test/tools/claude_standin.ts" "$@"\n')
            standin.chmod(0o700)
        (out / "call.mjs").write_text(CALL)
        env = {k: v for k, v in os.environ.items() if k in ("LANG", "TMPDIR", "BP_TMP", "BACKPLANE_KICAD_BLOOD", "KICAD_BLOOD_LIB")}
        # no KiCad shim or CLI of this machine's on PATH: Blood is what answers
        env.update(PATH=f"/usr/bin:/bin:{Path(self.bun).parent}", BACKPLANE_NO_UPDATE="1", BACKPLANE_VAULT_KEYRING="file", BACKPLANE_ORDER_SERVER="http://127.0.0.1:9",
                   HOME=str(out / "user"), XDG_RUNTIME_DIR=str(out / "run"), BACKPLANE_AGENTS=str(out / "agents"))
        if WINDOWS:
            for key in ("SYSTEMROOT", "WINDIR", "COMSPEC", "TEMP", "TMP", "PATHEXT", "SYSTEMDRIVE"):
                if key in os.environ:
                    env[key] = os.environ[key]
            git = shutil.which("git.exe")
            if not git:
                sys.exit("Windows hub snapshots require Git on PATH")
            user = out / "user"
            env.update(USERPROFILE=str(user), APPDATA=str(user / "Roaming"), LOCALAPPDATA=str(user / "Local"),
                       PATH=os.pathsep.join([str(Path(env["SYSTEMROOT"]) / "System32"), str(Path(self.bun).parent), str(Path(git).parent)]),
                       BP_STANDIN_MCPCALL_MAX="4000000", FAKE_LOG=str(out / "said.log"))
            if shutil.which("kicad-cli.exe", path=env["PATH"]):
                sys.exit("Unexpected stock KiCad on the test PATH")
        env.update(more_env)
        binary = os.environ.get("HUB_BIN", ROOT / "native/host/target/debug/backplane-hub")
        self.log = open(out / "hub.log", "w")
        self.proc = subprocess.Popen([binary, "--home", self.home, "--host", "127.0.0.1", "--port", str(self.port), "--no-tailscale", "--foreground"],
                                     env=env, stdout=self.log, stderr=self.log, start_new_session=not WINDOWS)
        for _ in range(200):
            if self.proc.poll() is not None:
                break
            try:
                socket.create_connection(("127.0.0.1", self.port), 0.2).close()
                if (self.home / "token").exists():
                    return
            except OSError:
                pass
            time.sleep(0.05)
        self.stop()
        sys.exit(f"the hub did not start: {(out / 'hub.log').read_text(encoding='utf-8', errors='replace')[-1500:]}")

    def edit(self, i, path, *ops, **more):
        """The answer's text as JSON, or {"error": why}."""
        r = subprocess.run([self.bun, self.out / "call.mjs", str(self.port), self.home, f"t{i}", self.out / "said.log", json.dumps({"path": str(path), "check": False, "ops": ops, **more})],
                           capture_output=True, encoding="utf-8", timeout=110)
        if not r.stdout.strip():
            return {"error": r.stderr[-300:]}
        reply = json.loads(r.stdout)
        if "result" not in reply:
            return {"error": str(reply.get("error"))}
        text = "".join(c.get("text", "") for c in reply["result"].get("content", []))
        try:
            body = json.loads(text)
        except ValueError:
            body = {"error": text}
        return body if not reply["result"].get("isError") else {"error": body.get("error", text)}

    def stop(self):
        if WINDOWS and self.proc.poll() is None:
            # taskkill can return 128 when a transient child has already exited.
            # Require the captured hub process to actually exit in all cases.
            subprocess.run(["taskkill.exe", "/PID", str(self.proc.pid), "/T", "/F"], check=False)
            self.proc.wait(15)
        elif self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            try:
                self.proc.wait(15)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
        self.log.close()


failed, begun = [], time.monotonic()


def check(name, ok, detail=""):
    print(f"{time.monotonic() - begun:6.1f}s [{'PASS' if ok else 'FAIL'}] {name}" + (f" :: {str(detail)[:400]}" if detail and not ok else ""), flush=True)
    if not ok:
        failed.append(name)
    return ok


def zones(hub, i, pcb):
    """Find, change, add and delete zones; each is read back by a new find and in the saved file."""
    n = pcb.stem
    found = hub.edit(i, pcb, {"find": {"kind": "zone", "limit": 400}})
    rows = found.get("results", [{}])[0].get("rows", [])
    if not check(f"{n}: finds zones", rows, found):
        return
    pour = next((r for r in rows if r.get("net") and r.get("id")), rows[0])
    r = hub.edit(i, pcb, {"set": {"kind": "zone", "id": pour["id"]}, "priority": 77, "clearance": 0.31})
    check(f"{n}: changes a zone", "error" not in r and r.get("saved"), r)
    again = hub.edit(i, pcb, {"find": {"kind": "zone", "id": pour["id"]}}).get("results", [{}])[0].get("rows", [{}])[0]
    check(f"{n}: reads the change back", again.get("priority") == 77 and abs((again.get("clearance") or 0) - 0.31) < 1e-6, again)
    text = pcb.read_text(encoding="utf-8")
    block = text[text.index(pour["id"]) - 400:][:2500]
    check(f"{n}: the file has it", "(priority 77)" in block and "(clearance 0.31)" in block, block[:300])
    plots(hub, i, pcb, "changing a zone")
    made = hub.edit(i, pcb, {"add": {"zone": {"outline": [[1, 1], [4, 1], [4, 4], [1, 4]], "layer": "F.Cu", "net": pour.get("net"), "name": "E2E"}}})
    check(f"{n}: adds a zone", "error" not in made and '"E2E"' in pcb.read_text(encoding="utf-8"), made)
    plots(hub, i, pcb, "adding a zone")
    gone = hub.edit(i, pcb, {"delete": {"kind": "zone", "name": "E2E"}})
    check(f"{n}: deletes it", "error" not in gone and '"E2E"' not in pcb.read_text(encoding="utf-8"), gone)


def plots(hub, i, pcb, when):
    """The edited board still gives its copper as Gerbers, each with something drawn: an edit can leave a file that opens and does not plot."""
    n, out = pcb.stem, Path(tempfile.mkdtemp(prefix="plots-", dir=hub.out))
    cli = Path(os.environ["BACKPLANE_KICAD_BLOOD"]).resolve() / ("blood-kicad-cli.exe" if WINDOWS else "blood-kicad-cli")
    r = subprocess.run([cli, "pcb", "export", "gerbers", "-l", "F.Cu,B.Cu", "-o", f"{out}{os.sep}", pcb], capture_output=True, encoding="utf-8", errors="replace", timeout=110)
    made = [f.read_text(encoding="utf-8").count("G36*") for f in out.glob("*_Cu.*")]
    check(f"{n}: plots after {when}", r.returncode == 0 and len(made) == 2 and all(made), f"exit {r.returncode} {made} {r.stderr.strip()[-250:]}")


def item(text, uid):
    """The file text of the item with this id."""
    at = text.index(f'(uuid "{uid}")')
    start = max(m.start() for m in re.finditer(r'\((?:gr|fp)_\w+|\(property "|\(footprint "', text[:at]))
    depth, quoted, k = 0, False, start
    while True:
        c = text[k]
        if quoted:
            k += c == "\\"
            quoted = c != '"'
        elif c == '"':
            quoted = True
        elif c in "()":
            depth += 1 if c == "(" else -1
            if not depth:
                return text[start:k + 1]
        k += 1


def drawings(hub, i, pcb):
    """Add, find, change, move and delete a text and a line, each read back by a new find and in the saved file."""
    n = pcb.stem
    for kind, new, change, holds in (
            ("text", {"text": "E2E text", "at": [2, 2], "layer": "Dwgs.User", "size": 1}, {"text": "E2E changed", "size": [2, 3], "rot": 90, "at": [5, 2]},
             ['"E2E changed"', "(at 5 2 90)", "(size 3 2)"]),
            ("shape", {"shape_type": "segment", "from": [2, 2], "to": [6, 2], "layer": "Dwgs.User", "width": 0.15}, {"width": 0.4, "from": [5, 2], "to": [9, 2]},
             ["(start 5 2)", "(end 9 2)", "(width 0.4)"])):
        def total(**which):   # an answer holds only the first rows of many
            r = hub.edit(i, pcb, {"find": {"kind": kind, "limit": 1, **which}})
            x = r.get("results", [{}])[0]
            return x.get("total", len(x.get("rows", []))) if "error" not in r else r
        old = total()
        if not check(f"{n}: finds {kind}s", isinstance(old, int), old):
            continue
        r = hub.edit(i, pcb, {"add": {kind: new}})
        made = r.get("results", [{}])[0].get("created", [])
        if not check(f"{n}: adds a {kind}", len(made) == 1 and total() == old + 1 and total(id=made[0]["id"]) == 1, r):
            continue
        it = {"kind": kind, "id": made[0]["id"]}
        r = hub.edit(i, pcb, {"set": it, **change})
        block = re.sub(r"\s+", " ", item(pcb.read_text(encoding="utf-8"), it["id"]))
        check(f"{n}: changes and moves the {kind}", "error" not in r and all(h in block for h in holds), f"{r} {block}")
        r = hub.edit(i, pcb, {"delete": it})
        check(f"{n}: deletes the {kind}", "error" not in r and total() == old and it["id"] not in pcb.read_text(encoding="utf-8"), r)


def letters(text, uid, fp):
    """Where a footprint text's saved letters are from its anchor, in the footprint's own turn: None without saved letters."""
    block, foot = item(text, uid), item(text, fp)
    if "(render_cache" not in block:
        return None
    x, y, turn = (float(v or 0) for v in (re.search(r"\(translate (\S+) (\S+?)\)(?:\s*\(rotate (\S+?)\))?", foot) or re.search(r"\n\t\t\(at (\S+) (\S+?)(?: (\S+))?\)", foot)).groups())
    ax, ay = (float(v) for v in re.search(r"\(at (\S+) ([^\s)]+)", block).groups())
    c, s = math.cos(math.radians(turn)), math.sin(math.radians(turn))
    pts = [tuple(map(float, p)) for p in re.findall(r"\(xy (\S+) ([^\s)]+)\)", block[block.index("(render_cache"):])]
    dx, dy = sum(p[0] for p in pts) / len(pts) - x, sum(p[1] for p in pts) / len(pts) - y
    return c * dx - s * dy - ax, s * dx + c * dy - ay


def footprint_letters(hub, i, pcb):
    """The letters KiCad saves with an outline-font text are plotted as they are: they go with their footprint, or go away."""
    n, text = pcb.stem, pcb.read_text(encoding="utf-8")
    found = None
    for m in re.finditer(r'\(fp_text (?:(?!\(uuid).)*\(uuid "([^"]+)"\)', text, re.S):
        if "(render_cache" in item(text, m[1]) and "(unlocked yes)" in item(text, m[1]):
            fp = re.search(r'\n\t\t\(uuid "([^"]+)"', text[text.rindex("\n\t(footprint ", 0, m.start()):])[1]
            found = m[1], fp
            break
    if not found:
        print(f"[SKIP] {n}: no footprint has a text with saved letters")
        return
    uid, fp = found
    it, was = {"kind": "footprint", "id": fp}, letters(text, uid, fp)
    for name, op, mirrored in (("moved", {"move": it, "by": [3, 0]}, False), ("turned", {"set": it, "rot": 45}, False), ("flipped", {"flip": it}, True)):
        r = hub.edit(i, pcb, op)
        now = letters(pcb.read_text(encoding="utf-8"), uid, fp)
        off = 0 if now is None else abs(math.hypot(*now) - math.hypot(*was)) if mirrored else math.dist(now, was)
        check(f"{n}: a {name} footprint's saved letters go with it", "error" not in r and off < 0.05, f"{off:.3f} mm off {r}")
        if now is None:   # dropped: nothing left to misplace
            break


def sheets(hub, i, sch):
    """One row for each use of a part, and edits that say what they share."""
    n = sch.stem
    want, shared = Counter(), {}
    for f, paths in uses(sch).items():
        for (uid, path), r in refs_in(f.read_text(encoding="utf-8")).items():
            if path in paths and not r.startswith("#"):
                want[r] += 1
                shared.setdefault((f, uid), {})[path] = r
    seen = hub.edit(i, sch, {"find": {"kind": "symbol", "ref": sorted(want), "limit": 5000}})
    rows = seen.get("results", [{}])[0]
    total = rows.get("total", len(rows.get("rows", [])))
    check(f"{n}: a row for each of the {sum(want.values())} placed parts", total == sum(want.values()), f"{total} {str(seen)[:300]}")
    use = next(((f, uid, u) for (f, uid), u in shared.items() if len(u) > 1 and len(set(u.values())) == len(u) and next(iter(u.values())).startswith("U")), None)
    if not use:
        print(f"[SKIP] {n}: no sheet is used more than once")
        return
    f, uid, own = use
    for path, ref in own.items():
        r = hub.edit(i, sch, {"find": {"kind": "symbol", "ref": ref}}).get("results", [{}])[0].get("rows", [])
        check(f"{n}: {ref} is found on its own sheet", r and len({x["sheet"] for x in r}) == 1, r)
    path, ref = list(own.items())[1]
    r = hub.edit(i, sch, {"set": ref, "fields": {"E2E": "shared"}})
    also = r.get("results", [{}])[0].get("also_on", [])
    check(f"{n}: setting a field of {ref} names the {len(own) - 1} other sheets it shows on", "error" not in r and len(also) == len(own) - 1, r)
    before = refs_in(f.read_text(encoding="utf-8"))
    r = hub.edit(i, sch, {"set": ref, "ref": "U9876"})
    after = refs_in(f.read_text(encoding="utf-8"))
    changed = {k: after[k] for k in before if after.get(k) != before[k]}
    units = {k for k, v in before.items() if v == ref}
    check(f"{n}: renaming {ref} renames that use alone", "error" not in r and set(changed) and set(changed) <= units and set(changed.values()) == {"U9876"}, f"{r} {changed}")


def main():
    boards = [Path(a).resolve() for a in sys.argv[1:]]
    if not boards:
        sys.exit("name the boards: blood_edit_e2e.py BOARD.kicad_pcb ...")
    if not os.environ.get("BACKPLANE_KICAD_BLOOD"):
        sys.exit("set BACKPLANE_KICAD_BLOOD to a Blood runtime")
    out = Path(tempfile.mkdtemp(prefix="bedit-", dir=os.environ.get("BP_TMP")))
    dirs = []
    for b in boards:
        d = out / "boards" / b.stem
        d.parent.mkdir(exist_ok=True)
        if WINDOWS:
            def ignore(folder, names):
                return [n for n in names if n.startswith(".") or n.endswith("-backups") or n == "build"
                        or (Path(folder) / n).is_symlink() or (not (Path(folder) / n).is_dir()
                        and not n.endswith((".kicad_pro", ".kicad_pcb", ".kicad_sch", ".kicad_sym", ".kicad_mod", ".kicad_dru", "lib-table")))]
            shutil.copytree(b.parent, d, ignore=ignore)
        else:
            subprocess.run(["rsync", "-a", "--exclude=.*", "--exclude=*-backups", "--exclude=build", "--include=*/", *(f"--include=*{e}" for e in (".kicad_pro", ".kicad_pcb", ".kicad_sch", ".kicad_sym", ".kicad_mod", ".kicad_dru", "lib-table")),
                            "--exclude=*", "--prune-empty-dirs", f"{b.parent}/", f"{d}/"], check=True)
        dirs.append(d)
    hub = Hub(out, dirs)
    try:
        for i, (b, d) in enumerate(zip(boards, dirs)):
            zones(hub, i, d / b.name)
            drawings(hub, i, d / b.name)
            footprint_letters(hub, i, d / b.name)
            if (d / f"{b.stem}.kicad_sch").is_file():
                sheets(hub, i, d / f"{b.stem}.kicad_sch")
    finally:
        hub.stop()
    if failed:
        sys.exit(f"{len(failed)} failed; the copies and hub.log are in {out}")
    remove_scratch(out)
    print("all passed")


if __name__ == "__main__":
    main()
