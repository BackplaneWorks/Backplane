#!/usr/bin/env python3
"""Does a green `ios` of this pull request still hold after a rebase? (docs/ci.md, "Required iOS check")

main takes a pull request only when `ios` is green on exactly the commit that lands, and every merge makes the other ones rebase. So ci.yml's `plan` asks
here when the change touches the app; on a yes the `ios` job says so within seconds instead of testing the same app again. A yes needs all of this:
  * an earlier head of this branch whose latest `ios`, made by GitHub Actions, ended in `success`. A failed, cancelled, skipped or unfinished one is none,
    and no head after it has failed.
  * the same change: git patch-id --verbatim (white space counts) of that head and of this one, each against where it left main.
  * no commit main gained since touches a path of the iOS stack in scripts/ci-plan.py, or one that changes what every job does.
  * that head and the tree tested now differ in no such path: the app, its inputs and its checks are the same bytes.
Anything else, an error included, is a no: the whole `ios` runs. Prints ios=kept, on_ios=[light runner] and ios_from=SHA (for $GITHUB_OUTPUT), or nothing; why is on stderr.

    scripts/ios-keep.py --branch BRANCH        HEAD is the pull request's merge commit: main first, the branch's head second
"""
import argparse
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
from urllib.parse import quote

spec = importlib.util.spec_from_file_location("ci_plan", Path(__file__).with_name("ci-plan.py"))
ci_plan = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ci_plan)
ACTIONS = 15368   # the GitHub Actions app, the one the ruleset on main asks for


def run(*args, stdin=None):
    return subprocess.run(args, input=stdin, stdout=subprocess.PIPE, check=True, timeout=120).stdout


def git(*args, **kw):
    return run("git", *args, **kw).decode("utf-8", "surrogateescape").strip()


def api(path):
    return json.loads(run("gh", "api", path))


def touches_ios(names):
    return ci_plan.stacks("pull_request", [n for n in names.splitlines() if n])["ios"]


def change(base, head):
    """One id of the change base..head, white space and binary files included."""
    out = git("patch-id", "--verbatim", stdin=run("git", "diff", "--no-renames", "--full-index", "--binary", base, head))
    return out.split()[0] if out else None


def result(sha):
    """How the newest `ios` of this commit ended; None while there is none or it is not finished."""
    found = [c for c in api(f"repos/{ci_plan.REPO}/commits/{sha}/check-runs?check_name=ios&filter=latest")["check_runs"]
             if c["name"] == "ios" and c["app"]["id"] == ACTIONS]
    newest = max(found, key=lambda c: c["id"], default=None)
    return newest["conclusion"] if newest and newest["status"] == "completed" else None


def keeps(sha, main, head):
    """None, or why the result of `sha` does not hold for `head` on `main`."""
    left = git("merge-base", main, sha)
    mine = change(git("merge-base", main, head), head)
    if mine is None or change(left, sha) != mine:
        return "another change"
    if touches_ios(git("log", "--first-parent", "-m", "--no-renames", "--format=", "--name-only", f"{left}..{main}")):
        return "main has gained a change to the app or its checks"
    if touches_ios(git("diff", "--no-renames", "--name-only", sha, "HEAD")):
        return "the app or its checks differ"
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--branch", required=True)
    args = ap.parse_args()
    main_tip, head = git("rev-parse", "HEAD^1"), git("rev-parse", "HEAD^2")
    runs = api(f"repos/{ci_plan.REPO}/actions/workflows/ci.yml/runs?branch={quote(args.branch, safe='')}&event=pull_request&per_page=40")["workflow_runs"]
    heads = list(dict.fromkeys(r["head_sha"] for r in runs if (r.get("head_repository") or {}).get("full_name") == ci_plan.REPO and r["head_sha"] != head))
    for sha in heads[:8]:
        ended = result(sha)
        if ended != "success":
            print(f"ios-keep: {sha[:10]}: no green ios ({ended or 'not finished'})", file=sys.stderr)
            if ended in (None, "cancelled", "skipped"):   # no verdict: an older head may have one
                continue
            return   # it failed: an older green result says nothing against that
        git("fetch", "-q", "--no-tags", "--filter=blob:none", "--shallow-since=30 days ago", "origin", main_tip, head, sha)
        why = keeps(sha, main_tip, head)
        print(f"ios-keep: {sha[:10]}: {why or 'green, and it still holds'}", file=sys.stderr)
        if why is None:
            print(f"ios=kept\non_ios={json.dumps(ci_plan.LABELS['light'])}\nios_from={sha}")
            return


if __name__ == "__main__":
    try:
        main()
    except Exception as error:   # no answer is a no
        print(f"ios-keep: no answer ({type(error).__name__}: {error}): the whole ios runs", file=sys.stderr)
