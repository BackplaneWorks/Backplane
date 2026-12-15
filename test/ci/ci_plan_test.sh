#!/usr/bin/env bash
# scripts/ci-plan.py: which stacks a ci.yml run tests and whose machines it uses (docs/ci.md). The routing cases are the workflow half of the fork
# gate (the runner half is test/runner-guard.sh): nothing but a trusted run is ever given one of our machines' labels.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd); plan="$ROOT/scripts/ci-plan.py"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/ci-plan.XXXXXX"); trap 'rm -rf "$tmp"' EXIT
n=0; fail=0
pr() { printf '{"pull_request":{"head":{"repo":{"full_name":"%s","fork":%s}},"base":{"repo":{"full_name":"BackplaneWorks/Backplane"}},"user":{"login":"%s","type":"%s"}}}\n' "$2" "$3" "$4" "$5" > "$tmp/$1"; }
pr same.json BackplaneWorks/Backplane false alex User
pr fork.json mallory/Backplane true mallory User
pr bot.json BackplaneWorks/Backplane false 'dependabot[bot]' Bot
printf 'junk' > "$tmp/junk.json"
runners() { # file: name status labels...
  python3 - "$@" <<'PY'
import json, sys
out, rows = sys.argv[1], sys.argv[2:]
rs = []
for row in rows:
    name, status, labels = row.split(":")
    rs.append({"name": name, "status": status, "labels": [{"name": l} for l in labels.split(",")]})
json.dump({"runners": rs}, open(out, "w"))
PY
}
runners "$tmp/all-up.json" "l1:online:self-hosted,Linux,X64,backplane" "m1:online:self-hosted,macOS,ARM64,backplane" "w1:online:self-hosted,Windows,X64,backplane"
runners "$tmp/mac-down.json" "l1:online:self-hosted,Linux,X64,backplane" "m1:offline:self-hosted,macOS,ARM64,backplane" "sign:online:self-hosted,macOS,ARM64,backplane-signing"
# want KEY=VALUE... -- ci-plan arguments: every KEY=VALUE must be a line of the output
t() {
  local want=() ; while [ "$1" != -- ]; do want+=("$1"); shift; done; shift
  local out; n=$((n + 1))
  if ! out=$(python3 "$plan" "$@" 2>/dev/null); then echo "FAIL: ci-plan $* exited non-zero"; fail=1; return; fi
  for w in "${want[@]}"; do grep -qxF -- "$w" <<<"$out" || { echo "FAIL: ci-plan $*: no line '$w' in:"; printf '%s\n' "$out"; fail=1; }; done
}
refuses() { n=$((n + 1)); if python3 "$plan" "$@" >/dev/null 2>&1; then echo "FAIL: ci-plan $* should have failed"; fail=1; fi; }
L='on_linux=["self-hosted","linux","x64","backplane"]'; M='on_macos=["self-hosted","macos","arm64","backplane"]'; W='on_windows=["self-hosted","windows","x64","backplane"]'
ALL="linux macos windows"

# --- stacks
printf 'docs/ci.md\nREADME.md\n' > "$tmp/docs"
printf 'native/host/src/main.rs\n' > "$tmp/host"
printf 'mobile/ios/Backplane/App.swift\n' > "$tmp/ios"
printf 'i18n/en.json\n' > "$tmp/i18n"
printf 'docs/x.md\n.github/workflows/ci.yml\n' > "$tmp/wf"
printf 'native/guard/src/appkeep.rs\n' > "$tmp/appkeep"
t host=false gpui=false browser=false guard=false android=false windows=false ios=false -- --event pull_request --paths "$tmp/docs"
t host=true windows=true gpui=false ios=false android=false guard=false browser=false -- --event pull_request --paths "$tmp/host"
t ios=true host=false gpui=false android=false -- --event pull_request --paths "$tmp/ios"
t ios=true android=true gpui=true host=false -- --event pull_request --paths "$tmp/i18n"
t gpui=true guard=true host=false -- --event pull_request --paths "$tmp/appkeep"
t host=true gpui=true browser=true guard=true android=true windows=true ios=true -- --event pull_request --paths "$tmp/wf"
t host=true ios=true android=true -- --event pull_request                                  # the change is not known: everything
t host=true ios=true android=true -- --event pull_request --paths "$tmp/no-such-file"
t host=true gpui=true ios=true android=true guard=true -- --event push --ref refs/heads/main --paths "$tmp/docs"  # main is the backstop: everything
t host=true ios=true -- --event workflow_dispatch --ref refs/heads/main --paths "$tmp/docs"
printf 'native/host/src/main.rs\n' | t host=true ios=false -- --event pull_request --paths -

