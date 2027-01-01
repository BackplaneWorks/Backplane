#!/usr/bin/env python3
"""Linux CI runners on Boats, started when a job would wait (docs/ci.md, "Linux on Boats").

  pool.py serve      look for waiting Linux jobs of trusted CI runs every few seconds, and start one Boat a job. Run by a systemd user unit:
  pool.py install    copy this and what it needs to ~/.local/share/bp-ci, write the unit bp-ci-pool.service, start it
  pool.py status     the Boats there are, and what CI used in the last day
  pool.py base       make the snapshot every CI Boat starts from (scripts/ci-boat/base.sh): about 20 minutes, once a day by itself from `serve`

A CI Boat registers with the labels our own Linux runner has, for one job (GitHub's just-in-time configuration: one runner, one job, no token on the
machine). Whichever is free first takes the job, ours or a Boat. So nothing in a workflow names a Boat, and when Boat, the plan's hours or this
program is not there, the job waits for our own machine as it always did: that is the fallback, and the log says why no Boat was started.

What bounds it: a Boat is erased after its job (it switches itself off and keeps no snapshot; this program deletes it as well), and by its TTL when both
fail. At most BP_CI_BOATS at once, BP_CI_BOAT_HOURS VM-hours a day, and none once the plan has under BP_CI_BOAT_RESERVE VM-hours left or a start would
cost money. Only runs the runners would take get one: this repository's own, by a person. The wall is still the guard on the runner itself.
Settings: ~/.config/bp-ci/pool.env (KEY=value), then the environment. Log: the journal. Each Boat's job, time and use: ~/.local/state/bp-ci/boats.jsonl
"""
import concurrent.futures
import json
import os
import pathlib
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

REPO = "BackplaneWorks/Backplane"
# BP_CI_LABEL: another last label than the fleet's, to try a change of this on a branch of its own (docs/ci.md)
LABEL = os.environ.get("BP_CI_LABEL") or "backplane"
LABELS = ["self-hosted", "linux", "x64", LABEL]
# what main's own runs ask for instead (MAIN in scripts/ci-plan.py): a Boat started for main has this one alone, so no pull request takes it
MAIN = LABEL + "-main"
# the workflows role `ci` takes (scripts/runner-guard.sh)
WORKFLOWS = {"ci.yml", "browser-e2e.yml", "e2e-sizes.yml", "studio-live-e2e.yml", "windows-install.yml", "e2e-linux.yml"}
HERE = pathlib.Path(__file__).resolve().parent
STATE = pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state") / "bp-ci"
CONFIG = pathlib.Path.home() / ".config/bp-ci/pool.env"
DEFAULTS = {"BP_CI_BOATS": "10", "BP_CI_BOAT_TYPE": "xlarge", "BP_CI_BOAT_TTL": "4800", "BP_CI_BOAT_IDLE": "300", "BP_CI_BOAT_HOURS": "120",
            "BP_CI_BOAT_RESERVE": "300", "BP_CI_BOAT_BASE": "bp-ci-base", "BP_CI_POLL": "6", "BP_CI_GH_USER": "", "BP_CI_BASE_EVERY_H": "24"}


sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "ci-azure"))
import windows  # noqa: E402  scripts/ci-azure/windows.py


def settings():
    s = {**DEFAULTS, **windows.DEFAULTS}
    try:
        for line in CONFIG.read_text(encoding="utf-8").splitlines():
            k, eq, v = line.strip().partition("=")
            if eq and k in s:
                s[k] = v.strip()
    except OSError:
        pass
    s.update({k: os.environ[k] for k in s if k in os.environ})
    return s


def log(*words):
    print("bp-ci-pool:", *words, file=sys.stderr, flush=True)


# ---- decisions, without any I/O (test/ci/ci_boat_test.py)

def trusted(run):
    """Would our runners take this run? Said by GitHub about the run, never by the run's own files."""
    head = run.get("head_repository") or {}
    if head.get("full_name") != REPO or head.get("fork") is not False:
        return False
    if (run.get("path") or "").split("@")[0].rsplit("/", 1)[-1] not in WORKFLOWS:
        return False
    for who in (run.get("actor") or {}, run.get("triggering_actor") or {}):
        if who.get("type") != "User" or str(who.get("login", "")).endswith("[bot]"):
            return False
    event = run.get("event")
    return event == "pull_request" or (event in ("push", "workflow_dispatch", "schedule") and run.get("head_branch") == "main")


