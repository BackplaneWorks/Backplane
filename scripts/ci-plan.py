#!/usr/bin/env python3
"""What a ci.yml run does: which stacks it tests, and on whose machines (docs/ci.md).

ci.yml's `plan` job runs this and every other job reads its outputs; run it by hand to see what a change would start:

    git diff --name-only --no-renames origin/main... | scripts/ci-plan.py --event pull_request --paths - --runners "linux macos"

Output: key=value lines (the form $GITHUB_OUTPUT takes).

Stacks (true/false): host gpui browser guard voice android windows ios. A pull request runs the stacks its changed paths name (STACKS below). A push to
main, a run by hand, and a change that cannot be listed (--paths absent) run every stack: main is the backstop for whatever a path rule missed.

The change itself (scripts/ci-scope.py, --base and --head, in a whole checkout): for a pull request, the hub, the window, the guard and the voice helper are also
tested when a file outside their directory that they are built from or read changed; a Rust file where only comments changed, and prose, count as not changed; the hub, the window and the guard are tested on Linux, and on macOS and Windows only when code of that system changed; and the hub's tests are
narrowed when that is safe. compile (a space-separated list, or empty): what a pull request compiles besides, without running it: the crates Windows would not
test (`host gpui guard`, scripts/windows-check.sh) the hub's programs without their tests (`bins`), and the guard's own tests when only its audit of their sources needs them (`audit`). host_SYSTEM (true/false), window_on and guard_on (the job's matrix), hub_tests and hub_tests_elsewhere (a nextest filter; empty:
every test). Without --base, or for a file that cannot be judged: every system and every test. main always runs everything.

Runners (on_linux, on_macos, on_windows, on_light, on_ios): the JSON list of labels of our own machine for that work. on_light is the small Linux runner
that takes only jobs of seconds, so a plan never waits behind a build; on_ios is the Mac when the change touches the app, and on_light when `ios` only has
to say that it does not. There is no other answer: nothing here sends a job to GitHub's machines. The run stops (exit 2, with the reason) when
  * it is not trusted. Trusted: a push to main, a run by hand from main, or a pull request whose head branch is in this repository and whose author is a
    person. A fork's pull request, a bot's (Dependabot: third-party code) and a run from any other branch are never trusted: exactly what the guard's `ci`
    role takes. The wall is the guard on each runner (scripts/runner-guard.sh), which no workflow can change; this is how the run says why.
  * --runners (the repo variable CI_RUNNERS, "linux macos windows") does not name every system. A system is taken out of it while none of its machines can
    work; the run then fails at once and names it, instead of waiting a day in a queue.
--online (the runners GitHub lists, read with the CI_RUNNER_STATUS_TOKEN secret) adds a warning for a system whose runners are all off; its jobs wait for them.
"""
import argparse
import fnmatch
import importlib.util
import json
from pathlib import Path
import sys

REPO = "BackplaneWorks/Backplane"

# A path here changes what every job does.
EVERYTHING = [".github/workflows/ci.yml", ".github/workflows/ci-hub.yml", ".github/actions/**", "scripts/ci-plan.py", "scripts/ci-scope.py", "scripts/ios-keep.py"]

STACKS = {
    "host": ["native/host/**", "skills/**", "assets/**"],
    "gpui": ["native/gpui/**", "native/guard/src/appkeep.rs", "assets/**", "i18n/**"],
    "browser": ["native/gpui/**", "test/cef/**", "scripts/check-linux-archive.sh", "test/ci/check_linux_archive_test.sh"],
    "guard": ["native/guard/**", "native/host/src/update/**", "native/host/vendor/ed25519-compact/**"],
    "voice": ["native/voice/**", "native/logline.rs"],
    "android": ["mobile/android/**", "test/mobile/**", "i18n/**", "scripts/i18n-android.py", "scripts/check-android-i18n.py", "scripts/i18n-check.py"],
    "windows": ["native/host/**", "native/gpui/**", "skills/**", "assets/**", "test/windows/**"],
    "ios": ["mobile/ios/**", "mobile/shared/**", "schema/**", "i18n/**", "scripts/i18n-*.py",
            "scripts/check-ios-*.py", "scripts/mobile/ios-*.sh", "scripts/ios-*.sh", "scripts/mobile/asc_builds.py",
            ".github/workflows/testflight.yml", "test/e2e/ios/**", "test/mobile/**", "test/fixtures/**",
            "test/ci/testflight_test.sh", "test/ci/ios_stack_check_test.sh", "native/host/src/data/**", "native/host/src/present/**",
            "native/host/src/presenter.rs", "native/host/src/wire/**", "native/host/src/wire_dict.rs",
            "native/gpui/src/part.rs", "native/gpui/src/screens/timeline.rs"],
}

