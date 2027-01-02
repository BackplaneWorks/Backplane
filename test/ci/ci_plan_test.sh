#!/usr/bin/env bash
# scripts/ci-plan.py: which stacks a ci.yml run tests and whose machines it uses (docs/ci.md). The routing cases are the workflow half of the fork
# gate (the runner half is test/runner-guard.sh): nothing but a trusted run is ever given a label, and nothing is ever sent to GitHub's machines.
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
runners "$tmp/all-up.json" "l1:online:self-hosted,Linux,X64,backplane,backplane-main" "s1:online:self-hosted,Linux,X64,backplane-light" "m1:online:self-hosted,macOS,ARM64,backplane" "m2:online:self-hosted,macOS,ARM64,backplane-ios" "w1:online:self-hosted,Windows,X64,backplane,backplane-main"
runners "$tmp/mac-down.json" "l1:online:self-hosted,Linux,X64,backplane,backplane-main" "s1:online:self-hosted,Linux,X64,backplane-light" "m1:offline:self-hosted,macOS,ARM64,backplane" "sign:online:self-hosted,macOS,ARM64,backplane-signing"
# want KEY=VALUE... -- ci-plan arguments: every KEY=VALUE must be a line of the output
t() {
  local want=() ; while [ "$1" != -- ]; do want+=("$1"); shift; done; shift
  local out; n=$((n + 1))
  if ! out=$(python3 "$plan" "$@" 2>/dev/null); then echo "FAIL: ci-plan $* exited non-zero"; fail=1; return; fi
  for w in "${want[@]}"; do grep -qxF -- "$w" <<<"$out" || { echo "FAIL: ci-plan $*: no line '$w' in:"; printf '%s\n' "$out"; fail=1; }; done
}
# refuses TEXT -- arguments: exit 2, no routing line at all, and the reason as a workflow error
refuses() {
  local text=$1 rc=0; shift 2; n=$((n + 1)); python3 "$plan" "$@" > "$tmp/r.out" 2> "$tmp/r.err" || rc=$?
  { [ "$rc" = 2 ] && [ ! -s "$tmp/r.out" ] && grep -q '^::error::' "$tmp/r.err" && grep -qF -- "$text" "$tmp/r.err"; } || { echo "FAIL: ci-plan $* should have stopped with '$text' (exit $rc)"; cat "$tmp/r.out" "$tmp/r.err"; fail=1; }
}
L='on_linux=["self-hosted","linux","x64","backplane"]'; M='on_macos=["self-hosted","macos","arm64","backplane"]'; W='on_windows=["self-hosted","windows","x64","backplane"]'
ML='on_linux=["self-hosted","linux","x64","backplane-main"]'; MW='on_windows=["self-hosted","windows","x64","backplane-main"]'   # main's own runs
I='on_ios=["self-hosted","macos","arm64","backplane-ios"]'; S='on_light=["self-hosted","linux","x64","backplane-light"]'; ALL="linux macos windows"
T=(--event-path "$tmp/same.json" --runners "$ALL")   # a pull request from this repository by a person

# --- stacks
printf 'docs/ci.md\nREADME.md\n' > "$tmp/docs"
printf 'native/host/src/main.rs\n' > "$tmp/host"
printf 'mobile/ios/Backplane/App.swift\n' > "$tmp/ios"
printf 'i18n/en.json\n' > "$tmp/i18n"
printf 'docs/x.md\n.github/workflows/ci.yml\n' > "$tmp/wf"
printf 'native/guard/src/appkeep.rs\n' > "$tmp/appkeep"
t host=false gpui=false browser=false guard=false android=false windows=false ios=false -- --event pull_request "${T[@]}" --paths "$tmp/docs"
t host=true windows=true gpui=false ios=false android=false guard=false browser=false -- --event pull_request "${T[@]}" --paths "$tmp/host"
t ios=true host=false gpui=false android=false -- --event pull_request "${T[@]}" --paths "$tmp/ios"
for input in mobile/ios/Shared/HubWire.swift mobile/ios/Backplane.xcodeproj/project.pbxproj mobile/shared/schema.json schema/data.json \
  native/host/src/data/positional.rs native/host/src/wire_dict.rs native/host/src/present/badge.rs native/host/src/wire/mod.rs \
  scripts/mobile/ios-ship-gate.sh scripts/check-ios-stack.py scripts/ios-archive.sh scripts/ios-testflight-auto.sh \
  test/ci/ios_stack_check_test.sh .github/workflows/testflight.yml scripts/i18n-ios.py test/e2e/ios/stack/open-thread.json test/fixtures/skill_pills.json; do
  printf '%s\n' "$input" > "$tmp/input"; t ios=true "$I" -- --event pull_request "${T[@]}" --paths "$tmp/input"
