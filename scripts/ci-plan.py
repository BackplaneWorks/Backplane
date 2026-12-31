#!/usr/bin/env python3
"""What a ci.yml run does: which stacks it tests, and on whose machines (docs/ci.md).

ci.yml's `plan` job runs this and every other job reads its outputs; run it by hand to see what a change would start:

    git diff --name-only --no-renames origin/main... | scripts/ci-plan.py --event pull_request --paths - --runners "linux macos"

Output: key=value lines (the form $GITHUB_OUTPUT takes).

Stacks (true/false): host gpui browser guard android windows ios. A pull request runs the stacks its changed paths name (STACKS below). A push to
main, a run by hand, and a change that cannot be listed (--paths absent) run every stack: main is the backstop for whatever a path rule missed.

Runners (on_linux, on_macos, on_windows): the JSON list of labels of our own machine for that system, or empty for GitHub's. Ours is used only when
all of these hold:
  * the run is trusted: a push to main, a run by hand from main, or a pull request whose head branch is in this repository and whose author is a
    person. A fork's pull request, a bot's (Dependabot: third-party code) and a run from any other branch are never trusted: exactly what the
    guard's `ci` role takes, so a job is never sent to a runner that would refuse it. This is a courtesy to the fork, so its jobs do not sit in a queue; the wall is
    the guard on each runner (scripts/runner-guard.sh), which no workflow can change.
  * the system is named in --runners (the repo variable CI_RUNNERS, e.g. "linux macos windows"; unset: everything on GitHub's);
  * --prefer is not "hosted" (a run by hand can choose), and for a pull request --pr-runners is not "off" (the variable CI_PR_RUNNERS);
  * when --online is given (the runners GitHub lists, read with the CI_RUNNER_STATUS_TOKEN secret): a runner with those labels is online. Without it
    the variable is taken at its word, and a job for a machine that is off waits in the queue.
--prefer self-hosted with a system that is not available is an error (exit 2), never a silent fall back.
"""
import argparse
import fnmatch
import json
import sys

REPO = "BackplaneWorks/Backplane"

# A path here changes what every job does.
EVERYTHING = [".github/workflows/ci.yml", ".github/workflows/ci-hub.yml", ".github/actions/**", "scripts/ci-plan.py"]

STACKS = {
    "host": ["native/host/**", "skills/**", "assets/**"],
    "gpui": ["native/gpui/**", "native/guard/src/appkeep.rs", "assets/**", "i18n/**"],
    "browser": ["native/gpui/**", "test/cef/**", "scripts/check-linux-archive.sh", "test/ci/check_linux_archive_test.sh"],
    "guard": ["native/guard/**", "native/host/src/update/**", "native/host/vendor/ed25519-compact/**"],
    "android": ["mobile/android/**", "test/mobile/**", "i18n/**", "scripts/i18n-android.py", "scripts/check-android-i18n.py", "scripts/i18n-check.py"],
    "windows": ["native/host/**", "native/gpui/**", "skills/**", "assets/**", "test/windows/**"],
    "ios": ["mobile/ios/**", "scripts/mobile/ios-unit-tests.sh", "scripts/mobile/ios-stack-check.sh", "test/e2e/ios/stack/**", "i18n/**", "scripts/i18n-check.py", "scripts/i18n-ios.py", "scripts/check-ios-i18n.py",
            "test/mobile/**", "test/fixtures/voice-edits.json"],
}

# Our machines, by the labels their runners register with (scripts/runners/setup-*). `backplane` is the CI fleet; a release or signing runner never has it.
LABELS = {
    "linux": ["self-hosted", "linux", "x64", "backplane"],
    "macos": ["self-hosted", "macos", "arm64", "backplane"],
    "windows": ["self-hosted", "windows", "x64", "backplane"],
}


def matches(path, pattern):
    if pattern.endswith("/**"):
        return path.startswith(pattern[:-2])
    return fnmatch.fnmatchcase(path, pattern)


def stacks(event, paths):
    """paths: the changed paths, or None when they are not known."""
    if event != "pull_request" or paths is None or any(matches(p, e) for p in paths for e in EVERYTHING):
        return {name: True for name in STACKS}
    return {name: any(matches(p, pat) for p in paths for pat in pats) for name, pats in STACKS.items()}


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


def online(listing):
    """The systems with an online runner carrying all of that system's labels, from GitHub's runner list."""
    up = set()
    for r in listing.get("runners", []):
        have = {l["name"].lower() for l in r.get("labels", [])}
        if r.get("status") == "online":
            up.update(s for s, want in LABELS.items() if set(want) <= have)
    return up


def route(event, payload, ref, runners, prefer, pr_runners, listing):
    want = {w.lower() for w in runners.replace(",", " ").split()}
    unknown = want - set(LABELS)
    if unknown:
        raise SystemExit("ci-plan: CI_RUNNERS names %s; it takes: %s" % (", ".join(sorted(unknown)), " ".join(LABELS)))
    ours = set(want)
    why = "CI_RUNNERS"
    if not trusted(event, payload, ref):
        ours, why = set(), "not a trusted run (a fork's or a bot's pull request, a branch other than main, or an event that never runs on our machines)"
    elif prefer == "hosted":
        ours, why = set(), "asked for GitHub's machines"
    elif event == "pull_request" and pr_runners == "off":
        ours, why = set(), "CI_PR_RUNNERS=off"
    elif listing is not None:
        ours &= online(listing)
        why = "CI_RUNNERS, and online"
    if prefer == "self-hosted" and ours != set(LABELS):
        raise SystemExit("ci-plan: asked for our machines, but not all are available (%s): have %s" % (why, " ".join(sorted(ours)) or "none"))
    return {s: (LABELS[s] if s in ours else None) for s in LABELS}, why


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--event", required=True)
    ap.add_argument("--ref", default="", help="the ref the run is for (GITHUB_REF)")
    ap.add_argument("--event-path", help="GitHub's event payload (GITHUB_EVENT_PATH)")
    ap.add_argument("--paths", help="a file of changed paths, one a line ('-': stdin); absent: not known, every stack runs")
    ap.add_argument("--runners", default="", help='the systems our machines take, e.g. "linux macos windows" (CI_RUNNERS)')
    ap.add_argument("--prefer", default="auto", choices=["auto", "hosted", "self-hosted", ""])
    ap.add_argument("--pr-runners", default="", help='"off": pull requests stay on GitHub\'s machines (CI_PR_RUNNERS)')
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

    for name, on in stacks(a.event, paths).items():
        print("%s=%s" % (name, "true" if on else "false"))
    routes, why = route(a.event, payload, a.ref, a.runners, a.prefer or "auto", a.pr_runners.strip().lower(), listing)
    for system, labels in routes.items():
        print("on_%s=%s" % (system, json.dumps(labels, separators=(",", ":")) if labels else ""))
    said = ", ".join("%s: %s" % (s, "ours" if l else "GitHub's") for s, l in routes.items())
    print("ci-plan: %s (%s)" % (said, why), file=sys.stderr)


if __name__ == "__main__":
    main()