# Our machines, by the labels their runners register with (scripts/runners/setup-*). `backplane` is the CI fleet; a release or signing runner never has it.
LABELS = {
    "light": ["self-hosted", "linux", "x64", "backplane-light"],
    "linux": ["self-hosted", "linux", "x64", "backplane-trial"],
    "macos": ["self-hosted", "macos", "arm64", "backplane"],
    "ios": ["self-hosted", "macos", "arm64", "backplane-ios"],   # a Mac that takes nothing else of ci.yml: a merge waits for this job, never behind a build
    "windows": ["self-hosted", "windows", "x64", "backplane-trial"],
}
# main's own runs ask for this label instead on these systems: a pull request cannot take a machine that was started for main, and ours have both
MAIN = "backplane-main"
MAIN_ON = ("linux", "windows")
SYSTEMS = ("linux", "macos", "windows")


def matches(path, pattern):
    if pattern.endswith("/**"):
        return path.startswith(pattern[:-2])
    return fnmatch.fnmatchcase(path, pattern)


def stacks(event, paths):
    """paths: the changed paths, or None when they are not known."""
    if event != "pull_request" or paths is None or any(matches(p, e) for p in paths for e in EVERYTHING):
        return {name: True for name in STACKS}
    return {name: any(matches(p, pat) for p in paths for pat in pats) for name, pats in STACKS.items()}


def scope(event, paths, base, head):
    """What scripts/ci-scope.py says about a pull request's change, or None: everything."""
    if event != "pull_request" or paths is None or not base or any(matches(p, e) for p in paths for e in EVERYTHING):
        return None
    spec = importlib.util.spec_from_file_location("ci_scope", Path(__file__).with_name("ci-scope.py"))
    mod = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(mod)
        return mod.Change(base, head, paths)
    except Exception as e:  # noqa: BLE001  the planner never fails for it: more is tested
        print("::warning::ci-plan: the change could not be read (%s): every system and every test" % e, file=sys.stderr)
        return None


def systems(change):
    """{stack: the systems it is tested on}, for the stacks that run on more than one."""
    under = {"host": ["native/host/"], "gpui": ["native/gpui/"], "guard": ["native/guard/", "native/host/src/update/", "native/host/vendor/ed25519-compact/"]}
    if change is None:
        return {name: SYSTEMS for name in under}
    return {name: tuple(s for s in SYSTEMS if s == "linux" or s in change.systems(dirs)) for name, dirs in under.items()}


def compiled(todo, on, change):
    """What a pull request only compiles: Windows' build of each crate Windows does not test, and the hub's programs, which no test builds."""
    if change is None:
        return []
    out = [name for name in ("host", "gpui", "guard") if todo[name] and "windows" not in on[name]]
    if "host" in out and change.small():
        out.remove("host")   # the hub is not built with what changed
    if todo["host"] and not change.hub(True):
        out.append("bins")
    # the guard's audit of temporary paths walks the sources of both: half a minute, and no machine of its own for it
    if not todo["guard"] and any(p.endswith(".rs") and p.startswith(("native/host/src/", "native/gpui/src/")) for p in change.counted):
        out.append("audit")
    return out


def trusted(event, payload, ref):
    if event in ("push", "workflow_dispatch"):
        return ref == "refs/heads/main"
    if event != "pull_request":
        return False
    try:
        pr = payload["pull_request"]
        head, base, user = pr["head"]["repo"], pr["base"]["repo"], pr["user"]
        return (head["full_name"] == REPO and base["full_name"] == REPO and head["fork"] is False
                and user["type"] == "User" and not user["login"].endswith("[bot]"))
    except (KeyError, TypeError, AttributeError):
        return False


def online(listing, routes):
    """The systems with an online runner carrying all of the labels this run asks for, from GitHub's runner list."""
    up = set()
    for r in listing.get("runners", []):
        have = {l["name"].lower() for l in r.get("labels", [])}
        if r.get("status") == "online":
            up.update(s for s, want in routes.items() if set(want) <= have)
    return up


