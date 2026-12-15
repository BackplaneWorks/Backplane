#!/usr/bin/env python3
"""Can the nightly's own token create and delete its tag? (issue #2224, docs/nightly.md)

nightly.yml tags vX.Y.Z-nightly.YYYYMMDD.N with the workflow's GITHUB_TOKEN and prunes old nightly tags with it. A tag ruleset that restricts
creation, update or deletion of refs/tags/v* stops both unless it excludes the nightly tags, and the push is the last step of an hour of builds:
from 2026-12-01 to 2026-12-08 every nightly built and then failed there. nightly.yml's plan job runs this first, so that mistake costs seconds.

    scripts/check-tag-ruleset.py --tag v0.17.2-nightly.20261215.1                  ask GitHub (gh; GH_TOKEN or the gh login), exit 1 when a ruleset blocks the tag
    scripts/check-tag-ruleset.py --tag ... --rulesets FILE                         the same from a JSON list of rulesets (tests)
    scripts/check-tag-ruleset.py --apply                                           add refs/tags/v*-nightly.* to the exclude list of each ruleset that
                                                                                   blocks nightly tags (a repo admin's gh login; it changes repo settings)
Exit: 0 the tag is free (or, without --strict, the rulesets could not be read: a warning), 1 blocked, 2 could not read with --strict.
"""
import argparse
import fnmatch
import json
import os
import subprocess
import sys

NIGHTLY = "refs/tags/v*-nightly.*"
BLOCKING = {"creation", "update", "deletion"}
ACTIONS_APP = 15368  # the GitHub Actions app: the actor behind GITHUB_TOKEN


def gh(*args, stdin=None):
    return subprocess.run(["gh", "api", *args], input=stdin, capture_output=True, text=True, timeout=60)


def fetch(repo):
    r = gh("repos/%s/rulesets?per_page=100" % repo)
    if r.returncode:
        raise RuntimeError(r.stderr.strip() or "gh api failed")
    full = []
    for s in json.loads(r.stdout):
        if s.get("target") != "tag":
            continue
        d = gh("repos/%s/rulesets/%s" % (repo, s["id"]))
        if d.returncode:
            raise RuntimeError(d.stderr.strip() or "gh api failed")
        full.append(json.loads(d.stdout))
    return full


def hit(ref, patterns):
    return any(p == "~ALL" or fnmatch.fnmatchcase(ref, p) for p in patterns or [])


def blockers(rulesets, ref):
    """The active tag rulesets whose creation/update/deletion rules apply to ref and that the Actions token cannot bypass."""
    out = []
    for rs in rulesets:
        if rs.get("target") != "tag" or rs.get("enforcement") != "active":
            continue
        kinds = sorted(BLOCKING & {r.get("type") for r in rs.get("rules") or []})
        cond = (rs.get("conditions") or {}).get("ref_name") or {}
        if not kinds or not hit(ref, cond.get("include")) or hit(ref, cond.get("exclude")):
            continue
        if any(b.get("actor_type") == "Integration" and b.get("actor_id") == ACTIONS_APP and b.get("bypass_mode") == "always"
               for b in rs.get("bypass_actors") or []):
            continue
        out.append((rs, kinds))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tag", default="v0.0.0-nightly.20000101.1")
    ap.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", "BackplaneWorks/Backplane"))
    ap.add_argument("--rulesets", help="read the rulesets from this JSON file instead of GitHub")
    ap.add_argument("--strict", action="store_true", help="fail when the rulesets cannot be read")
    ap.add_argument("--apply", action="store_true", help="add the nightly exclusion to each blocking ruleset (repo admin)")
    a = ap.parse_args()
    ref = "refs/tags/" + a.tag
    try:
        rulesets = json.load(open(a.rulesets, encoding="utf-8")) if a.rulesets else fetch(a.repo)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as e:
        print("check-tag-ruleset: could not read the tag rulesets of %s (%s)" % (a.repo, e), file=sys.stderr)
        return 2 if a.strict else 0
    bad = blockers(rulesets, ref)
    if not bad:
        print("check-tag-ruleset: no tag ruleset of %s stops %s" % (a.repo, ref))
        return 0
    for rs, kinds in bad:
        print('check-tag-ruleset: ruleset "%s" (id %s) restricts %s of %s' % (rs.get("name"), rs.get("id"), ", ".join(kinds), ref), file=sys.stderr)
    if not a.apply:
        print("check-tag-ruleset: the workflow's token cannot push or prune this tag. Fix (a repo admin): scripts/check-tag-ruleset.py --apply, or add %s to the "
              "ruleset's exclude list in Settings, Rules" % NIGHTLY, file=sys.stderr)
        return 1
    if a.rulesets:
        print("check-tag-ruleset: --apply needs GitHub, not --rulesets", file=sys.stderr)
        return 2
    for rs, _ in bad:
        cond = rs.get("conditions") or {}
        names = cond.setdefault("ref_name", {})
        names["exclude"] = sorted(set(names.get("exclude") or []) | {NIGHTLY})
        r = gh("-X", "PUT", "repos/%s/rulesets/%s" % (a.repo, rs["id"]), "--input", "-", stdin=json.dumps({"conditions": cond}))
        if r.returncode:
            print("check-tag-ruleset: could not change ruleset %s: %s" % (rs["id"], r.stderr.strip()), file=sys.stderr)
            return 1
        print('check-tag-ruleset: ruleset "%s" now excludes %s' % (rs.get("name"), NIGHTLY))
    return 0


if __name__ == "__main__":
    sys.exit(main())