done
t ios=true android=true gpui=true host=false -- --event pull_request "${T[@]}" --paths "$tmp/i18n"
t gpui=true guard=true host=false -- --event pull_request "${T[@]}" --paths "$tmp/appkeep"
t host=true gpui=true browser=true guard=true android=true windows=true ios=true -- --event pull_request "${T[@]}" --paths "$tmp/wf"
t host=true ios=true android=true -- --event pull_request "${T[@]}"                                  # the change is not known: everything
t host=true ios=true android=true -- --event pull_request "${T[@]}" --paths "$tmp/no-such-file"
t host=true gpui=true ios=true android=true guard=true -- --event push --ref refs/heads/main --runners "$ALL" --paths "$tmp/docs"  # main is the backstop: everything
t host=true ios=true -- --event workflow_dispatch --ref refs/heads/main --runners "$ALL" --paths "$tmp/docs"
printf 'native/host/src/main.rs\n' | t host=true ios=false -- --event pull_request "${T[@]}" --paths -

# --- less than a stack (scripts/ci-scope.py; test/ci/ci_scope_test.py has its own cases): a real change in a repository of its own
ROW='{"os":"linux","runner":"[\"self-hosted\",\"linux\",\"x64\",\"backplane\"]"}'
MACR='{"os":"macos","runner":"[\"self-hosted\",\"macos\",\"arm64\",\"backplane\"]"}'; WINR='{"os":"windows","runner":"[\"self-hosted\",\"windows\",\"x64\",\"backplane\"]"}'
ALL3="$ROW,$MACR,$WINR"
ALL3M="${ROW/backplane/backplane-main},$MACR,${WINR/backplane/backplane-main}"   # main's own runs
g() { git -C "$tmp/repo" -c user.name=t -c user.email=t@t -c commit.gpgsign=false "$@"; }
git init -q "$tmp/repo"; mkdir -p "$tmp/repo/native/host/src/files" "$tmp/repo/native/gpui/src"
was() { printf 'fn a() { f(1); }\n#[cfg(windows)]\nfn w() {\n    f(1);\n}\n' > "$tmp/repo/$1"; }
was native/host/src/files/a.rs; was native/gpui/src/b.rs
# the manifests and the scanner that say what is built from what: small, which the hub links, and aside, which only a feature nobody builds by default turns on
mkdir -p "$tmp/repo/scripts" "$tmp/repo/test" "$tmp/repo/docs"; cp "$ROOT/scripts/hub-outside-files.py" "$tmp/repo/scripts/"; echo 1 > "$tmp/repo/test/data.json"; echo 1 > "$tmp/repo/docs/a.md"
for c in small aside; do mkdir -p "$tmp/repo/native/host/crates/$c/src"; was "native/host/crates/$c/src/lib.rs"; printf '[package]\nname = "%s"\n' $c > "$tmp/repo/native/host/crates/$c/Cargo.toml"; done
printf '[dependencies]\nsmall = { path = "crates/small" }\naside = { path = "crates/aside", optional = true }\n[features]\nextra = ["dep:aside"]\n' > "$tmp/repo/native/host/Cargo.toml"
printf '[dependencies]\nsmall = { path = "../host/crates/small", optional = true }\n' > "$tmp/repo/native/gpui/Cargo.toml"
printf 'const D: &str = include_str!("../../../test/data.json");\n' > "$tmp/repo/native/gpui/src/d.rs"
g add -A; g commit -qm a; base=$(git -C "$tmp/repo" rev-parse HEAD)
# scoped FILE SED-EXPRESSION KEY=VALUE...
scoped() {
  local f=$1 e=$2; shift 2; g checkout -q -f "$base"; sed -i.bak "$e" "$tmp/repo/$f"; rm -f "$tmp/repo/$f.bak"; g commit -qam b; printf '%s\n' "$f" > "$tmp/one"
  cd "$tmp/repo"; t "$@" -- --event pull_request "${T[@]}" --paths "$tmp/one" --base "$base" --head HEAD; cd "$ROOT"
}
scoped native/host/src/files/a.rs '1s/f(1)/f(2)/' host=true host_macos=false host_windows=false windows=false gpui=false hub_tests= guard=false voice=false 'compile=host bins audit'
scoped native/host/src/files/a.rs '4s/f(1)/f(2)/' host=true host_macos=false host_windows=true windows=true hub_tests= \
  'hub_tests_elsewhere=package(bp-plat) | (package(backplane-hub) & test(/^files::/))'
