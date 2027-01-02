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
# a job on other labels than its own: a signing runner, a literal in ci.yml, a label that comes from the event
mut ci.yml 's.replace("fromJSON(needs.plan.outputs.on_linux)", "[self-hosted, linux, x64, backplane]", 1)'
mut ci.yml 's.replace("runner: ${{ needs.plan.outputs.on_macos }}", "runner: \x27[\"self-hosted\",\"macos\"]\x27")'
mut ci.yml 's.replace("fromJSON(matrix.runner)", "fromJSON(github.event.pull_request.title)", 1)'
mut ci-hub.yml 's.replace("fromJSON(inputs.runner)", "fromJSON(github.head_ref)", 1)'
mut windows-install.yml 's.replace("[self-hosted, windows, x64, backplane]", "[self-hosted, windows]")'
mut e2e-sizes.yml 's.replace("[self-hosted, macos, arm64, backplane]", "[self-hosted, macos, arm64, backplane-signing]", 1)'
mut e2e-sizes.yml 's.replace("runs-on: [self-hosted, linux, x64, backplane]", "runs-on: bp-linux-release", 1)'
mut windows-install.yml 's.replace("runs-on: [self-hosted, windows, x64, backplane]", "runs-on: ${{ fromJSON(vars.X) }}")'
# a job back on GitHub's machines
mut ci.yml 's.replace("fromJSON(needs.plan.outputs.on_windows)", "fromJSON(needs.plan.outputs.on_windows || \x27\"windows-latest\"\x27)", 1)'
mut ci.yml 's.replace("runs-on: ${{ fromJSON(needs.plan.outputs.on_light) }}", "runs-on: ubuntu-latest")'
mut ci.yml 're.sub(r"(  plan:\n    if: [^\n]*\n)    runs-on: [^\n]*", r"\1    runs-on: ubuntu-latest", s)'
mut ci-hub.yml 's.replace("runs-on: ${{ fromJSON(inputs.runner) }}", "runs-on: ${{ inputs.os }}")'
mut browser-e2e.yml 're.sub(r"runs-on: [^\n]*", "runs-on: ${{ matrix.os }}-latest", s)'
mut e2e-sizes.yml 's.replace("runs-on: [self-hosted, linux, x64, backplane]", "runs-on: ubuntu-22.04", 1)'
# an iOS result said to be kept by anything but the script that proves it, for a push, or without its commit
mut ci.yml 's.replace("steps.keep.outputs.ios || steps.p.outputs.ios ", "\x27kept\x27 ", 1)'
mut ci.yml 's.replace("run: python3 scripts/ios-keep.py --branch \"$BRANCH\" |", "run: echo ios=kept |", 1)'
mut ci.yml 's.replace("if: github.event_name == \x27pull_request\x27 && steps.p.outputs.ios == \x27true\x27", "if: steps.p.outputs.ios == \x27true\x27", 1)'
mut ci.yml 's.replace("kept) [ -n \"$FROM\" ] || {", "kept) true || {", 1)'
# the trust condition: gone, for one job of several, weakened by an || or by dropping the author test; a by-hand workflow open to any branch
for f in browser-e2e studio-live-e2e windows-install; do mut "$f.yml" 're.sub(r"    if: github\.repository == [^\n]*", "    if: github.event.action != \x27closed\x27", s)'; done
mut e2e-sizes.yml 're.sub(r"(    needs: ios-build\n)    if: [^\n]*\n", r"\1", s)'
mut e2e-sizes.yml 're.sub(r"(    needs: ios-build\n    if: [^\n]*)", r"\1 || always()", s)'
mut e2e-sizes.yml 's.replace(" && github.event.pull_request.user.type == \x27User\x27", "")'
mut ci.yml 's.replace(" && github.event.pull_request.user.type == \x27User\x27", "", 1)'
mut ci.yml 's.replace("github.event.pull_request.head.repo.full_name == github.repository && ", "", 1)'
mut windows-debug.yml 's.replace(" && github.ref == \x27refs/heads/main\x27", "")'
# a job the check job does not wait for
mut ci.yml 's.replace("needs: [plan, author, guard, ", "needs: [plan, guard, ")'
mut ci.yml 's.replace("author, guard, voice, compile, ", "author, guard, voice, ")'
# `ios`: skipped for an untouched app, never failing without a plan, named ios on a closed pull request, a step without its condition, a skip that check takes
mut ci.yml 're.sub(r"    if: \$\{\{ !cancelled\(\)[^\n]*", "    if: needs.plan.outputs.ios == \x27true\x27", s)'
mut ci.yml 's.replace("[ \"$RESULT\" = success ] && ", "true && ")'
mut ci.yml 're.sub(r"    name: \$\{\{ \(github\.event\.action == \x27closed\x27[^\n]*", "    name: ios", s)'
mut ci.yml 's.replace("      - name: unit tests, Simulator build, launch and stack check\n        if: needs.plan.outputs.ios == \x27true\x27\n", "      - name: unit tests, Simulator build, launch and stack check\n        if: false\n")'
mut ci.yml 's.replace("android: \"android\"}", "android: \"android\", ios: \"ios\"}")'
# the signing workflow started by a stranger's event, or left open to a fork's own Actions
mut testflight.yml 's.replace("  workflow_dispatch:", "  pull_request:\n  workflow_dispatch:", 1)'
mut testflight.yml 's.replace("  workflow_dispatch:", "  workflow_run:\n    workflows: [ci]\n  workflow_dispatch:", 1)'
mut testflight.yml 's.replace("github.repository == \x27BackplaneWorks/Backplane\x27 && ", "")'
# pull_request_target anywhere; the reusable hub workflow given a trigger of its own
mut ci.yml 's.replace("  pull_request:", "  pull_request_target:", 1)'
mut ci-hub.yml 's.replace("  workflow_call:", "  pull_request:\n  workflow_call:", 1)'
# a run for main cancelled by the next push, or a push workflow grouping by github.sha (unbounded main queue pileup)
mut studio-live-e2e.yml 's.replace("cancel-in-progress: ${{ github.event_name == \x27pull_request\x27 }}", "cancel-in-progress: true")'
mut ci.yml 's.replace("group: ci-${{ github.event.pull_request.number || github.ref }}", "group: ci-${{ github.event.pull_request.number || github.sha }}")'
# the hub's tests: an upload from the job that runs in place
mut ci-hub.yml 's.replace("      - name: build and test\n", "      - uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02\n      - name: build and test\n")'
# TestFlight archiving before the app's tests ran
mut ci.yml 's.replace("scripts/mobile/ios-ship-gate.sh", "true")'
mut ci.yml 's.replace("ios-ship-gate.sh \"$dd\" merge", "ios-ship-gate.sh \"$dd\" merge || true")'
mut ci.yml 's.replace("$dd/Build", "$dd/Missing")'
mut ci.yml 's.replace("!cancelled()", "always()")'
mut ci.yml 's.replace("reopened, closed, edited", "reopened, closed")'
mut ci.yml 's.replace("  ios:\n    needs: plan", "  ios:\n    continue-on-error: true\n    needs: plan")'
mut testflight.yml 's.replace("lockf -k /tmp/bp-mac-heavy.lockf sh scripts/mobile/ios-unit-tests.sh", "true")'
# ci-watchdog security guardrails
mut ci-watchdog.yml 's.replace("  workflow_dispatch:", "  pull_request:\n  workflow_dispatch:", 1)'
mut ci-watchdog.yml 're.sub(r"  schedule:\n    - cron: [^\n]+\n", "", s, count=1)'
mut ci-watchdog.yml 's.replace("*/20 * * * *", "0 0 1 * *")'
mut ci-watchdog.yml 's.replace("if: github.repository == \x27BackplaneWorks/Backplane\x27 && github.ref == \x27refs/heads/main\x27", "if: github.repository == \x27BackplaneWorks/Backplane\x27 || always()")'
mut ci-watchdog.yml 's.replace(" && github.ref == \x27refs/heads/main\x27", "")'
mut ci-watchdog.yml 's.replace("  contents: read", "  contents: write")'
mut ci-watchdog.yml 's.replace("    runs-on: bp-linux-ops\n", "    permissions: write-all\n    runs-on: bp-linux-ops\n", 1)'
mut ci-watchdog.yml 's.replace("runs-on: bp-linux-ops", "runs-on: ubuntu-latest")'
mut ci-watchdog.yml 's.replace("runs-on: bp-linux-ops", "runs-on: [self-hosted, linux, x64, backplane-light]")'
# the release tier: a job back on GitHub's machines, on a CI runner, with no label of ours to end on, or started by a stranger's event
mut release.yml 's.replace("runs-on: bp-linux-ops", "runs-on: ubuntu-latest", 1)'
mut release.yml 's.replace("|| \x27bp-android-release\x27 }}", "|| \x27ubuntu-latest\x27 }}", 1)'
mut release.yml 's.replace("(vars.RELEASE_WIN_RUNNER || \x27bp-win-release\x27) }}", "vars.RELEASE_WIN_RUNNER }}", 1)'
mut release.yml 's.replace("runs-on: bp-linux-ops", "runs-on: [self-hosted, linux, x64, backplane]", 1)'
mut release.yml 's.replace("  workflow_dispatch:", "  pull_request:\n  workflow_dispatch:", 1)'
mut nightly.yml 's.replace("runs-on: bp-linux-ops", "runs-on: ubuntu-latest", 1)'
mut kicad-pins.yml 's.replace("runs-on: bp-linux-ops", "runs-on: backplane-light", 1)'
mut e2e-linux.yml 's.replace("\x27bp-linux-arm64\x27", "\x27ubuntu-22.04-arm\x27", 1)'
mut e2e-macos.yml 's.replace("runs-on: ", "runs-on: macos-latest #", 1)'
echo "check_workflows_mutation_test: ok ($n broken copies, each caught)"