def recent(run, now):
    """GitHub still lists runs of months ago as queued, which nothing will ever run: only runs of the last day count."""
    import datetime
    try:
        return now - datetime.datetime.fromisoformat(run["run_started_at"].replace("Z", "+00:00")).timestamp() < 86400
    except (KeyError, ValueError, AttributeError):
        return False


def waiting(jobs):
    """The queued jobs a Linux runner of the CI fleet may take: main's, and the others."""
    main, others = [], []
    for j in jobs:
        got = {x.lower() for x in j.get("labels", [])}
        if j.get("status") == "queued" and "linux" in got and got & {LABEL, MAIN} and got <= {*LABELS, MAIN}:
            (main if MAIN in got else others).append(j)
    return main, others


def starts(queued, free, alive, most, allowed):
    """How many Boats to start, for main and for the others: one a waiting job that no Boat on its way will take, within the limits, main's first.
    queued and free: a pair each."""
    if not allowed:
        return 0, 0
    main = max(0, min(queued[0] - free[0], most - alive))
    return main, max(0, min(queued[1] - free[1], most - alive - main))


def refusal(limits, used_today, cfg):
    """Why no Boat may start now, or None."""
    if not limits:
        return "Boat's limits cannot be read"
    if not limits.get("canStart"):
        return "Boat starts nothing now (%s)" % (limits.get("blockedReason") or limits.get("startBlockedReason") or "canStart is false")
    if limits.get("nextStartDollars"):
        return "a start would cost money: the plan's included starts are used up"
    left = (limits.get("planIncluded") or {}).get("vmHoursRemaining") or 0
    if left < float(cfg["BP_CI_BOAT_RESERVE"]):
        return "the plan has %.0f VM-hours left, under the reserve of %s" % (left, cfg["BP_CI_BOAT_RESERVE"])
    if used_today >= float(cfg["BP_CI_BOAT_HOURS"]):
        return "CI has used its %s VM-hours of the last 24 hours" % cfg["BP_CI_BOAT_HOURS"]
    return None


def over(box, now, ttl, idle):
    """Why this Boat is to be deleted, or None."""
    if box.get("state") in ("stopped", "archived", "error"):
        return "it is off"
    if box.get("done"):
        return "its job ended"
    if now - box["born"] > ttl:
        return "its time is up"
    if not box.get("job") and now - box["born"] > idle + 540:   # its disk comes first, for up to 8 minutes (start.sh)
        return "no job came"
    return None


# ---- Boat and GitHub

