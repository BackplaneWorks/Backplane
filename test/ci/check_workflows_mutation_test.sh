#!/usr/bin/env bash
# shellcheck disable=SC2016  # the mutations are Python expressions; their $ is not sh's
# Does test/ci/check_workflows_test.sh bite? Each case breaks one thing in a copy of .github (a job put on our runners outright, a routing input
# that is not the plan job's, a stranger's event on the signing workflow, ...) and the check must fail on the copy. The real files are not touched.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/wf-mutation.XXXXXX"); trap 'rm -rf "$tmp"' EXIT
n=0
mut() { # file, python expression over s (the file's text) giving the broken text
  rm -rf "$tmp/t"; mkdir -p "$tmp/t"; cp -R "$ROOT/.github" "$tmp/t/.github"
  python3 - "$tmp/t/.github/workflows/$1" "$2" <<'PY'
import re, sys
path, expr = sys.argv[1:3]
s = open(path, encoding="utf-8").read()
t = eval(expr)
assert t != s, "the mutation changed nothing: " + expr
open(path, "w", encoding="utf-8").write(t)
PY
  if CHECK_WORKFLOWS_ROOT="$tmp/t" bash "$ROOT/test/ci/check_workflows_test.sh" >/dev/null 2>&1; then echo "FAIL: not caught: $1: $2" >&2; exit 1; fi
  n=$((n + 1))
}
CHECK_WORKFLOWS_ROOT="$ROOT" bash "$ROOT/test/ci/check_workflows_test.sh" || { echo "FAIL: the real workflows do not pass" >&2; exit 1; }
# a job of a pull-request workflow on our runners outright
mut ci.yml 're.sub(r"runs-on: \$\{\{ fromJSON\(needs\.plan\.outputs\.on_linux[^\n]*", "runs-on: [self-hosted, linux, x64, backplane]", s)'
mut windows-install.yml 's.replace("runs-on: windows-latest", "runs-on: [self-hosted, windows]")'
mut e2e-sizes.yml 's.replace("runs-on: ubuntu-22.04", "runs-on: bp-linux-release", 1)'
# routing that does not come from the plan job
mut ci.yml 's.replace("runner: ${{ needs.plan.outputs.on_macos }}", "runner: \x27[\"self-hosted\",\"macos\"]\x27")'
mut ci.yml 're.sub(r"runs-on: \$\{\{ fromJSON\(matrix\.runner[^\n]*", "runs-on: ${{ fromJSON(github.event.pull_request.title) }}", s)'
mut ci.yml 's.replace("fromJSON(needs.plan.outputs.on_macos ||", "fromJSON(vars.ANY ||")'
mut windows-install.yml 's.replace("runs-on: windows-latest", "runs-on: ${{ fromJSON(vars.X) }}")'
mut ci-hub.yml 's.replace("fromJSON(inputs.runner || format", "fromJSON(github.head_ref || format", 1)'
# the plan job itself on one of ours; a job the check job does not wait for
mut ci.yml 's.replace("runs-on: ubuntu-latest", "runs-on: [self-hosted]", 1)'
mut ci.yml 's.replace("needs: [plan, author, guard, ", "needs: [plan, guard, ")'
# the signing workflow started by a stranger's event, or left open to a fork's own Actions
mut testflight.yml 's.replace("  workflow_dispatch:", "  pull_request:\n  workflow_dispatch:", 1)'
mut testflight.yml 's.replace("  workflow_dispatch:", "  workflow_run:\n    workflows: [ci]\n  workflow_dispatch:", 1)'
mut testflight.yml 's.replace("github.repository == \x27BackplaneWorks/Backplane\x27 && ", "")'
# pull_request_target anywhere; the reusable hub workflow given a trigger of its own
mut ci.yml 's.replace("  pull_request:", "  pull_request_target:", 1)'
mut ci-hub.yml 's.replace("  workflow_call:", "  pull_request:\n  workflow_call:", 1)'
# a run for main cancelled by the next push, or a push workflow grouping by github.sha (unbounded main queue pileup)
mut browser-e2e.yml 's.replace("cancel-in-progress: ${{ github.event_name == \x27pull_request\x27 }}", "cancel-in-progress: true")'
mut ci.yml 's.replace("group: ci-${{ github.event.pull_request.number || github.ref }}", "group: ci-${{ github.event.pull_request.number || github.sha }}")'
# the hub's tests: an archive job on our machine, the in-place job without its condition, an upload from it
mut ci-hub.yml 's.replace("    if: inputs.runner == \x27\x27\n", "", 1)'
mut ci-hub.yml 's.replace("    if: inputs.runner != \x27\x27\n", "")'
mut ci-hub.yml 's.replace("      - name: build and test\n", "      - uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02\n      - name: build and test\n")'
# TestFlight archiving before the app's tests ran
mut testflight.yml 's.replace("lockf -k /tmp/bp-mac-heavy.lockf sh scripts/mobile/ios-unit-tests.sh", "true")'
# hub-macos shard fan-out / duplicate-shard regressions and ci-watchdog security guardrails
mut ci.yml 's.replace("shards: \"[1, 2]\"", "shards: \"[1, 2, 3, 4]\"")'
mut ci.yml 's.replace("shards: \"[1, 2]\"", "shards: \"[1, 1]\"")'
mut ci-watchdog.yml 's.replace("  workflow_dispatch:", "  pull_request:\n  workflow_dispatch:", 1)'
mut ci-watchdog.yml 're.sub(r"  schedule:\n    - cron: [^\n]+\n", "", s, count=1)'
mut ci-watchdog.yml 's.replace("*/20 * * * *", "0 0 1 * *")'
mut ci-watchdog.yml 's.replace("if: github.repository == \x27BackplaneWorks/Backplane\x27 && github.ref == \x27refs/heads/main\x27", "if: github.repository == \x27BackplaneWorks/Backplane\x27 || always()")'
mut ci-watchdog.yml 's.replace(" && github.ref == \x27refs/heads/main\x27", "")'
mut ci-watchdog.yml 's.replace("  contents: read", "  contents: write")'
mut ci-watchdog.yml 's.replace("    runs-on: ubuntu-latest\n", "    permissions: write-all\n    runs-on: ubuntu-latest\n", 1)'
echo "check_workflows_mutation_test: ok ($n broken copies, each caught)"
