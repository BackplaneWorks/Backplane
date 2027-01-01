#!/usr/bin/env python3
"""The Azure VM for waiting Windows jobs (docs/ci.md, "More machines when jobs wait"), driven by scripts/ci-boat/pool.py's loop.

Our own Windows machine takes the jobs it can; when one has waited BP_CI_AZURE_AFTER seconds the VM is started, and its runner, which has the same labels,
takes the next. It is deallocated when it has had no job for BP_CI_AZURE_IDLE seconds and none waits. Money: what the VM used in any 24 hours, at the price
in Azure's price list, its disk included, never passes BP_CI_AZURE_DOLLARS: no start without 30 minutes of room, and at the limit it is deallocated whatever
it does; the job then goes to our own machine when it is run again. Each start and renewal writes the time the VM may run to into its tag bp-ci-until, never
past what the money buys, and a timer in Azure ends the VM there when this program does not (scripts/ci-azure/lease-timer.sh).
Every hour used: ~/.local/state/bp-ci/azure.jsonl
"""
import json
import os
import pathlib
import subprocess
import time
import urllib.parse
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent
LABEL = os.environ.get("BP_CI_LABEL") or "backplane"   # as in pool.py
MAIN = LABEL + "-main"   # what main's own runs ask for (MAIN in scripts/ci-plan.py)
LABELS = {"self-hosted", "windows", "x64", LABEL, MAIN}
DEFAULTS = {"BP_CI_AZURE": "0", "BP_CI_AZURE_DOLLARS": "10", "BP_CI_AZURE_AFTER": "45", "BP_CI_AZURE_IDLE": "240", **dict.fromkeys(("BP_CI_AZURE_RUNNER", "BP_CI_AZURE_SIZE", "BP_CI_AZURE_LOCATION", "BP_CI_AZURE_PRICE", "BP_CI_AZURE_DISK_DAY"), "")}   # ours, in ~/.config/bp-ci/pool.env alone
LEASE = 60 * 60


def waiting(jobs):
    return [j for j in jobs if j.get("status") == "queued" and (got := {x.lower() for x in j.get("labels", [])}) & {LABEL, MAIN} and "windows" in got and got <= LABELS]


def spent(spans, now, price, disk_day):
    """Dollars in the 24 hours before now. spans: [start, end] of every time the VM ran; end None: it runs."""
    since = now - 86400
    hours = sum(max(0, min(now, e if e else now) - max(since, s)) for s, e in spans) / 3600
    return hours * price + disk_day


def decide(now, running, queued_since, last_work, used, cfg):
    """start, stop, renew or None. used: dollars in the last 24 hours."""
    limit, price = float(cfg["BP_CI_AZURE_DOLLARS"]), float(cfg["price"])
    if running:
        if used + price * 120 / 3600 >= limit:
            return "stop"
        return "stop" if now - last_work > float(cfg["BP_CI_AZURE_IDLE"]) else "renew"
    if queued_since and now - queued_since >= float(cfg["BP_CI_AZURE_AFTER"]) and used + price / 2 <= limit:
        return "start"
    return None


def lease_end(now, used, price, limit):
    """Until when the VM may run without a renewal: an hour, or what the money still buys."""
    return now + max(0, min(LEASE, (limit - used) / price * 3600))


def list_price(size, location, fallback):
    """The pay-as-you-go price of an hour with Windows, from Azure's public price list."""
    q = "armRegionName eq '%s' and armSkuName eq '%s' and priceType eq 'Consumption'" % (location, size)
    try:
        with urllib.request.urlopen("https://prices.azure.com/api/retail/prices?$filter=" + urllib.parse.quote(q), timeout=30) as r:
            for i in json.load(r)["Items"]:
                if i["productName"].endswith("Windows") and not any(w in i["skuName"] for w in ("Spot", "Low")) and i["unitOfMeasure"] == "1 Hour":
                    return float(i["retailPrice"])
    except (OSError, ValueError, KeyError):
        pass
    return fallback


