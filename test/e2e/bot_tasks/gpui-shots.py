#!/usr/bin/env python3
"""Real GPUI desktop client screenshot rig for Milestone 6 (time-box approval card in asks.rs).
Runs real backplane-gpui against a real temp backplane-hub in a private Xvfb + i3 (en + ja, 1440 + 800).

Usage:
  python3 test/e2e/bot_tasks/gpui-shots.py <GPUI_BIN> <HUB_BIN> <ASSETS_DIR> <OUT_DIR>
"""
import glob, json, os, shutil, socket, subprocess, sys, tempfile, time, urllib.request

CLIENT, HUB, ASSETS, OUT = [os.path.abspath(a) for a in sys.argv[1:5]]
N = int(os.environ.get("DISPLAY_N", "89"))
DISP = f":{N}"
ROOT = os.path.expanduser("~/.cache/nab-xvfb/root")
XV = os.environ.get("XVFB") or shutil.which("Xvfb") or (ROOT + "/usr/bin/Xvfb")
XLIB = ROOT + "/usr/lib/x86_64-linux-gnu" if XV.startswith(ROOT) else ""
SIZES = [(1440, 900), (800, 600)]
LANGS = [("en", "C.UTF-8"), ("ja", "ja_JP.UTF-8")]
os.makedirs(OUT, exist_ok=True)
base_env = {
    k: v
    for k, v in os.environ.items()
    if k not in ("DISPLAY", "WAYLAND_DISPLAY", "I3SOCK", "DBUS_SESSION_BUS_ADDRESS", "BACKPLANE_AGENT_OWNER", "LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG")
}


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def stop(procs):
    for p in reversed(procs):
        try:
            p.terminate()
            p.wait(8)
        except Exception:
            try:
                p.kill()
            except Exception:
                pass


