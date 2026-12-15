#!/usr/bin/env bash
# scripts/check-tag-ruleset.py on made-up rulesets (nothing is asked of GitHub): the ruleset that stopped the nightlies of 2026-12-01..08 (#2224)
# must be reported, and the one that replaced it must pass.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd); c="$ROOT/scripts/check-tag-ruleset.py"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tag-ruleset.XXXXXX"); trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
rs() { # file enforcement target include exclude rules bypass
  python3 - "$@" <<'PY'
import json, sys
out, enforcement, target, include, exclude, rules, bypass = sys.argv[1:8]
json.dump([{"id": 1, "name": "Protect release tags", "target": target, "enforcement": enforcement,
            "conditions": {"ref_name": {"include": [i for i in include.split(",") if i], "exclude": [e for e in exclude.split(",") if e]}},
            "rules": [{"type": r} for r in rules.split(",") if r], "bypass_actors": json.loads(bypass)}], open(out, "w"))
PY
}
N=v0.16.6-nightly.20261208.1
want() { local code=$1; shift; local got=0; python3 "$c" "$@" >/dev/null 2>&1 || got=$?; [ "$got" = "$code" ] || fail "check-tag-ruleset $*: exit $got, want $code"; }
rs "$tmp/broken.json" active tag 'refs/tags/v*' '' creation,update,deletion '[{"actor_id":5,"actor_type":"RepositoryRole","bypass_mode":"always"}]'
rs "$tmp/fixed.json" active tag 'refs/tags/v*' 'refs/tags/v*-nightly.*' creation,update,deletion '[{"actor_id":5,"actor_type":"RepositoryRole","bypass_mode":"always"}]'
rs "$tmp/deletion.json" active tag '~ALL' '' deletion '[]'
rs "$tmp/disabled.json" disabled tag 'refs/tags/v*' '' creation '[]'
rs "$tmp/branch.json" active branch 'refs/tags/v*' '' creation '[]'
rs "$tmp/other-rule.json" active tag 'refs/tags/v*' '' required_signatures '[]'
rs "$tmp/bypass.json" active tag 'refs/tags/v*' '' creation '[{"actor_id":15368,"actor_type":"Integration","bypass_mode":"always"}]'
rs "$tmp/other-tags.json" active tag 'refs/tags/release-*' '' creation '[]'
want 1 --tag "$N" --rulesets "$tmp/broken.json"          # 2026-12-05's ruleset: the nightly cannot publish
want 0 --tag "$N" --rulesets "$tmp/fixed.json"           # with the exclusion
want 1 --tag v0.17.2 --rulesets "$tmp/fixed.json"        # a release tag stays protected
want 1 --tag "$N" --rulesets "$tmp/deletion.json"        # the prune job deletes tags
want 0 --tag "$N" --rulesets "$tmp/disabled.json"
want 0 --tag "$N" --rulesets "$tmp/branch.json"
want 0 --tag "$N" --rulesets "$tmp/other-rule.json"
want 0 --tag "$N" --rulesets "$tmp/bypass.json"
want 0 --tag "$N" --rulesets "$tmp/other-tags.json"
want 0 --tag "$N" --rulesets "$tmp/missing.json"         # unreadable: a warning, the nightly goes on
want 2 --tag "$N" --rulesets "$tmp/missing.json" --strict
want 2 --tag "$N" --rulesets "$tmp/broken.json" --apply   # --apply changes GitHub's settings, never a file's
said=$(python3 "$c" --tag "$N" --rulesets "$tmp/broken.json" 2>&1 || true)
grep -q 'refs/tags/v\*-nightly\.\*' <<<"$said" || fail "the fix is not said"
echo "check_tag_ruleset_test: ok"