class Windows:
    def __init__(self, cfg, state_dir, log, workers, gh=None):
        self.cfg = {**DEFAULTS, **{k: v for k, v in cfg.items() if k in DEFAULTS}}
        self.on = self.cfg["BP_CI_AZURE"] == "1"
        self.log, self.workers, self.file = log, workers, state_dir / "azure.jsonl"
        self.spans, self.since, self.last_work, self.renewed, self.paused = [], None, time.time(), 0, 0
        self.running, self.doing, self.looked = None, None, 0
        self.gh, self.id, self.main_only = gh, None, None
        missing = [k for k, v in self.cfg.items() if not v]
        if self.on and missing:   # no price, no limit: then nothing starts
            self.on = False
            log("no Azure VM: %s not set in pool.env. Windows jobs wait for our own machine" % ", ".join(missing))
        if not self.on:
            return
        self.cfg["price"] = list_price(self.cfg["BP_CI_AZURE_SIZE"], self.cfg["BP_CI_AZURE_LOCATION"], float(self.cfg["BP_CI_AZURE_PRICE"]))
        try:
            for line in self.file.read_text(encoding="utf-8").splitlines():
                r = json.loads(line)
                if "start" in r:
                    self.spans.append([r["start"], None])
                elif self.spans and "end" in r:
                    self.spans[-1][1] = r["end"]
        except (OSError, ValueError):
            pass
        log("Azure for Windows: $%.3f an hour, at most $%s in 24 hours" % (self.cfg["price"], self.cfg["BP_CI_AZURE_DOLLARS"]))

    def vm(self, *args):
        r = subprocess.run(["bash", str(HERE / "vm.sh"), *map(str, args)], capture_output=True, text=True, timeout=600, stdin=subprocess.DEVNULL)
        if r.returncode:
            raise RuntimeError("az %s: %s" % (args[0], r.stderr.strip().replace("\n", " ")[-300:]))
        return r.stdout.strip()

    def note(self, **what):
        with self.file.open("a", encoding="utf-8") as f:
            f.write(json.dumps({k: int(v) if k in ("start", "end") else v for k, v in what.items()}) + "\n")

    def used(self, now):
        return spent(self.spans, now, self.cfg["price"], float(self.cfg["BP_CI_AZURE_DISK_DAY"]))

    def seen(self, state, now):
        """What Azure says the VM is: also a start or a stop that was not ours."""
        on = state not in ("deallocated", "deallocating", "")   # stopped but not deallocated is paid for
        if on and not (self.spans and self.spans[-1][1] is None):
            self.spans.append([now, None])
            self.note(start=now)
            self.last_work = now
        if not on and self.spans and self.spans[-1][1] is None:
            self.spans[-1][1] = now
            self.note(end=now, hours=round((now - self.spans[-1][0]) / 3600, 3), dollars=round((now - self.spans[-1][0]) / 3600 * self.cfg["price"], 3))
            self.log("the Azure VM is deallocated: it ran %.0f minutes, $%.2f in the last 24 hours" % ((now - self.spans[-1][0]) / 60, self.used(now)))
        self.running = on

    def act(self, what, now):
        if what == "start":
            self.log("a Windows job waits: starting the Azure VM ($%.2f used in the last 24 hours)" % self.used(now))
            self.spans.append([now, None])   # paid from the moment it is asked for, as far as the limit goes
            self.note(start=now)
            self.vm("start")
        elif what == "stop":
            self.vm("stop")
        if what != "stop":
            self.vm("lease", int((lease_end(now, self.used(now), self.cfg["price"], float(self.cfg["BP_CI_AZURE_DOLLARS"])) - now) / 60))
        return self.vm("state")

    def main_first(self, yes):
        """While a job of main waits, the VM's runner gives up the label pull requests ask for, so its next job is main's."""
        if yes == self.main_only:
            return
        try:
            if self.id is None:
                self.id = next(r["id"] for r in self.gh.call("GET", "actions/runners?per_page=100")["runners"] if r["name"] == self.cfg["BP_CI_AZURE_RUNNER"])
            if yes:
                self.gh.call("DELETE", "actions/runners/%d/labels/%s" % (self.id, LABEL))
            else:
                self.gh.call("POST", "actions/runners/%d/labels" % self.id, {"labels": [LABEL]})
        except (RuntimeError, OSError, StopIteration) as e:
            if "404" not in str(e):   # 404: it has no such label already
                self.log("the Azure runner's labels: %s" % (str(e) or "GitHub does not list it"))
        self.main_only = yes

    def tick(self, jobs, now):
        if not self.on:
            return
        if self.doing and self.doing.done():
            f, self.doing = self.doing, None
            try:
                self.seen(f.result(), now)
            except (RuntimeError, subprocess.TimeoutExpired) as e:
                self.paused = now + 300
                self.looked = 0
                self.log("the Azure VM: %s. Windows jobs wait for our own machine; trying again in 5 minutes" % e)
        queue = waiting(jobs)
        self.main_first(any(MAIN in {x.lower() for x in j["labels"]} for j in queue))
        self.since = (self.since or now) if queue else None
        if queue or any(j.get("runner_name") == self.cfg["BP_CI_AZURE_RUNNER"] and j.get("status") == "in_progress" for j in jobs):
            self.last_work = now
        if self.doing:
            return
        if self.running is None or now - self.looked > 120:
            self.looked = now
            self.doing = self.workers.submit(self.vm, "state")
            return
        what = decide(now, self.running, self.since, self.last_work, self.used(now), self.cfg)
        if what == "renew":
            if now - self.renewed < LEASE / 4:
                return
            self.renewed = now
        elif what == "start":
            if now < self.paused:
                return
            self.renewed = self.last_work = now
        if what:
            self.doing = self.workers.submit(self.act, what, now)