def main():
    tmp_root = os.environ.get("BP_TMP", "/home/h/.cache/bp-tmp")
    run_dir = tempfile.mkdtemp(prefix="gpui-m6-", dir=tmp_root)
    hub_home = os.path.join(run_dir, "hub")
    psu_dir = os.path.join(run_dir, "psu")
    agents_dir = os.path.join(run_dir, "bin")
    os.makedirs(hub_home, exist_ok=True)
    os.makedirs(psu_dir, exist_ok=True)
    os.makedirs(agents_dir, exist_ok=True)
    bun_bin = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
    standin = os.path.abspath("test/tools/claude_standin.ts")
    claude_sh = os.path.join(agents_dir, "claude")
    with open(claude_sh, "w") as cf:
        cf.write(f'#!/bin/sh\nexec "{bun_bin}" "{standin}" "$@"\n')
    os.chmod(claude_sh, 0o755)
    now_s = int(time.time())
    events = [
        {"$": "ProjectCreated", "id": "proj-psu", "title": "acme/psu", "root": psu_dir, "at": now_s - 300},
        {"$": "ThreadCreated", "id": "t-fix-drc", "project": "proj-psu", "title": "Fix DRC errors", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now_s - 280},
        {"$": "ModesSet", "id": "t-fix-drc", "runtime": "approval-required", "interaction": "default", "model": "", "at": now_s - 275},
        {"$": "ThreadCreated", "id": "t-bub", "project": "", "title": "Bub", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now_s - 260},
        {"$": "BotSet", "id": "bot-bub", "name": "Bub", "thread": "t-bub", "look": 0, "persona": "Hardware release bot", "at": now_s - 255},
    ]
    with open(os.path.join(hub_home, "events.jsonl"), "w") as f:
        for ev in events:
            f.write(json.dumps(ev) + "\n")

    port = free_port()
    hub_env = dict(
        base_env,
        BACKPLANE_NO_UPDATE="1",
        BACKPLANE_NAME="Desktop",
        BACKPLANE_AGENTS=agents_dir,
        BP_STANDIN_MODE="stream",
        FAKE_LOG=os.path.join(run_dir, "fake.log"),
        TMPDIR=run_dir,
    )
    hub_proc = subprocess.Popen(
        [HUB, "--home", hub_home, "--port", str(port), "--no-tailscale", "--foreground"],
        env=hub_env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        for _ in range(80):
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{port}/hello", timeout=1) as r:
                    if r.status == 200:
                        break
            except Exception:
                time.sleep(0.1)
        token_file = os.path.join(hub_home, "token")
        base_url = f"http://127.0.0.1:{port}"
        # Seed live bots/actions.jsonl AFTER hub starts so running rows stay live for Request stop press.
        bots_dir = os.path.join(hub_home, "bots")
        os.makedirs(bots_dir, exist_ok=True)
        now_ms = int(time.time() * 1000)
        action_records = [
            {
                "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-reserved"},
                "term": 1,
                "title_key": "task.title.thread.launch",
                "title_args": [["project", "acme/psu"]],
                "visible": True,
                "input_digest": "d0",
                "state": "reserved",
                "side_effecting": True,
                "machine": {"mid": "m-lab", "name": "Lab Mac"},
                "result_ref": None,
                "result_summary": None,
                "reason": None,
                "created_at_ms": now_ms - 5_000,
                "updated_at_ms": now_ms - 500,
            },
            {
                "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-running"},
                "term": 1,
                "title_key": "task.title.thread.launch",
                "title_args": [["project", "acme/psu"]],
                "visible": True,
                "input_digest": "d1",
                "state": "running",
                "side_effecting": True,
                "machine": {"mid": "m-lab", "name": "Lab Mac"},
                "result_ref": None,
                "result_summary": None,
                "reason": None,
                "created_at_ms": now_ms - 10_000,
                "updated_at_ms": now_ms - 1_000,
            },
            {
                "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-failed"},
                "term": 1,
                "title_key": "task.title.other",
                "title_args": [["tool", "kicad_erc"]],
                "visible": True,
                "input_digest": "d4",
                "state": "failed",
                "side_effecting": True,
                "machine": {"mid": "m-lab", "name": "Lab Mac"},
                "result_ref": None,
                "result_summary": None,
                "reason": "provider_restart",
                "created_at_ms": now_ms - 25_000,
                "updated_at_ms": now_ms - 2_000,
            },
            {
                "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-succeeded"},
                "term": 1,
                "title_key": "task.title.other",
                "title_args": [["tool", "kicad_drc"]],
                "visible": True,
                "input_digest": "d2",
                "state": "succeeded",
                "side_effecting": True,
                "machine": {"mid": "m-lab", "name": "Lab Mac"},
                "result_ref": "m-lab~t-drc-1",
                "result_summary": "0 errors",
                "reason": None,
                "created_at_ms": now_ms - 30_000,
                "updated_at_ms": now_ms - 3_000,
            },
            {
                "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-cancelled"},
                "term": 1,
                "title_key": "task.title.other",
                "title_args": [["tool", "kicad_export"]],
                "visible": True,
                "input_digest": "d5",
                "state": "cancelled",
                "side_effecting": True,
                "machine": {"mid": "m-lab", "name": "Lab Mac"},
                "result_ref": None,
                "result_summary": None,
                "reason": "cancelled_by_user",
                "created_at_ms": now_ms - 35_000,
                "updated_at_ms": now_ms - 4_000,
            },
            {
                "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-unknown"},
                "term": 1,
                "title_key": "task.title.thread.launch",
                "title_args": [["project", "acme/psu"]],
                "visible": True,
                "input_digest": "d3",
                "state": "outcome_unknown",
                "side_effecting": True,
                "machine": {"mid": "m-cloud", "name": "Cloud Hub West"},
                "result_ref": None,
                "result_summary": None,
                "reason": "timeout",
                "created_at_ms": now_ms - 45_000,
                "updated_at_ms": now_ms - 5_000,
            },
        ]
        with open(os.path.join(bots_dir, "actions.jsonl"), "w") as af:
            for rec in action_records:
                af.write(json.dumps(rec) + "\n")
        made = []
        shots_plan = [
            # (name, w, h, lang, locale, steps, sleep_s)
            (
                "gpui-permissions-empty-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [{"open_settings": True}, {"wait": 1000}, {"pointer": "set-nav:@permissions"}, {"wait": 12000}],
                5.5,
            ),
            ("gpui-approval-en-1440", 1440, 900, "en", "C.UTF-8", [{"select": 0}, {"type": "approve: kicad-cli pcb drc acme/psu.kicad_pcb"}, {"send": True}, {"wait": 15000}], 7.0),
            ("gpui-approval-ja-1440", 1440, 900, "ja", "ja_JP.UTF-8", [{"select": 0}, {"wait": 12000}], 4.5),
            ("gpui-approval-en-800", 800, 600, "en", "C.UTF-8", [{"select": 0}, {"wait": 12000}], 4.5),
            ("gpui-approval-ja-800", 800, 600, "ja", "ja_JP.UTF-8", [{"select": 0}, {"wait": 12000}], 4.5),
            ("gpui-approval-menu-en-1440", 1440, 900, "en", "C.UTF-8", [{"select": 0}, {"wait": 2000}, {"pointer": "ask:0:longer"}, {"wait": 12000}], 6.5),
            ("gpui-approval-menu-ja-1440", 1440, 900, "ja", "ja_JP.UTF-8", [{"select": 0}, {"wait": 2000}, {"pointer": "ask:0:longer"}, {"wait": 12000}], 6.5),
            (
                "gpui-approval-after-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [
                    {"select": 0},
                    {"wait": 2200},
                    {"pointer": "ask:0:longer"},
                    {"wait": 1000},
                    {"pointer": "ask:0:longer:7d"},
                    {"wait": 2500},
                    {"type": "approve: kicad-cli pcb drc acme/psu.kicad_pcb"},
                    {"send": True},
                    {"wait": 15000},
                ],
                12.5,
            ),
            (
                "gpui-permissions-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [{"open_settings": True}, {"wait": 1000}, {"pointer": "set-nav:@permissions"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-permissions-ja-1440",
                1440,
                900,
                "ja",
                "ja_JP.UTF-8",
                [{"open_settings": True}, {"wait": 1000}, {"pointer": "set-nav:@permissions"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-permissions-en-800",
                800,
                600,
                "en",
                "C.UTF-8",
                [{"open_settings": True}, {"wait": 1000}, {"pointer": "set-nav:@permissions"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-permissions-ja-800",
                800,
                600,
                "ja",
                "ja_JP.UTF-8",
                [{"open_settings": True}, {"wait": 1000}, {"pointer": "set-nav:@permissions"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-permissions-after-revoke-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [
                    {"open_settings": True},
                    {"wait": 1000},
                    {"pointer": "set-nav:@permissions"},
                    {"wait": 1200},
                    {"pointer": "perm-revoke:0"},
                    {"wait": 600},
                    {"pointer": "perm-revoke:0"},
                    {"wait": 12000},
                ],
                7.0,
            ),
            (
                "gpui-approval-stale-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [
                    {"select": 0},
                    {"wait": 1000},
                    {"type": "approve: kicad-cli pcb erc acme/psu.kicad_pcb"},
                    {"send": True},
                    {"wait": 3000},
                    {"pointer": "ask:0:longer"},
                    {"wait": 800},
                    {"pointer": "ask:0:longer:24h"},
                    {"pointer": "ask:0:longer:7d"},
                    {"wait": 12000},
                ],
                8.5,
            ),
            (
                "gpui-bot-tasks-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [{"wait": 1200}, {"pointer": "bot:Bub"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-bot-tasks-ja-1440",
                1440,
                900,
                "ja",
                "ja_JP.UTF-8",
                [{"wait": 1200}, {"pointer": "bot:Bub"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-bot-tasks-en-800",
                800,
                600,
                "en",
                "C.UTF-8",
                [{"wait": 1200}, {"pointer": "bot:Bub"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-bot-tasks-ja-800",
                800,
                600,
                "ja",
                "ja_JP.UTF-8",
                [{"wait": 1200}, {"pointer": "bot:Bub"}, {"wait": 12000}],
                5.5,
            ),
            (
                "gpui-bot-tasks-expanded-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [{"wait": 1200}, {"pointer": "bot:Bub"}, {"wait": 1800}, {"pointer": "task-recent-toggle"}, {"wait": 12000}],
                6.5,
            ),
            (
                "gpui-bot-tasks-after-stop-en-1440",
                1440,
                900,
                "en",
                "C.UTF-8",
                [
                    {"wait": 1200},
                    {"pointer": "bot:Bub"},
                    {"wait": 1800},
                    {"pointer": "task-act:act-running:request_stop"},
                    {"wait": 12000},
                ],
                7.0,
            ),
        ]
        only = os.environ.get("GPUI_SHOT_ONLY", "").strip()
        for idx, (name, w, h, lang, locale, steps, sleep_s) in enumerate(shots_plan):
            if only and name != only:
                continue
            disp = f":{N + idx}"
            sub = tempfile.mkdtemp(prefix="pg-", dir=run_dir)
            os.chmod(sub, 0o700)
            fake = os.path.join(sub, "home")
            os.makedirs(fake + "/.cache", exist_ok=True)
            procs = []
            try:
                xenv = dict(base_env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(base_env)
                procs.append(subprocess.Popen(
                    [XV, disp, "-screen", "0", f"{w}x{h}x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"],
                    env=xenv,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                ))
                time.sleep(1.2)
                with open(sub + "/i3.conf", "w") as cf:
                    cf.write(f'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket {sub}/i3.sock\n')
                denv = dict(
                    base_env,
                    DISPLAY=disp,
                    HOME=fake,
                    XDG_CACHE_HOME=fake + "/.cache",
                    XDG_CONFIG_HOME=fake + "/.config",
                    XDG_DATA_HOME=fake + "/.local",
                    XDG_RUNTIME_DIR=sub,
                )
                procs.append(subprocess.Popen(
                    ["i3", "-c", sub + "/i3.conf"],
                    env=denv,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                ))
                time.sleep(0.8)
                icd = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
                cenv = dict(denv, VK_ICD_FILENAMES=icd, LP_NUM_THREADS="2", BACKPLANE_GPUI_ASSETS=ASSETS, BACKPLANE_GPUI_RECTS="1", LANG=locale, LC_ALL=locale)
                script_path = os.path.join(sub, "script.json")
                with open(script_path, "w") as sf:
                    json.dump(steps, sf)
                log_path = os.path.join(OUT, f"{name}.log")
                with open(log_path, "w") as logf:
                    procs.append(subprocess.Popen(
                        [CLIENT, "--url", base_url, "--token-file", token_file, "--script", script_path],
                        env=cenv,
                        stdout=logf,
                        stderr=subprocess.STDOUT,
                    ))
                    time.sleep(sleep_s)
                    out_png = os.path.join(OUT, f"{name}.png")
                    subprocess.run(["import", "-window", "root", out_png], env=denv, check=False)
                    made.append({"name": name, "lang": lang, "width": w, "file": out_png})
                    print("shot", out_png, flush=True)
            finally:
                stop(procs)
                shutil.rmtree(sub, ignore_errors=True)
                time.sleep(0.4)
        with open(os.path.join(OUT, "gpui-shots.json"), "w") as f:
            json.dump(made, f, indent=2)
    finally:
        stop([hub_proc])
        shutil.rmtree(run_dir, ignore_errors=True)


if __name__ == "__main__":
    main()