scoped native/host/src/files/a.rs '1s/$/ \/\/ why/' host=false host_macos=false host_windows=false windows=false
scoped native/gpui/src/b.rs '1s/f(1)/f(2)/' gpui=true windows=false "window_on={\"include\":[$ROW]}"
scoped native/gpui/src/b.rs '4s/f(1)/f(2)/' gpui=true windows=true "window_on={\"include\":[$ROW,$WINR]}" compile=audit
scoped native/host/src/files/a.rs '1s/$/ \/\/ why/' host=false gpui=false guard=false compile=
scoped docs/a.md 's/1/2/' host=false gpui=false guard=false voice=false windows=false ios=false compile=
# a crate the hub links: all of the hub; one it does not: that crate's tests. What only the window reads outside its directory: the window
scoped native/host/crates/small/src/lib.rs '1s/f(1)/f(2)/' host=true gpui=false hub_tests= 'compile=host bins'
scoped native/host/crates/aside/src/lib.rs '1s/f(1)/f(2)/' host=true gpui=false 'hub_tests=package(aside) | package(bp-plat)' compile=
scoped test/data.json 's/1/2/' host=false gpui=true browser=false "window_on={\"include\":[$ROW]}" compile=gpui
# what the change is cannot be read, a change of what every job does, and main: every system, every test
t host=true host_macos=true host_windows=true windows=true hub_tests= hub_tests_elsewhere= "window_on={\"include\":[$ALL3]}" -- --event pull_request "${T[@]}" --paths "$tmp/host"
t host=true host_macos=true host_windows=true "guard_on={\"include\":[$ALL3]}" voice=true compile= -- --event pull_request "${T[@]}" --paths "$tmp/wf" --base "$base" --head HEAD
t host=true host_macos=true host_windows=true hub_tests= hub_tests_elsewhere= "window_on={\"include\":[$ALL3M]}" -- --event push --ref refs/heads/main --runners "$ALL" --base "$base" --head HEAD

# --- runners: a trusted run has ours for everything, and `ios` goes to the Mac only when the change touches the app
t "$ML" "$M" "$MW" "$S" -- --event push --ref refs/heads/main --runners "$ALL"
t "$ML" "$M" "$MW" "$S" -- --event workflow_dispatch --ref refs/heads/main --runners "linux,macos,windows"
t "$L" "$M" "$W" "$S" -- --event pull_request "${T[@]}"
t ios=true "$I" -- --event pull_request "${T[@]}" --paths "$tmp/ios"
t ios=false "${S/on_light/on_ios}" "$M" -- --event pull_request "${T[@]}" --paths "$tmp/docs"
# THE gate: a fork, a bot, an unreadable payload, any other event or branch: no label, and the run stops
for p in fork bot junk missing; do refuses "not a trusted run" -- --event pull_request --event-path "$tmp/$p.json" --runners "$ALL"; done
refuses "not a trusted run" -- --event pull_request --runners "$ALL"
for e in pull_request_target workflow_run; do refuses "not a trusted run" -- --event "$e" --event-path "$tmp/same.json" --runners "$ALL"; done
refuses "not a trusted run" -- --event schedule --runners "$ALL"
refuses "not a trusted run" -- --event pull_request --event-path "$tmp/fork.json" --runners "$ALL" --online "$tmp/all-up.json"
refuses "not a trusted run" -- --event workflow_dispatch --ref refs/heads/feature --runners "$ALL"
refuses "not a trusted run" -- --event push --ref refs/heads/feature --runners "$ALL"
refuses "not a trusted run" -- --event push --ref refs/tags/v1.0.0 --runners "$ALL"
refuses "not a trusted run" -- --event workflow_dispatch --runners "$ALL"
# never a silent fall back: a system without a machine stops the run and is named
refuses "no machine for linux, macos, windows" -- --event push --ref refs/heads/main
refuses "no machine for macos, windows" -- --event push --ref refs/heads/main --runners linux
refuses "no machine for windows" -- --event pull_request --event-path "$tmp/same.json" --runners "linux macos"
refuses "solaris" -- --event push --ref refs/heads/main --runners "linux macos windows solaris"
# a machine that is off: its labels stay, and the log says so (a signing runner is not CI's)
t "$ML" "$M" "$MW" "$S" -- --event push --ref refs/heads/main --runners "$ALL" --online "$tmp/mac-down.json"
warns() { local want=$1 f=$2 got; n=$((n + 1)); got=$(python3 "$plan" --event push --ref refs/heads/main --runners "$ALL" --online "$tmp/$f" 2>&1 >/dev/null | grep -c '^::warning::' || true); [ "$got" = "$want" ] || { echo "FAIL: $f: $got warnings, want $want"; fail=1; }; }
warns 0 all-up.json; warns 3 mac-down.json; warns 0 junk.json; warns 0 missing.json

# --- every label list is valid JSON for fromJSON(), and the stack table has no duplicate path
python3 "$plan" --event push --ref refs/heads/main --runners "$ALL" 2>/dev/null | sed -n 's/^on_[a-z]*=//p' | while read -r j; do python3 -c 'import json,sys; assert isinstance(json.loads(sys.argv[1]), list)' "$j"; done
python3 - "$plan" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("ci_plan", sys.argv[1]); m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
for name, pats in m.STACKS.items():
    assert len(pats) == len(set(pats)), "duplicate path in stack %s" % name
PY
[ "$fail" = 0 ] && echo "ci_plan_test: ok ($n cases)"; exit "$fail"