def boat(*args, timeout=120):
    exe = shutil.which("boat") or str(pathlib.Path.home() / ".ascii/bin/boat")
    r = subprocess.run([exe, "--no-update", *args], capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
    if r.returncode:
        raise RuntimeError("boat %s: exit %d: %s" % (args[0], r.returncode, (r.stderr or r.stdout).strip().replace("\n", " ")[:300]))
    return r.stdout


def last_json(text):
    return json.loads(text.strip().splitlines()[-1]) if text.strip().startswith("{") and "\n{" in text.strip() else json.loads(text)


class GitHub:
    """The REST API with ETags: an answer that did not change costs no quota. The token is read from gh and kept in memory alone."""

    def __init__(self, user):
        self.user, self.token, self.at, self.seen = user, None, 0, {}

    def call(self, method, path, body=None):
        if not self.token or time.time() - self.at > 3000:
            who = ["--user", self.user] if self.user else []
            self.token = subprocess.run(["gh", "auth", "token", *who], capture_output=True, text=True, timeout=30, check=True).stdout.strip()
            self.at = time.time()
        req = urllib.request.Request("https://api.github.com/repos/%s/%s" % (REPO, path), method=method, data=None if body is None else json.dumps(body).encode(),
                                     headers={"Authorization": "Bearer " + self.token, "Accept": "application/vnd.github+json", "User-Agent": "bp-ci-pool"})
        old = self.seen.get(path) if method == "GET" else None
        if old:
            req.add_header("If-None-Match", old[0])
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                raw = r.read()
                out = json.loads(raw) if raw else None
                if method == "GET" and r.headers.get("ETag"):
                    if len(self.seen) > 400:
                        self.seen.clear()
                    self.seen[path] = (r.headers["ETag"], out)
                return out
        except urllib.error.HTTPError as e:
            if e.code == 304 and old:
                return old[1]
            if e.code == 401:
                self.token = None
            raise RuntimeError("GitHub %s %s: %d" % (method, path.split("?")[0], e.code)) from None


class Pool:
    def __init__(self, cfg):
        self.cfg, self.gh, self.boxes, self.said = cfg, GitHub(cfg["BP_CI_GH_USER"]), {}, {}
        self.workers = concurrent.futures.ThreadPoolExecutor(8)
        self.coming, self.limits, self.limits_at, self.paused = {}, None, 0, 0
        STATE.mkdir(parents=True, exist_ok=True)
        self.ledger = STATE / "boats.jsonl"
        self.windows = windows.Windows(cfg, STATE, log, self.workers, self.gh)

    def say(self, key, text):
        """Once a change, not once a poll."""
        if self.said.get(key) != text:
            self.said[key] = text
            if text:
                log(text)

    def used(self, since):
        total = 0.0
        try:
            for line in self.ledger.read_text(encoding="utf-8").splitlines():
                r = json.loads(line)
                if r.get("ended", 0) >= since:
                    total += r.get("vm_hours") or 0
        except (OSError, ValueError):
            pass
        return total

    def start(self, main):
        name = ("boat-main-" if main else "boat-") + secrets.token_hex(4)
        made = None
        try:
            jit = self.gh.call("POST", "actions/runners/generate-jitconfig", {"name": name, "runner_group_id": 1, "labels": [*LABELS[:-1], MAIN if main else LABEL], "work_folder": "_work"})
            made = jit["runner"]["id"]
            with tempfile.TemporaryDirectory(prefix="bp-ci-") as d:
                d = pathlib.Path(d)
                d.joinpath("jit").touch(mode=0o600)
                d.joinpath("jit").write_text(jit["encoded_jit_config"])
                d.joinpath("name").write_text(name)
                d.joinpath("go").write_text("#!/bin/bash\nsudo -n env BP_CI_IDLE=%d /opt/bp/start.sh\n" % int(self.cfg["BP_CI_BOAT_IDLE"]))
                out = boat("new", "--from", self.cfg["BP_CI_BOAT_BASE"], "--no-env", "--no-snapshots", "--inbound", "boat-only", "--type", self.cfg["BP_CI_BOAT_TYPE"],
                           "--ttl", self.cfg["BP_CI_BOAT_TTL"], "--name", "bp-ci-" + name, "--label", "bp-ci=linux", "--file", "/tmp/bp-jit=%s" % (d / "jit"),
                           "--file", "/tmp/bp-name=%s" % (d / "name"), "--setup-file", str(d / "go"), "--json", timeout=180)
            box = last_json(out)
            log("started", name, box["id"])
            return {"name": name, "id": box["id"], "runner": made, "born": time.time(), "state": "ready"}
        except Exception as e:  # noqa: BLE001  whatever went wrong, the job is still our own machine's
            if made:
                try:
                    self.gh.call("DELETE", "actions/runners/%d" % made)
                except RuntimeError:
                    pass
            return e

    def end(self, box, why):
        """Delete a Boat, for good, and write down what it used."""
        hours = None
        try:
            hours = json.loads(boat("usage", box["id"], "--json")).get("seconds", 0) / 3600
        except (RuntimeError, ValueError, subprocess.TimeoutExpired):
            pass
        try:
            boat("delete", box["id"], "--yes", "--json")
        except (RuntimeError, subprocess.TimeoutExpired) as e:
            if "not_found" not in str(e) and "not found" not in str(e).lower():
                log("could not delete %s (%s): %s; trying again" % (box["name"], box["id"], e))
                return False
        if box.get("runner"):
            try:
                self.gh.call("DELETE", "actions/runners/%d" % box["runner"])   # gone already when it had its job
            except RuntimeError:
                pass
        with self.ledger.open("a", encoding="utf-8") as f:
            f.write(json.dumps({"name": box["name"], "id": box["id"], "job": box.get("job"), "run": box.get("run"), "born": int(box["born"]), "ended": int(time.time()),
                                "vm_hours": None if hours is None else round(hours, 3), "why": why}) + "\n")
        log("deleted %s (%s): %s%s" % (box["name"], box["id"], why, "" if hours is None else ", %.2f VM-hours" % hours))
        return True

    def listed(self):
        """Every CI Boat Boat itself knows: also those an earlier run of this program left."""
        import datetime
        for x in json.loads(boat("list", "--label", "bp-ci=linux", "--json"))["sandboxes"]:
            name = (x.get("name") or "")[len("bp-ci-"):]
            if x.get("state") in ("deleted", "deleting") or not name.startswith("boat-"):
                continue
            box = self.boxes.setdefault(name, {"name": name, "id": x["id"], "born": datetime.datetime.fromisoformat(x["createdAt"].replace("Z", "+00:00")).timestamp()})
            box["state"], box["listed"] = x["state"], time.time()

    def jobs(self):
        out = []
        for status in ("queued", "in_progress"):
            for run in self.gh.call("GET", "actions/runs?per_page=50&status=" + status)["workflow_runs"]:
                if trusted(run) and recent(run, time.time()):
                    for j in self.gh.call("GET", "actions/runs/%d/jobs?per_page=100" % run["id"])["jobs"]:
                        out.append(j)
        return out

    def tick(self, now):
        jobs = self.jobs()
        self.windows.tick(jobs, now)
        for j in jobs:
            box = self.boxes.get(j.get("runner_name") or "")
            if box:
                if not box.get("job"):
                    box.update(job=j["name"], run=j["run_id"], job_id=j["id"])
                    log("%s has %s of run %d" % (box["name"], j["name"], j["run_id"]))
                if j["status"] == "completed":
                    box["done"] = True
        # a run that ended is not in the lists any more: ask about its job by itself
        seen = {j["id"] for j in jobs}
        for box in self.boxes.values():
            if box.get("job_id") and box["job_id"] not in seen and not box.get("done"):
                box["done"] = self.gh.call("GET", "actions/jobs/%d" % box["job_id"])["status"] == "completed"
        for f in [f for f in self.coming if f.done()]:
            del self.coming[f]
            got = f.result()
            if isinstance(got, dict):
                self.boxes[got["name"]] = got
            else:
                self.paused = now + 120
                log("no Boat (%s): the job waits for our own Linux machine; trying again in 2 minutes" % got)
        if now - self.limits_at > 120:
            self.limits_at = now
            try:
                self.limits = json.loads(boat("limits", "--json", timeout=40))
            except (RuntimeError, ValueError, subprocess.TimeoutExpired):
                self.limits = None
            self.listed()
        for box in list(self.boxes.values()):
            why = over(box, now, int(self.cfg["BP_CI_BOAT_TTL"]), int(self.cfg["BP_CI_BOAT_IDLE"]))
            if why and self.end(box, why):
                del self.boxes[box["name"]]
        queue = waiting(jobs)
        no = refusal(self.limits, self.used(now - 86400), self.cfg)
        self.say("no", no and "no Boats: %s. Linux jobs wait for our own machine" % no)
        idle = [b["name"].startswith("boat-main-") for b in self.boxes.values() if not b.get("job")] + list(self.coming.values())
        free = idle.count(True), idle.count(False)
        new = starts([len(q) for q in queue], free, len(self.boxes) + len(self.coming), int(self.cfg["BP_CI_BOATS"]), not no and now >= self.paused)
        for main, n in zip((True, False), new):
            if n:
                log("%d Linux jobs of %s wait, %d Boats are on their way: starting %d" % (len(queue[not main]), "main" if main else "pull requests", free[not main], n))
                self.coming.update({self.workers.submit(self.start, main): main for _ in range(n)})

    def serve(self):
        import signal
        stop = []
        for s in (signal.SIGTERM, signal.SIGINT):
            signal.signal(s, lambda *_: stop.append(1))
        log("serving: at most %s Boats (%s), %s VM-hours a day" % (self.cfg["BP_CI_BOATS"], self.cfg["BP_CI_BOAT_TYPE"], self.cfg["BP_CI_BOAT_HOURS"]))
        while not stop:
            t = time.time()
            try:
                self.tick(t)
                self.say("bad", None)
            except Exception as e:  # noqa: BLE001  the next poll is the retry
                self.say("bad", "a poll failed: %s" % str(e)[:200])
            while not stop and time.time() - t < float(self.cfg["BP_CI_POLL"]):
                time.sleep(0.5)
        # what runs goes on without this program: each Boat switches itself off after its job, and the next `serve` finds it


def main():
    cfg = settings()
    what = sys.argv[1] if len(sys.argv) > 1 else ""
    if what == "serve":
        Pool(cfg).serve()
    elif what == "status":
        pool = Pool(cfg)
        pool.listed()
        for b in pool.boxes.values():
            print(b["name"], b["id"], b["state"], "%d min" % ((time.time() - b["born"]) / 60))
        print("CI used %.1f VM-hours in the last 24 hours" % pool.used(time.time() - 86400))
    elif what in ("install", "base"):
        raise SystemExit(subprocess.run(["bash", str(HERE / "setup.sh"), what]).returncode)
    else:
        print(__doc__)
        raise SystemExit(2)


if __name__ == "__main__":
    main()