def route(event, payload, ref, runners):
    """Our labels per system, or a stop with the reason: never GitHub's machines."""
    want = {w.lower() for w in runners.replace(",", " ").split()}
    unknown = want - set(SYSTEMS)
    if unknown:
        stop("CI_RUNNERS names %s; it takes: %s" % (", ".join(sorted(unknown)), " ".join(SYSTEMS)))
    if not trusted(event, payload, ref):
        stop("not a trusted run (a fork's or a bot's pull request, a branch other than main, or an event that never runs on our machines): nothing is tested. "
             "Somebody here reads the change and pushes it from a branch of this repository (docs/ci.md).")
    off = [x for x in SYSTEMS if x not in want]
    if off:
        stop("no machine for %s: the repo variable CI_RUNNERS does not name it. No job falls back to GitHub's machines: bring one of ours up (docs/ci.md)." % ", ".join(off))
    if event == "pull_request":
        return dict(LABELS)
    return {s: [MAIN if s in MAIN_ON and x == "backplane" else x for x in have] for s, have in LABELS.items()}


def stop(why):
    print("::error::ci-plan: " + why, file=sys.stderr)
    raise SystemExit(2)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--event", required=True)
    ap.add_argument("--ref", default="", help="the ref the run is for (GITHUB_REF)")
    ap.add_argument("--event-path", help="GitHub's event payload (GITHUB_EVENT_PATH)")
    ap.add_argument("--paths", help="a file of changed paths, one a line ('-': stdin); absent: not known, every stack runs")
    ap.add_argument("--base", help="the commit the change is against, and --head the change: read by scripts/ci-scope.py")
    ap.add_argument("--head", default="HEAD")
    ap.add_argument("--runners", default="", help='the systems our machines take, e.g. "linux macos windows" (CI_RUNNERS)')
    ap.add_argument("--online", help="GitHub's runner list as JSON (GET repos/OWNER/REPO/actions/runners); absent or unreadable: not checked")
    a = ap.parse_args()

    payload = {}
    if a.event_path:
        try:
            payload = json.load(open(a.event_path, encoding="utf-8"))
        except (OSError, ValueError):
            payload = {}
    paths = None
    if a.paths:
        try:
            text = sys.stdin.read() if a.paths == "-" else open(a.paths, encoding="utf-8").read()
            paths = [p for p in text.splitlines() if p]
        except OSError:
            paths = None
    listing = None
    if a.online:
        try:
            listing = json.load(open(a.online, encoding="utf-8"))
            if not isinstance(listing.get("runners"), list):
                listing = None
        except (OSError, ValueError, AttributeError):
            listing = None

    routes = route(a.event, payload, a.ref, a.runners)
    change = scope(a.event, paths, a.base, a.head)
    todo = stacks(a.event, paths if change is None else change.counted)
    if change is not None:
        for name, crate in (("host", "native/host"), ("gpui", "native/gpui"), ("guard", "native/guard"), ("voice", "native/voice")):
            todo[name] = todo[name] or bool(change.reads(crate))
    on = systems(change)
    if change is not None and "windows" not in on["host"] + on["gpui"]:
        # the smoke test is the hub and the window on Windows: for its own files, and for code that is Windows'
        todo["windows"] = any(matches(p, "test/windows/**") for p in paths)
    todo = {k: k in ("host", "windows") for k in todo}   # TRIAL: the hub and the smoke test, on Windows
    on = {k: ("windows",) for k in on}
    for name, yes in todo.items():
        print("%s=%s" % (name, "true" if yes else "false"))
    for system in ("macos", "windows"):
        print("host_%s=%s" % (system, "true" if todo["host"] and system in on["host"] else "false"))
    for job, stack in (("window_on", "gpui"), ("guard_on", "guard")):
        rows = [{"os": s, "runner": json.dumps(routes[s], separators=(",", ":"))} for s in on[stack]]
        print("%s=%s" % (job, json.dumps({"include": rows}, separators=(",", ":"))))
    print("compile=%s" % " ".join(compiled(todo, on, change)))
    print("hub_tests=%s" % ("" if change is None else change.hub(True)))
    print("hub_tests_elsewhere=%s" % ("" if change is None else change.hub(False)))
    if not todo["ios"]:
        routes["ios"] = routes["light"]
    for system, labels in routes.items():
        print("on_%s=%s" % (system, json.dumps(labels, separators=(",", ":"))))
    if listing is not None:
        for system in LABELS:
            if system not in online(listing, routes):
                print("::warning::ci-plan: every %s runner of ours is off; its jobs wait until one is back" % system, file=sys.stderr)


if __name__ == "__main__":
    main()
