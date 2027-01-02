#!/usr/bin/env python3
"""Linux CI runners on Boats, started when a job would wait (docs/ci.md, "More machines when jobs wait").

  pool.py serve      look for waiting Linux jobs of trusted CI runs every few seconds, and start one Boat a job. Run by a systemd user unit:
  pool.py install    copy this and what it needs to ~/.local/share/bp-ci, write the units bp-ci-pool.service and bp-ci-base.timer, start them
  pool.py status     the Boats there are, and what CI used in the last day
  pool.py base       make the snapshot every CI Boat starts from (scripts/ci-boat/base.sh): about 20 minutes; the timer bp-ci-base does it once a day

A CI Boat registers with the label its job asks for, for one job (GitHub's just-in-time configuration: one runner, one job, no token on the
machine). Whichever is free first takes the job, ours or a Boat. So nothing in a workflow names a Boat, and when Boat, the plan's hours or this
program is not there, the job waits for our own machine as it always did: that is the fallback, and the log says why no Boat was started.

A copy of the base takes one to five minutes until its disk is there, and a Boat that was stopped after that is back in two seconds. So a few stand ready:
made, waited for, stopped (a stopped one uses no hours), and woken for a few seconds every 8 minutes, or their disk would have to come again. A waiting job gets
one of them; each gets one job, and is erased.

What bounds it: after its job a Boat switches itself off and this program erases it with its snapshots; its TTL switches it off when both fail, and the next
start of this program erases what it finds. At most BP_CI_BOATS at once, BP_CI_BOAT_HOURS VM-hours a day, and none once the plan has under BP_CI_BOAT_RESERVE VM-hours left or a start would
cost money. Only runs the runners would take get one: this repository's own, by a person. The wall is still the guard on the runner itself.
Settings: ~/.config/bp-ci/pool.env (KEY=value), then the environment. Log: the journal. Each Boat's job, time and use: ~/.local/state/bp-ci/boats.jsonl
"""
import concurrent.futures
import json
import os
import pathlib
import secrets
import shlex
import shutil
import subprocess
import sys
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
DEFAULTS = {"BP_CI_BOATS": "10", "BP_CI_BOAT_TYPE": "", "BP_CI_BOAT_TTL": "4800", "BP_CI_BOAT_IDLE": "300", "BP_CI_READY": "6", "BP_CI_BOAT_HOURS": "120",
            "BP_CI_BOAT_RESERVE": "300", "BP_CI_BOAT_BASE": "bp-ci-base", "BP_CI_POLL": "6", "BP_CI_GH_USER": ""}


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


MAKING = 4   # copies of the base made at once: they share the line their disks come over


def plan(queued, coming, running, parked, making, active, most, ready, left, allowed):
    """(Boats to give to main's jobs, to the others', how many to make). queued, coming: a pair each, the waiting jobs and the Boats that were given one and
    have not taken it yet. running, parked: Boats whose disk is there, still on or stopped. left: starts the plan has; a copy of the base is one, a resume is none. active: Boats with a job or on their way to one."""
    if not allowed:
        return 0, 0, 0
    room = max(0, min(most - active, running + parked))
    need = [max(0, q - c) for q, c in zip(queued, coming)]
    main = min(need[0], room)
    others = min(need[1], room - main)
    want = ready + min(sum(need) - main - others, max(0, most - active - main - others))
    return main, others, max(0, min(want - (running + parked - main - others) - making, MAKING - making, left))


STANDS = 480   # seconds a stopped Boat stands before it is woken for a moment: after 9 minutes its disk was still on its machine, after 11 it had to come again


def stale(parked, now, busy):
    """The Boats to wake, those that stood longest first; two at once, so the others can take a job meanwhile."""
    return sorted((b for b in parked if not b["on"] and now - b.get("stood", 0) > STANDS), key=lambda b: b.get("stood", 0))[:max(0, 2 - busy)]


def starts_left(limits):
    """(how many more Boats the plan starts now, the window that says so). Everything on this account shares it: other projects' CI as well."""
    windows = (limits or {}).get("starts") or {}
    left = [(w["remaining"], name) for name, w in windows.items() if isinstance(w, dict) and isinstance(w.get("remaining"), int)]
    return min(left, default=(0, "hour"))


def refusal(limits, used_today, cfg):
    """Why no Boat may start now, or None."""
    if not limits:
        return "Boat's limits cannot be read"
    if starts_left(limits)[0]:   # at 0 none is made, and those that stand ready still go: a resume is no start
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