# --- runners: unset variable, everything on GitHub's
t on_linux= on_macos= on_windows= -- --event push --ref refs/heads/main
t on_linux= on_macos= on_windows= -- --event pull_request --event-path "$tmp/same.json"
# trusted runs take what CI_RUNNERS names
t "$L" "$M" "$W" -- --event push --ref refs/heads/main --runners "$ALL"
t "$L" on_macos= on_windows= -- --event push --ref refs/heads/main --runners linux
t "$L" "$M" on_windows= -- --event workflow_dispatch --ref refs/heads/main --runners "linux,macos"
t "$L" "$M" "$W" -- --event pull_request --event-path "$tmp/same.json" --runners "$ALL"
# THE gate: a fork, a bot, an unreadable payload, any other event: never ours
t on_linux= on_macos= on_windows= -- --event pull_request --event-path "$tmp/fork.json" --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event pull_request --event-path "$tmp/bot.json" --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event pull_request --event-path "$tmp/junk.json" --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event pull_request --event-path "$tmp/missing.json" --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event pull_request --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event pull_request_target --event-path "$tmp/same.json" --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event workflow_run --event-path "$tmp/same.json" --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event schedule --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event pull_request --event-path "$tmp/fork.json" --runners "$ALL" --online "$tmp/all-up.json"
# a run by hand from another branch, or a push to one: the guard would refuse it, so it is never sent
t on_linux= on_macos= on_windows= -- --event workflow_dispatch --ref refs/heads/feature --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event push --ref refs/heads/feature --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event push --ref refs/tags/v1.0.0 --runners "$ALL"
t on_linux= on_macos= on_windows= -- --event workflow_dispatch --runners "$ALL"
refuses --event workflow_dispatch --ref refs/heads/feature --runners "$ALL" --prefer self-hosted
# dispatch controls
t on_linux= on_macos= on_windows= -- --event workflow_dispatch --ref refs/heads/main --runners "$ALL" --prefer hosted
t "$L" "$M" "$W" -- --event workflow_dispatch --ref refs/heads/main --runners "$ALL" --prefer self-hosted
t on_linux= on_macos= on_windows= -- --event pull_request --event-path "$tmp/same.json" --runners "$ALL" --pr-runners off
t "$L" "$M" "$W" -- --event push --ref refs/heads/main --runners "$ALL" --pr-runners off
refuses --event workflow_dispatch --ref refs/heads/main --runners linux --prefer self-hosted
refuses --event workflow_dispatch --ref refs/heads/main --runners "$ALL" --prefer self-hosted --online "$tmp/mac-down.json"
refuses --event push --ref refs/heads/main --runners "linux solaris"
# the fall back: a machine that is off (and a signing runner, which is not CI's) sends its system to GitHub's
t "$L" "$M" "$W" -- --event push --ref refs/heads/main --runners "$ALL" --online "$tmp/all-up.json"
t "$L" on_macos= on_windows= -- --event push --ref refs/heads/main --runners "$ALL" --online "$tmp/mac-down.json"
t "$L" "$M" "$W" -- --event push --ref refs/heads/main --runners "$ALL" --online "$tmp/junk.json"    # the list could not be read: the variable is taken at its word
t "$L" "$M" "$W" -- --event push --ref refs/heads/main --runners "$ALL" --online "$tmp/missing.json"

# --- every label list is valid JSON for fromJSON(), and the stack table has no duplicate path
python3 "$plan" --event push --ref refs/heads/main --runners "$ALL" 2>/dev/null | sed -n 's/^on_[a-z]*=//p' | while read -r j; do python3 -c 'import json,sys; assert isinstance(json.loads(sys.argv[1]), list)' "$j"; done
python3 - "$plan" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("ci_plan", sys.argv[1]); m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
for name, pats in m.STACKS.items():
    assert len(pats) == len(set(pats)), "duplicate path in stack %s" % name
PY
[ "$fail" = 0 ] && echo "ci_plan_test: ok ($n cases)"; exit "$fail"