def mains_alone(used_today, cfg):
    """The last quarter of a day's hours is main's: pull requests' jobs wait for our own machine then."""
    return used_today >= 0.75 * float(cfg["BP_CI_BOAT_HOURS"])


def over(box, now, ttl, idle):
    """Why this Boat is to be deleted, or None."""
    if box.get("state") in ("stopped", "archived", "error"):
        return "it is off"
    if box.get("done"):
        return box.get("why") or "its job ended"
    if now - box["born"] > ttl:
        return "its time is up"
    if not box.get("job") and now - box["born"] > idle + 120:
        return "no job came"
    return None


# ---- Boat and GitHub

def boat(*args, timeout=120):
    exe = shutil.which("boat") or str(pathlib.Path.home() / ".ascii/bin/boat")
    try:
        r = subprocess.run([exe, "--no-update", *args], capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        raise RuntimeError("boat %s: no answer in %d s" % (args[0], timeout)) from None   # never the command itself: it can hold a runner's configuration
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
        self.workers = concurrent.futures.ThreadPoolExecutor(24)
        self.limits, self.limits_at, self.paused, self.base_at, self.failed = None, 0, 0, 0, 0
        # Boats without a job, whose disk is there; and what is on its way, future: name (to make, to park), (box, for main) (to give)
        self.parked, self.making, self.parking, self.giving = [], {}, {}, {}
        STATE.mkdir(parents=True, exist_ok=True)
        self.ledger = STATE / "boats.jsonl"
        self.kept_file, self.kept = STATE / "boats-now.json", None
        try:
            now = json.loads(self.kept_file.read_text())
            self.parked, self.boxes = now["parked"], {b["name"]: b for b in now["used"]}
        except (OSError, ValueError, KeyError):
            pass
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

    def type(self):
        return ["--type", self.cfg["BP_CI_BOAT_TYPE"]] if self.cfg["BP_CI_BOAT_TYPE"] else []

    def make(self, name):
        """A copy of the base, on, with its disk there. Without a job or a runner yet: nothing of ours is on it."""
        box = None
        try:
            base = self.base_id()
            out = boat("new", "--from", self.cfg["BP_CI_BOAT_BASE"], "--no-env", "--inbound", "boat-only", *self.type(),
                       "--ttl", "1500", "--name", "bp-ci-" + name, "--label", "bp-ci=linux", "--json", timeout=180)
            box = {"name": name, "id": last_json(out)["id"], "born": time.time(), "state": "ready", "base": base, "on": True}
            self.whole(box)
            log("made %s %s in %d s" % (name, box["id"], time.time() - box["born"]))
            return box
        except Exception as e:  # noqa: BLE001
            return (box, e)

    def run(self, box, command):
        try:
            return json.loads(boat("exec", box, "--timeout", "20", "--json", command, timeout=60)).get("stdout") or ""
        except (RuntimeError, ValueError, subprocess.TimeoutExpired):
            time.sleep(3)
            return ""

    def whole(self, box):
        """Wait until its disk is there."""
        end = time.time() + 1200
        while "here" not in self.run(box["id"], "test -e /var/lib/ascii-lazy/hydration-done && echo here || sleep 4"):
            if time.time() > end:
                raise RuntimeError("the disk of %s was not there after 20 minutes" % box["name"])

    def wake(self, box):
        """Resume it and stop it again, a few seconds: its disk stays where it is for another while."""
        try:
            boat("resume", box["id"], "--no-env", "--no-wait", *self.type(), "--ttl", "1500", "--json")
            self.whole(box)
        except Exception as e:  # noqa: BLE001
            return (box, e)
        return self.park(box)

    def park(self, box):
        """Stop it: it is back in seconds, and uses no hours until then."""
        try:
            boat("stop", box["id"], "--json")
            for _ in range(60):
                if json.loads(boat("info", box["id"], "--json"))["sandbox"]["state"] in ("stopped", "archived"):
                    return {**box, "on": False, "stood": time.time()}
                time.sleep(2)
            raise RuntimeError("%s did not stop" % box["name"])
        except Exception as e:  # noqa: BLE001
            return (box, e)

    def give(self, box, main):
        """A Boat with its disk there takes one job: it is resumed, and gets the one-time configuration of one runner."""
        name = box["name"]
        made = None
        try:
            if not box["on"]:
                boat("resume", box["id"], "--no-env", "--no-wait", *self.type(), "--ttl", self.cfg["BP_CI_BOAT_TTL"], "--json")
            else:
                boat("extend", box["id"], "--ttl", self.cfg["BP_CI_BOAT_TTL"], "--json")
            jit = self.gh.call("POST", "actions/runners/generate-jitconfig", {"name": name, "runner_group_id": 1, "labels": [*LABELS[:-1], MAIN if main else LABEL], "work_folder": "_work"})
            made = jit["runner"]["id"]
            # `boat files` is closed on a Boat that takes no connections, so a command writes them. The configuration is good for one runner, and used up seconds later
            put = json.loads(boat("exec", box["id"], "--timeout", "60", "--json", "umask 077; printf %%s %s > /tmp/bp-jit && printf %%s %s > /tmp/bp-name"
                                  % (shlex.quote(jit["encoded_jit_config"]), shlex.quote(name))))
            if put.get("exitCode") != 0:
                raise RuntimeError("%s did not take its configuration" % name)
            boat("exec", box["id"], "--detach", "--json", "sudo -n env BP_CI_IDLE=%d /opt/bp/start.sh > /tmp/bp-start.log 2>&1" % int(self.cfg["BP_CI_BOAT_IDLE"]))
            log("started", name, box["id"], "for main" if main else "for a pull request")
            return {**box, "runner": made, "main": main}
        except Exception as e:  # noqa: BLE001  whatever went wrong, the job is still our own machine's
            return ({**box, "runner": made}, e)

    def base_id(self):
        """Which snapshot the base's name stands for now."""
        for x in json.loads(boat("snapshots", "--json"))["named"]:
            if x["name"] == self.cfg["BP_CI_BOAT_BASE"]:
                return x["snapshotId"]
        raise RuntimeError("there is no base %s (pool.py base)" % self.cfg["BP_CI_BOAT_BASE"])

    def keep(self):
        """Which Boats stand ready and which have been given a job, for the next start of this program. A Boat that is in neither list is erased, never used."""
        text = json.dumps({"parked": [b for b in self.parked if not b["on"]], "used": list(self.boxes.values()) + [b for b, _ in self.giving.values()]})
        if text != self.kept:
            new = self.kept_file.with_suffix(".new")
            new.write_text(text)
            new.replace(self.kept_file)
            self.kept = text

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
        known = {b["name"] for b in self.parked} | set(self.making.values()) | set(self.parking.values()) | {b["name"] for b, _ in self.giving.values()}
        for x in json.loads(boat("list", "--label", "bp-ci=linux", "--json"))["sandboxes"]:
            name = (x.get("name") or "")[len("bp-ci-"):]
            if x.get("state") in ("deleted", "deleting") or not name.startswith("boat-") or name in known:
                continue
            # one that is given a job is written down before (keep): any other was being made when this program ended, and has nothing on it
            box = self.boxes.setdefault(name, {"name": name, "id": x["id"], "born": time.time(), "done": True, "why": "left from before a restart"})
            box["state"] = x["state"]

    def jobs(self):
        out = []
        for status in ("queued", "in_progress"):
            for run in self.gh.call("GET", "actions/runs?per_page=50&status=" + status)["workflow_runs"]:
                if trusted(run) and recent(run, time.time()):
                    for j in self.gh.call("GET", "actions/runs/%d/jobs?per_page=100" % run["id"])["jobs"]:
                        out.append({**j, "of_main": run.get("event") != "pull_request"})
        return out

    def tick(self, now):
        jobs = self.jobs()
        self.windows.tick(jobs, now)
        self.arrived(now)
        if now - self.limits_at > (120 if starts_left(self.limits)[0] > 30 else 30):
            self.limits_at = now
            try:
                self.limits = json.loads(boat("limits", "--json", timeout=40))
            except (RuntimeError, ValueError, subprocess.TimeoutExpired):
                self.limits = None
            self.listed()   # before the jobs are looked at: a Boat an earlier run of this program left may be in the middle of one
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
        for box in list(self.boxes.values()):
            why = over(box, now, int(self.cfg["BP_CI_BOAT_TTL"]), int(self.cfg["BP_CI_BOAT_IDLE"]))
            if why and self.end(box, why):
                del self.boxes[box["name"]]
        queue = list(waiting(jobs))
        used = self.used(now - 86400)
        no = refusal(self.limits, used, self.cfg)
        kept = mains_alone(used, self.cfg)
        self.say("kept", "three quarters of the day's %s VM-hours are used: Boats for main's jobs alone" % self.cfg["BP_CI_BOAT_HOURS"] if kept else None)
        self.say("no", no and "no Boats: %s. Linux jobs wait for our own machine" % no)
        starts, window = starts_left(self.limits)
        self.say("starts", None if starts or not self.limits else "the account's Boat starts of this %s are used up: no new Boats until it frees up, only those that stand ready" % window)
        if now - self.base_at > 300 and self.parked:
            self.base_at, base = now, self.base_id()
            for box in [b for b in self.parked if b["base"] != base]:
                self.parked.remove(box)
                self.end(box, "there is a newer base")
        idle = [b.get("main") for b in self.boxes.values() if not b.get("job")] + [main for _, main in self.giving.values()]
        running = [b for b in self.parked if b["on"]]
        if kept:   # main's own by its run, not by its label: a main run from before the label counts too
            queue[1] = [j for j in queue[1] if j.get("of_main")]
        new = plan([len(q) for q in queue], (idle.count(True), len(idle) - idle.count(True)), len(running), len(self.parked) - len(running), len(self.making) + len(self.parking),
                   len(self.boxes) + len(self.giving), int(self.cfg["BP_CI_BOATS"]), int(self.cfg["BP_CI_READY"]), starts, not no and now >= self.paused)
        if new[0] + new[1]:
            log("waiting Linux jobs: %d of main, %d of pull requests; %d Boats ready" % (len(queue[0]), len(queue[1]), len(self.parked)))
        for main in [True] * new[0] + [False] * new[1]:
            box = running.pop() if running else max((b for b in self.parked if not b["on"]), key=lambda b: b.get("stood", 0))
            self.parked.remove(box)
            box = {**box, "main": main, "born": now}
            self.boxes[box["name"]] = box
            self.keep()   # before it is resumed: whatever happens now, it is never given a second job
            del self.boxes[box["name"]]
            self.giving[self.workers.submit(self.give, box, main)] = (box, main)
        for _ in range(new[2]):
            name = "boat-" + secrets.token_hex(4)
            self.making[self.workers.submit(self.make, name)] = name
        for box in running:
            self.parked.remove(box)
            self.parking[self.workers.submit(self.park, box)] = box["name"]
        for box in stale(self.parked, now, len(self.parking)) if not no else []:
            self.parked.remove(box)
            self.parking[self.workers.submit(self.wake, box)] = box["name"]
        self.keep()

    def arrived(self, now):
        """What the workers finished."""
        for kind in (self.making, self.parking, self.giving):
            for f in [f for f in kind if f.done()]:
                del kind[f]
                got = f.result()
                if isinstance(got, dict):
                    self.say("start", None)
                    if kind is self.giving:
                        self.failed = 0
                        self.boxes[got["name"]] = {**got, "born": now, "state": "ready"}
                    else:
                        self.parked.append(got)
                    continue
                box, why = got
                full = "rate_limited" in str(why)   # somebody else took the last starts since we asked: ask again
                self.failed += not full   # what fails again and again uses up the day's starts: wait longer each time
                self.paused, self.limits_at = now + (20 if full else min(1800, 30 * 2 ** (self.failed - 1))), 0 if full else self.limits_at
                self.say("start", "no Boat (%s): the job waits for our own Linux machine; trying again" % " ".join(str(why).split())[:200])
                if box:
                    self.boxes[box["name"]] = {**box, "done": True, "why": "it could not be used"}   # erased with the next look

    def serve(self):
        import signal
        stop = []
        for s in (signal.SIGTERM, signal.SIGINT):
            signal.signal(s, lambda *_: stop.append(1))
        log("serving: at most %s Boats (%s), %s VM-hours a day" % (self.cfg["BP_CI_BOATS"], self.cfg["BP_CI_BOAT_TYPE"] or "of Boat's own size", self.cfg["BP_CI_BOAT_HOURS"]))
        while not stop:
            t = time.time()
            try:
                self.tick(t)
                self.say("bad", None)
            except Exception as e:  # noqa: BLE001  the next poll is the retry
                self.say("bad", "a poll failed: %s" % str(e)[:200])
            while not stop and time.time() - t < float(self.cfg["BP_CI_POLL"]):
                time.sleep(0.5)
        # what runs goes on without this program: each Boat switches itself off after its job, and the next `serve` finds it. Not waited for: a copy being made
        # takes minutes, and while this program is away no job gets a Boat. What was being given a job is written down
        self.keep()
        sys.stderr.flush()
        os._exit(0)


def main():
    cfg = settings()
    what = sys.argv[1] if len(sys.argv) > 1 else ""
    if what == "serve":
        Pool(cfg).serve()
    elif what == "status":
        pool = Pool(cfg)
        print("%d ready: %s" % (len(pool.parked), " ".join(b["name"] for b in pool.parked)))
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
