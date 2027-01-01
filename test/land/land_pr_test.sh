#!/bin/bash
# scripts/land.sh against a local bare origin and a stand-in gh (fake-gh): the gate before the push, the branch and PR, the wait for a review (exit 3), the merge once it is
# approved (without a new gate while the tree is the tested one), the dry merge, a main that moved, a failing gate, --resume with no PR. No network, no GitHub.
set -u
# run from inside a land (its gate), the outer land's private copy must not leak into the lands this test starts
unset LAND_COPY LAND_HERE LAND_TEST LAND_GATE LAND_WIN_TEST GH_TOKEN
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/land-test.XXXXXX"); trap '[ -n "${KEEP:-}" ] || rm -rf "$T"' EXIT
# the land runs' own temporary folder (their private copies, land-run.*, are looked for here alone), and the post-merge log
export TMPDIR=$T/tmp LAND_POSTMERGE_LOG=$T/pm/postmerge.log; mkdir -p "$TMPDIR"
export ORIGIN=$T/origin.git FAKE=$T/fake LAND_GH=$HERE/fake-gh LAND_REPO=x/y LAND_POLL_S=0 LAND_MIN_FREE_GB=0
# the Windows gate's lock: no hub answers (a closed loopback port), so scripts/bp-lock.sh takes a flock in $T/locks
export BACKPLANE_LOCK_URL=http://127.0.0.1:9 BACKPLANE_LOCK_HOME=$T/nohub BACKPLANE_LOCK_DIR=$T/locks; mkdir -p "$T/locks"
WINLOCK=$T/locks/bp-bp-win-gate.lock
# the Windows gate's shutdown check off by default here (no measured time, no margin); the cases below set a VM's measured time in $T/state
export LAND_WIN_STATE=$T/state LAND_WIN_EST_MIN=0 LAND_WIN_MARGIN_MIN=0
# a stand-in az for every case (never the real one): each VM's power in $T/power.<vm> (running unless said), every call logged to $AZLOG;
# bp-winbuild's public address is 203.0.113.7, and this machine's 198.51.100.1
export AZLOG=$T/azlog LAND_WIN_AZ=$T/azf LAND_WIN_MYIP=198.51.100.1 POWER=$T/power
# never a real VM from here: ssh is a stand-in that reaches nothing unless a case gives its own, and the post-merge gate is off unless a case turns it on
printf '#!/bin/sh\nexit 255\n' > "$T/nossh"; chmod +x "$T/nossh"; export LAND_WIN_SSH=$T/nossh LAND_POSTMERGE=off
cat > "$T/azf" <<'EOS'
#!/bin/sh
n=; a="$*"; while [ $# -gt 0 ]; do [ "$1" = -n ] && n=$2; shift; done
echo "$a" | sed 's/ -o [a-z]*//; s/ --query .*//' >> "$AZLOG"
case "$a" in
  *get-instance-view*) echo "PowerState/$(cat "$POWER.$n" 2>/dev/null || echo running)";;
  "vm start"*) echo running > "$POWER.$n";;
  "vm deallocate"*) echo deallocated > "$POWER.$n";;
  "network public-ip show"*) echo 203.0.113.7;;
  "network nsg rule create"*|"network nsg rule delete"*) ;;
  *) echo "az stand-in: unhandled: $a" >&2; exit 2;;
esac
EOS
chmod +x "$T/azf"
mkdir -p "$FAKE"; fails=0
ok() { if [ "$1" = 0 ]; then echo "ok   $2"; else echo "FAIL $2"; fails=$((fails + 1)); fi; }
g() { git -C "$W" "$@"; }
email=231940135+i2cjak@users.noreply.github.com
export GIT_AUTHOR_NAME=i2cjak GIT_AUTHOR_EMAIL=$email GIT_COMMITTER_NAME=i2cjak GIT_COMMITTER_EMAIL=$email
git init -q --bare -b main "$ORIGIN"
W=$T/main; git clone -q "$ORIGIN" "$W" 2>/dev/null; g checkout -q -b main 2>/dev/null
mkdir -p "$W/scripts"; cp "$ROOT/scripts/land.sh" "$ROOT/scripts/land-windows.sh" "$ROOT/scripts/bp-lock.sh" "$ROOT/scripts/hub-outside-files.py" "$ROOT/scripts/land-gate.sh" "$ROOT/scripts/engine-check.sh" "$ROOT/scripts/i18n-gate.sh" "$W/scripts/"; printf '#!/bin/sh\nexit 0\n' > "$W/scripts/check-author.sh"; chmod +x "$W/scripts/"*.sh
echo base > "$W/f"; g add -A; g commit -qm base; g push -q origin main
LANE=$T/lane; g worktree add -q -b lane "$LANE" 2>/dev/null; W=$LANE
echo one > "$LANE/doc"; g add -A; g commit -qm "docs: one"
land() { (cd "$LANE" && sh scripts/land.sh "$@" 2>&1); }
GATES=$T/gates; : > "$GATES"; export LAND_TEST="echo gate >> $GATES"
WINS=$T/wins; : > "$WINS"; export LAND_WIN_TEST="echo win >> $WINS"
# 1. a failing gate pushes nothing and opens nothing
LAND_TEST=false land > "$T/o1"; rc=$?; [ $rc != 0 ] && ! git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/lane >/dev/null && [ ! -f "$FAKE/pr.lane" ]; ok $? "a failing gate: nothing pushed, no PR (rc $rc)"
# 2. --resume with no PR is refused
land --resume > "$T/o2"; rc=$?; [ $rc != 0 ] && grep -q "no open pull request" "$T/o2"; ok $? "--resume with no PR is refused"
# 3. gate green, PR blocked on review: exit 3 and the line
land > "$T/o3"; rc=$?; [ $rc = 3 ] && grep -q "PR #101 open, gate green on $(g rev-parse --short HEAD), waiting for an approving review" "$T/o3" && [ "$(wc -l < "$GATES")" = 1 ] && [ ! -f "$FAKE/merges" ]; ok $? "blocked on review: exit 3, the PR and the sha named, one gate, nothing merged (rc $rc)"
! grep -q -i "windows" "$T/o3" && [ ! -s "$WINS" ]; ok $? "no Windows gate at a merge: none run, none mentioned"
[ "$(git --git-dir="$ORIGIN" rev-parse refs/heads/lane)" = "$(g rev-parse HEAD)" ]; ok $? "the gated branch is on origin"
# 4. rerunning while still blocked does not gate again and opens no second PR
land > "$T/o4"; rc=$?; [ $rc = 3 ] && [ "$(wc -l < "$GATES")" = 1 ] && [ "$(cat "$FAKE/next")" = 101 ]; ok $? "rerun while blocked: exit 3, no new gate, no second PR"
# 5. approved: --dry-merge says what it would do and merges nothing
echo CLEAN > "$FAKE/mergestate"; echo APPROVED > "$FAKE/review"
land --resume --dry-merge > "$T/o5"; rc=$?; [ $rc = 0 ] && grep -q "would run: gh pr merge 101 --rebase --match-head-commit" "$T/o5" && [ ! -f "$FAKE/merges" ] && [ "$(wc -l < "$GATES")" = 1 ]; ok $? "dry merge: said, nothing merged, no gate (rc $rc)"
# 6. approved: --resume merges without a gate and fast-forwards main
LAND_TEST=false land --resume > "$T/o6"; rc=$?; tip=$(git --git-dir="$ORIGIN" rev-parse --short main)
[ $rc = 0 ] && [ "$(cat "$FAKE/merges")" = 101 ] && grep -q "landed lane (PR #101); main is $tip" "$T/o6" && [ "$(git -C "$T/main" rev-parse --short main)" = "$tip" ] && [ "$(git --git-dir="$ORIGIN" rev-parse main)" = "$(g rev-parse HEAD)" ]; ok $? "approved: merged without a gate, local main follows origin/main $tip (rc $rc)"
# 7. main moved while a PR waits: rebase, gate again, lease push, new head, blocked again
rm "$FAKE/mergestate" "$FAKE/review"; echo two > "$LANE/doc2"; g add -A; g commit -qm "docs: two"
land > "$T/o7a"; rc=$?; [ $rc = 3 ]; ok $? "second commit: new PR waits (rc $rc)"
M=$T/mover; git clone -q "$ORIGIN" "$M" 2>/dev/null; echo moved > "$M/m"; git -C "$M" add -A; git -C "$M" commit -qm "main moved"; git -C "$M" push -q origin main
before=$(wc -l < "$GATES"); land > "$T/o7b"; rc=$?; [ $rc = 3 ] && [ "$(wc -l < "$GATES")" = $((before + 1)) ] && [ "$(git --git-dir="$ORIGIN" rev-parse refs/heads/lane)" = "$(g rev-parse HEAD)" ] && g merge-base --is-ancestor "$(git --git-dir="$ORIGIN" rev-parse main)" HEAD; ok $? "main moved: rebased on it, gated again, branch force-pushed with lease, waiting again (rc $rc)"
# 8. a branch with a PR whose mergeability says BEHIND is retried up to LAND_TRIES, then fails
echo BEHIND > "$FAKE/mergestate"; LAND_TRIES=2 land > "$T/o8"; rc=$?; [ $rc = 1 ] && grep -q "still BEHIND after 2 tries" "$T/o8"; ok $? "BEHIND forever: fails after LAND_TRIES (rc $rc)"
# 9. no gh login for i2cjak
echo BLOCKED > "$FAKE/mergestate"; FAKE_NOLOGIN=1 land > "$T/o9"; rc=$?; [ $rc != 0 ] && grep -q "no gh login for i2cjak" "$T/o9"; ok $? "no i2cjak login: refused, the active account is not used (rc $rc)"
# 9b. blocked with no review asked for: said as that, exit 3
echo NONE > "$FAKE/review"; land > "$T/o9b"; rc=$?; [ $rc = 3 ] && grep -q "blocked by a rule with no review asked for" "$T/o9b"; ok $? "blocked, no review decision: its own line, exit 3 (rc $rc)"
# 10. the token is never printed
! grep -q fake-token "$T"/o[0-9]*; ok $? "the token is never printed"
# 11. a stale copy of land.sh (main's has changed since this lane's) refuses to run; a copy ahead of main's (a change being landed) does not
git -C "$M" pull -q origin main 2>/dev/null; echo "# newer" >> "$M/scripts/land.sh"; git -C "$M" commit -qam "land.sh: newer"; git -C "$M" push -q origin main
before=$(wc -l < "$GATES"); land > "$T/o11"; rc=$?; [ $rc = 1 ] && grep -q "older than origin/main's" "$T/o11" && [ "$(wc -l < "$GATES")" = "$before" ]; ok $? "a stale land.sh refuses to run (rc $rc)"
git -C "$LANE" rebase -q origin/main 2>/dev/null || { git -C "$LANE" fetch -q origin main; git -C "$LANE" rebase -q origin/main; }; echo "# ahead" >> "$LANE/scripts/land.sh"; g commit -qam "land.sh: ahead"
land > "$T/o11b"; ! grep -q "older than origin/main's" "$T/o11b"; ok $? "a land.sh ahead of main's runs"
# 12. nothing ever pushes to refs/heads/main itself
! grep -n 'push.*refs/heads/main\|push origin HEAD:main\|push.*HEAD:main' "$ROOT/scripts/land.sh" | grep -v '^[0-9]*:#'; ok $? "land.sh has no push to main"
# 13. an edit of land.sh while a land runs (here from its gate) changes nothing in that run: it ends as it would have, not on a syntax error
echo three > "$LANE/doc3"; g add -A; g commit -qm "docs: three"
LAND_TEST="printf '\n( ((\n' >> $LANE/scripts/land.sh; git -C $LANE update-index --skip-worktree scripts/land.sh" land > "$T/o13"; rc=$?; g update-index --no-skip-worktree scripts/land.sh; g checkout -q scripts/land.sh
[ $rc = 3 ] && ! grep -qi "syntax error" "$T/o13" && grep -q "waiting for an approving review\|blocked by a rule" "$T/o13"; ok $? "land.sh edited under a running land: the run is unchanged (rc $rc)"
! ls "${TMPDIR:-/tmp}"/land-run.* >/dev/null 2>&1; ok $? "the private copy is removed"
# 14. a token that is not i2cjak's on GitHub: no pull request is opened or merged
echo four > "$LANE/doc4"; g add -A; g commit -qm "docs: four"
echo CLEAN > "$FAKE/mergestate"; echo APPROVED > "$FAKE/review"; nm=$(wc -l < "$FAKE/merges"); FAKE_LOGIN=hlord2000 land > "$T/o14"; rc=$?; [ $rc != 0 ] && grep -q "not i2cjak" "$T/o14" && [ "$(wc -l < "$FAKE/merges")" = "$nm" ]; ok $? "a token that is another account's is refused before a PR (rc $rc)"
# 15. a lane commit with the wrong author is refused, with the fix
echo five > "$LANE/doc5"; g add -A; GIT_AUTHOR_EMAIL=x@y.org g commit -qm "docs: five"
land > "$T/o15"; rc=$?; [ $rc != 0 ] && grep -Fq "not made as i2cjak <$email>" "$T/o15" && grep -Fq "git config --local user.email $email" "$T/o15"; ok $? "a commit by another identity is refused, with the fix (rc $rc)"
# The address alone is insufficient when the committer name differs.
g reset -q --hard HEAD~1; GIT_COMMITTER_NAME=test g commit -qm "wrong committer" --allow-empty
land > "$T/o15b"; rc=$?; [ $rc != 0 ] && grep -Fq "i2cjak <$email> / test <$email>" "$T/o15b"; ok $? "a mismatched committer name is refused (rc $rc)"
# 16. main moves during the gate: the merge phase (in the land lock) rebases onto it and merges that head, with no second gate (the PR's own
#     changes passed it; main is main: main-build.sh watches it)
g reset -q --hard HEAD~1; git -C "$LANE" fetch -q origin main; g rebase -q origin/main; echo six > "$LANE/doc6"; g add -A; g commit -qm "docs: six"
echo CLEAN > "$FAKE/mergestate"; echo APPROVED > "$FAKE/review"; rm -f "$T/moved"; before=$(wc -l < "$GATES")
LAND_TEST="echo gate >> $GATES; [ -f $T/moved ] || { touch $T/moved; git -C $M pull -q origin main 2>/dev/null; echo m2 > $M/m2; git -C $M add -A; git -C $M commit -qm 'main moved during the gate'; git -C $M push -q origin main; }" land > "$T/o16"; rc=$?
mover=$(git -C "$M" rev-parse HEAD)
[ $rc = 0 ] && [ "$(wc -l < "$GATES")" = $((before + 1)) ] && git --git-dir="$ORIGIN" merge-base --is-ancestor "$mover" main && grep -q "the land lock was held [0-9]*s for the merge" "$T/o16"; ok $? "main moved during the gate: rebased onto it in the land lock, merged with no second gate; the moved commit is kept (rc $rc)"
g reset -q --hard HEAD~1; rm -f "$FAKE/mergestate" "$FAKE/review"
pushed() { [ "$(git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/lane)" = "$(g rev-parse HEAD)" ]; }
# 17. no Windows gate at a merge: a host PR merges on the gate alone (LAND_WIN_TEST, set above, is never run)
echo CLEAN > "$FAKE/mergestate"; echo APPROVED > "$FAKE/review"; g fetch -q origin main; g reset -q --hard origin/main; : > "$WINS"
mkdir -p "$LANE/native/host/src"; echo 'fn a() {}' > "$LANE/native/host/src/a.rs"; g add -A; g commit -qm "host: a"
land > "$T/o17"; rc=$?; [ $rc = 0 ] && [ ! -s "$WINS" ] && grep -q "landed lane" "$T/o17" && ! grep -q -i "windows gate" "$T/o17"; ok $? "a host PR merges without any Windows gate (rc $rc)"
# 18-22. the real gate (scripts/land-gate.sh) with a stand-in cargo: what each PR compiles and tests
printf '#!/bin/sh\necho "$(basename "$PWD") $*" >> %s\ncase "$*" in *FAILME*) exit 1;; esac\n[ -f "$PWD/FAIL" ] && exit 1\nexit 0\n' "$T/cargolog" > "$T/cargo"; chmod +x "$T/cargo"
printf '#!/bin/sh\necho "wincheck $1" >> %s\n[ -f "$PWD/WINFAIL" ] && exit 1\nexit 0\n' "$T/cargolog" > "$T/wincheck"; chmod +x "$T/wincheck"
gland() { : > "$T/cargolog"; (cd "$LANE" && LAND_GATE_CARGO=$T/cargo LAND_GATE_WINCHECK=$T/wincheck LAND_GATE=local sh -c 'unset LAND_TEST; sh scripts/land.sh' 2>&1); }
mkdir -p "$LANE/docs" "$LANE/mobile" "$LANE/web/src"; echo d > "$LANE/docs/x.md"; echo m > "$LANE/mobile/m.kt"; echo w > "$LANE/web/src/a.ts"; echo s > "$LANE/scripts/s.sh"; g add -A; g commit -qm "docs, mobile, web sources, scripts"
gland > "$T/o18"; rc=$?; [ $rc = 0 ] && [ ! -s "$T/cargolog" ] && grep -q "nothing to compile: the PR touches no crate" "$T/o18" && grep -q "gate passed in [0-9]*s" "$T/o18"; ok $? "docs/mobile/web sources/scripts: nothing compiled, landed (rc $rc)"
echo 'fn b() {}' > "$LANE/native/host/src/b.rs"; g add -A; g commit -qm "host: b"
gland > "$T/o19"; rc=$?; [ $rc = 0 ] && [ "$(cut -d' ' -f1-3 "$T/cargolog" | sort | tr '\n' '|')" = "host test --locked|wincheck host|" ] && grep -q "^host test --locked --offline --check-bins --" "$T/cargolog" && ! grep -q -- "--skip e2e" "$T/cargolog" && grep -q "gate: passed in .*host: unit tests [0-9]*s, host: Windows check [0-9]*s" "$T/o19"; ok $? "a host PR: one job, test --locked with its programs checked without cfg(test) (--check-bins) (includes in-crate e2e to match main-build) and the Windows cross-compile check of the host alone, timed (rc $rc)"
mkdir -p "$LANE/web/dist"; echo '<html>1' > "$LANE/web/dist/index.html"; printf '%s\n' 'macro_rules! asset { ($p:literal) => { include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/dist/", $p)) } }' > "$LANE/native/host/src/webingress.rs"; g add -A; g commit -qm "host: embeds web/dist"; gland > /dev/null
echo '<html>2' > "$LANE/web/dist/index.html"; g commit -qam "web/dist only"
gland > "$T/o20"; rc=$?; [ $rc = 0 ] && [ ! -s "$T/cargolog" ] && grep -q "host: web/dist only: every file it names is there; no build" "$T/o20"; ok $? "a web/dist-only PR builds nothing (the hub embeds web/dist), and lands (rc $rc)"
mkdir -p "$LANE/native/gpui/src"; echo 'fn g() {}' > "$LANE/native/gpui/src/g.rs"; g add -A; g commit -qm "gpui: g"
gland > "$T/o21"; rc=$?; [ $rc = 0 ] && [ "$(cut -d' ' -f1 "$T/cargolog" | sort -u | tr '\n' ' ')" = "gpui wincheck " ] && grep -q -x "wincheck gpui" "$T/cargolog"; ok $? "a gpui PR: the gpui crate alone, its Windows check too (rc $rc)"
grep -q -x "gpui check --locked --offline --features cef --tests" "$T/cargolog" && grep -q "gate: passed in .*gpui: with the browser engine [0-9]*s" "$T/o21"; ok $? "a gpui PR is checked with the browser engine"
! grep -q "browser engine" "$T/o19" "$T/o18"; ok $? "a PR that does not touch gpui is not"
# 21a. the engine's check: red for the PR's own error; an engine that cannot be fetched is asked for twice, said in the summary, and fails nothing
printf '#!/bin/sh\necho "$(basename "$PWD") $*" >> %s\ncase "$*" in *cef*) cat "$SAYS"; exit 101;; esac\nexit 0\n' "$T/cargolog" > "$T/engcargo"; chmod +x "$T/engcargo"
eland() { : > "$T/cargolog"; (cd "$LANE" && SAYS=$1 LAND_GATE_BASE=origin/main LAND_GATE_LOCAL=1 LAND_GATE_CARGO=$T/engcargo LAND_GATE_WINCHECK=$T/wincheck bash scripts/land-gate.sh 2>&1); }
echo 'fn g2() {}' > "$LANE/native/gpui/src/g2.rs"; g add -A; g commit -qm "gpui: g2"
printf 'error[E0308]: mismatched types\n  --> src/a.rs:1:1\nerror: could not compile `backplane-gpui` (bin "backplane-gpui") due to 1 previous error\n' > "$T/s-code"
printf 'error: failed to run custom build command for `cef-dll-sys v1.0.0`\n\nCaused by:\n  process did not exit successfully\n' > "$T/s-engine"
printf 'error: failed to download `cef v1.0.0`\n\nCaused by:\n  attempting to make an HTTP request, but --offline was specified\n' > "$T/s-crate"
printf 'error: the lock file Cargo.lock needs to be updated but --locked was passed to prevent this\n' > "$T/s-lock"
for s in code lock; do eland "$T/s-$s" > "$T/o21-$s"; rc=$?; [ $rc = 1 ] && tail -n 1 "$T/o21-$s" | grep -q "gate: FAILED .*gpui: with the browser engine FAILED" && [ "$(grep -c cef "$T/cargolog")" = 1 ]; ok $? "the engine's build broken by the PR ($s): the gate fails (rc $rc)"; done
for s in engine crate; do eland "$T/s-$s" > "$T/o21-$s"; rc=$?; [ $rc = 0 ] && tail -n 1 "$T/o21-$s" | grep -q "gate: passed .*gpui: with the browser engine NOT CHECKED" && [ "$(grep -c cef "$T/cargolog")" = 2 ] && [ "$(grep cef "$T/cargolog" | grep -vc offline)" = 1 ]; ok $? "nothing fetched ($s): asked twice, NOT CHECKED in the summary, no failure (rc $rc)"; done
# 21c. a test that writes into the source tree fails a gate whose tests run here, and the file is named
printf '#!/bin/sh\n: > .new\nexit 0\n' > "$T/leavecargo"; chmod +x "$T/leavecargo"
(cd "$LANE" && LAND_GATE_BASE=origin/main LAND_GATE_LOCAL=1 LAND_GATE_CARGO=$T/leavecargo LAND_GATE_WINCHECK=$T/wincheck LAND_GATE_ENGINE=true bash scripts/land-gate.sh) > "$T/o21c" 2>&1; rc=$?; rm -f "$LANE/native/gpui/.new"
[ $rc = 1 ] && grep -q "^> ?? native/gpui/.new" "$T/o21c" && tail -n 1 "$T/o21c" | grep -q "gate: FAILED .*gpui: unit tests FAILED"; ok $? "a file the tests leave in the source tree fails the gate, by name (rc $rc)"
# 21b. a PR touching both host and gpui runs all 5 checks (host test with its --bins check, host wincheck, gpui test, gpui wincheck, gpui with the engine) in parallel
printf '#!/bin/sh\nsleep 1; echo "$(basename "$PWD") $*" >> %s\nexit 0\n' "$T/cargolog" > "$T/slowcargo"; chmod +x "$T/slowcargo"
printf '#!/bin/sh\nsleep 1; echo "wincheck $1" >> %s\nexit 0\n' "$T/cargolog" > "$T/slowwin"; chmod +x "$T/slowwin"
echo 'fn p1() {}' > "$LANE/native/host/src/p1.rs"; echo 'fn p2() {}' > "$LANE/native/gpui/src/p2.rs"; g add -A; g commit -qm "host+gpui: parallel gate"
tpar0=$(date +%s); : > "$T/cargolog"
(cd "$LANE" && LAND_GATE_CARGO=$T/slowcargo LAND_GATE_WINCHECK=$T/slowwin LAND_GATE=local sh -c 'unset LAND_TEST; sh scripts/land.sh' > "$T/o21b" 2>&1); rc=$?
tpardt=$(( $(date +%s) - tpar0 ))
[ $rc = 0 ] && [ "$tpardt" -lt 4 ] && [ "$(wc -l < "$T/cargolog")" = 5 ] && grep -q "running 5 checks in parallel" "$T/o21b"; ok $? "a host+gpui PR runs all 5 gate checks in parallel (${tpardt}s < 4s, rc $rc)"
touch "$LANE/native/host/FAIL"; echo 'fn c() {}' > "$LANE/native/host/src/c.rs"; g add -A; g commit -qm "host: c, failing"; before=$(git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/lane)
gland > "$T/o22"; rc=$?; [ $rc != 0 ] && grep -q "gate: FAILED" "$T/o22" && grep -q "the gate failed (above); nothing pushed" "$T/o22" && [ "$(git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/lane)" = "$before" ]; ok $? "a failing check: the gate fails, nothing pushed (rc $rc)"
# 23. a Windows-only compile error (the cross-compile check fails, Linux is fine) stops the landing
rm -f "$LANE/native/host/FAIL"; touch "$LANE/WINFAIL"; echo 'fn d() {}' > "$LANE/native/host/src/d.rs"; g add -A; g commit -qm "host: d, Windows-only error"; before=$(git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/lane)
gland > "$T/o23"; rc=$?; [ $rc != 0 ] && grep -q "host: Windows cross-compile check: FAILED" "$T/o23" && [ "$(git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/lane)" = "$before" ]; ok $? "a Windows-only compile error fails the gate, nothing pushed (rc $rc)"
# 24. i18n/*.msg changed, the generated catalog not made again: the gate names the stale file and its generator; made again, it lands
rm -f "$LANE/WINFAIL"; mkdir -p "$LANE/i18n" "$LANE/mobile/android/app/src/main/java/dev/backplane/mobile"
printf 'import pathlib\nr = pathlib.Path(__file__).resolve().parent.parent\n(r / "mobile/android/app/src/main/java/dev/backplane/mobile/Msg.kt").write_text("// " + (r / "i18n/en.msg").read_text())\n' > "$LANE/scripts/i18n-android.py"
echo 'a.b = A' > "$LANE/i18n/en.msg"; (cd "$LANE" && python3 scripts/i18n-android.py); g add -A; g commit -qm "i18n: a.b, its catalog"; gland > /dev/null
echo 'a.c = C' >> "$LANE/i18n/en.msg"; g commit -qam "i18n: a.c, no catalog"
gland > "$T/o24"; rc=$?; [ $rc != 0 ] && grep -q "i18n: FAILED: mobile/android/app/src/main/java/dev/backplane/mobile/Msg.kt is stale ([0-9]* lines differ): run python3 scripts/i18n-android.py and commit it" "$T/o24"; ok $? "a .msg change without its catalog fails the gate, naming the generator (rc $rc)"
(cd "$LANE" && python3 scripts/i18n-android.py); g commit -qam "i18n: catalog"
gland > "$T/o24b"; rc=$?; [ $rc = 0 ] && grep -q "i18n: the catalogs are what i18n/\*.msg makes" "$T/o24b"; ok $? "the catalog made again: the gate passes and it lands (rc $rc)"
# 30. the gate outside the land lock, the merge inside it (held for seconds), lanes gating side by side
echo CLEAN > "$FAKE/mergestate"; echo APPROVED > "$FAKE/review"; export FAKE_LOCKFILE=$T/locks/bp-land.lock; : > "$FAKE/mergelock"
nl() { git -C "$T/main" fetch -q origin main; git -C "$T/main" worktree add -q -b "$1" "$T/l-$1" origin/main 2>/dev/null; echo "x $1" > "$T/l-$1/$2"; git -C "$T/l-$1" add -A; git -C "$T/l-$1" commit -qm "$1: $2"; }
lland() { (cd "$T/l-$1" && sh scripts/land.sh 2>&1); }
nl p1 docs/p1.md; : > "$T/gl"
LAND_TEST="if flock -n $T/locks/bp-land.lock true; then echo gate-lock-free; else echo gate-lock-held; fi >> $T/gl" lland p1 > "$T/o30"; rc=$?
[ $rc = 0 ] && [ "$(cat "$T/gl")" = gate-lock-free ] && [ "$(cat "$FAKE/mergelock")" = held ] && flock -n "$T/locks/bp-land.lock" true && grep -q "the land lock was held [0-9]*s for the merge" "$T/o30"; ok $? "the gate holds no lock; the merge holds the land lock, released after (rc $rc)"
# 31. two lanes gate at once (each gate 2 s), then merge one after the other: both land
nl p2 docs/p2.md; nl p3 docs/p3.md; : > "$T/gt"
G2="echo start >> $T/gt; sleep 2; echo end >> $T/gt"
( LAND_TEST="$G2" lland p2 > "$T/o31a" ) & a=$!; ( LAND_TEST="$G2" lland p3 > "$T/o31b" ) & b=$!; wait $a; ra=$?; wait $b; rb=$?
[ $ra = 0 ] && [ $rb = 0 ] && [ "$(head -n 2 "$T/gt" | tr '\n' ' ')" = "start start " ] && git --git-dir="$ORIGIN" cat-file -e main:docs/p2.md && git --git-dir="$ORIGIN" cat-file -e main:docs/p3.md; ok $? "two lanes gate at the same time and both merge, serialized in the lock ($ra $rb)"
# 32. main moves during a gate in a way that conflicts: the rebase in the lock stops with a line, the lock is released, nothing is pushed
nl p4 docs/shared.md; nl p5 docs/shared.md
LAND_TEST="[ -f $T/p4done ] || { touch $T/p4done; (cd $T/l-p4 && LAND_TEST=true sh scripts/land.sh >/dev/null 2>&1); }" lland p5 > "$T/o32"; rc=$?
[ $rc != 0 ] && grep -q "p5 conflicts with main .* (in the land lock): resolve it" "$T/o32" && ! git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/p5 >/dev/null && flock -n "$T/locks/bp-land.lock" true; ok $? "a conflict found in the lock: a clear line, the lock released, nothing pushed (rc $rc)"
# 33. GitHub refuses the merge once (main moved in that instant): rebased and merged again inside the lock, no second gate
nl p6 docs/p6.md; touch "$FAKE/refuse-once"; : > "$T/g33"
LAND_TEST="echo g >> $T/g33" lland p6 > "$T/o33"; rc=$?
[ $rc = 0 ] && grep -q "GitHub refused the merge of PR #[0-9]* (main moved?): rebasing again, in the lock" "$T/o33" && [ "$(wc -l < "$T/g33")" = 1 ] && git --git-dir="$ORIGIN" cat-file -e main:docs/p6.md; ok $? "GitHub refused once: rebased and merged in the lock, one gate (rc $rc)"
# 33b. the pull request was edited after ios went green, so GitHub misses it on that head (#4024): the same commit under a new id, one gate
nl p6b docs/p6b.md; : > "$FAKE/edited"; : > "$T/g33b"; was=$(git -C "$T/l-p6b" rev-parse HEAD)
LAND_TEST="echo g >> $T/g33b" lland p6b > "$T/o33b"; rc=$?; now=$(git --git-dir="$ORIGIN" rev-parse main)
[ $rc = 0 ] && grep -q "does not see the green ios of PR #[0-9]*" "$T/o33b" && [ "$(wc -l < "$T/g33b")" = 1 ] && [ "$now" != "$was" ] && git --git-dir="$ORIGIN" cat-file -e main:docs/p6b.md; ok $? "GitHub misses ios after an edit: a new id, merged, one gate (rc $rc)"
rm -f "$FAKE/edited"
# 34. the old way, wrapped in bp-lock.sh land: no deadlock, it lands, and says the wrapper is not needed
nl p7 docs/p7.md
(cd "$T/l-p7" && LAND_TEST=true sh scripts/bp-lock.sh land -- sh scripts/land.sh) > "$T/o34" 2>&1; rc=$?
[ $rc = 0 ] && grep -q "already inside the land lock" "$T/o34" && git --git-dir="$ORIGIN" cat-file -e main:docs/p7.md; ok $? "wrapped in bp-lock.sh land: no deadlock, landed, told to drop the wrapper (rc $rc)"
# 35. a commit made in the worktree while it gated: the merge phase refuses it (only what the gate passed lands)
nl p8 docs/p8.md
LAND_TEST="echo more > $T/l-p8/docs/p8b.md; git -C $T/l-p8 add -A; git -C $T/l-p8 commit -qm 'p8: after the gate'" lland p8 > "$T/o35"; rc=$?
[ $rc != 0 ] && grep -q "p8 changed since the gate" "$T/o35" && ! git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/p8 >/dev/null; ok $? "a commit made during the gate is refused, nothing pushed (rc $rc)"
# 36. main takes an i18n change while a lane gates (its catalogs made before): the rebase in the land lock merges cleanly, the catalogs are made
# again there, found stale, and nothing is pushed
nl p9 docs/p9.md
LAND_TEST="git -C $T/main pull -q origin main && echo 'a.z = Z' >> $T/main/i18n/en.msg && git -C $T/main commit -qam 'main: a.z, no catalog' && git -C $T/main push -q origin HEAD:main" lland p9 > "$T/o36"; rc=$?
[ $rc != 0 ] && grep -q "i18n catalogs are stale" "$T/o36" && ! git --git-dir="$ORIGIN" rev-parse -q --verify refs/heads/p9 >/dev/null && flock -n "$T/locks/bp-land.lock" true; ok $? "an i18n change main took during the gate: the catalogs made again in the lock, stale, nothing pushed (rc $rc)"
# 37. main gains a catalog key, the PR adds another: the .msg files merge, the generated Msg.kt (one line here) conflicts; land.sh makes it again
# from the merged .msg, the rebase goes on, and it lands with both keys. 38. a conflict in a .msg itself still stops it.
M=$T/main; git -C "$M" pull -q origin main
printf 'import pathlib\nr = pathlib.Path(__file__).resolve().parent.parent\nt = (r / "i18n/en.msg").read_text().split()\n(r / "mobile/android/app/src/main/java/dev/backplane/mobile/Msg.kt").write_text("// " + " ".join(t) + "\\n")\n' > "$M/scripts/i18n-android.py"
printf 'k1.a = A\nk2.a = A\nk3.a = A\nk4.a = A\nk5.a = A\nk6.a = A\nk7.a = A\nk8.a = A\n' > "$M/i18n/en.msg"; (cd "$M" && python3 scripts/i18n-android.py)
git -C "$M" add -A; git -C "$M" commit -qm "main: one-line catalog"; git -C "$M" push -q origin HEAD:main
nl p10 docs/p10.md; sed -i 's/^k8.a = A$/&\nk9.pr = P/' "$T/l-p10/i18n/en.msg"; (cd "$T/l-p10" && python3 scripts/i18n-android.py); git -C "$T/l-p10" commit -qam "p10: k9.pr"
nl p11 docs/p11.md; sed -i 's/^k1.a = A$/k0.main = M\n&/' "$T/l-p11/i18n/en.msg"; (cd "$T/l-p11" && python3 scripts/i18n-android.py); git -C "$T/l-p11" commit -qam "p11: k0.main"
(cd "$T/l-p11" && LAND_TEST=true sh scripts/land.sh) > /dev/null 2>&1
LAND_TEST=true lland p10 > "$T/o37"; rc=$?
cat=$(git --git-dir="$ORIGIN" show main:mobile/android/app/src/main/java/dev/backplane/mobile/Msg.kt)
[ $rc = 0 ] && grep -q "conflicted only in generated catalogs (mobile/android/app/src/main/java/dev/backplane/mobile/Msg.kt): made again" "$T/o37" \
  && case "$cat" in *k0.main*k9.pr*) true;; *) false;; esac; ok $? "main and the PR each add a key: Msg.kt conflicts alone, made again from the merged .msg, landed with both (rc $rc)"
nl p12 docs/p12.md; sed -i 's/^k5.a = A$/k5.a = PR/' "$T/l-p12/i18n/en.msg"; (cd "$T/l-p12" && python3 scripts/i18n-android.py); git -C "$T/l-p12" commit -qam "p12: k5"
nl p13 docs/p13.md; sed -i 's/^k5.a = A$/k5.a = MAIN/' "$T/l-p13/i18n/en.msg"; (cd "$T/l-p13" && python3 scripts/i18n-android.py); git -C "$T/l-p13" commit -qam "p13: k5"
(cd "$T/l-p13" && LAND_TEST=true sh scripts/land.sh) > /dev/null 2>&1; h12=$(git -C "$T/l-p12" rev-parse HEAD)
LAND_TEST=true lland p12 > "$T/o38"; rc=$?
[ $rc != 0 ] && grep -q "p12 conflicts with main" "$T/o38" && [ "$(git -C "$T/l-p12" rev-parse HEAD)" = "$h12" ] && [ -z "$(git -C "$T/l-p12" status --porcelain)" ]; ok $? "a conflict in a .msg itself: stopped as before, the branch as it was (rc $rc)"
# 39. git push and fetch run with i2cjak's GH_TOKEN (the active gh account is another one); the gate (LAND_TEST) never sees it
HK=$(git -C "$T/main" rev-parse --path-format=absolute --git-common-dir)/hooks; mkdir -p "$HK"
printf '#!/bin/sh\necho "${GH_TOKEN:-none}" >> %s\n' "$T/pushtok" > "$HK/pre-push"; chmod +x "$HK/pre-push"; : > "$T/pushtok"; : > "$T/gatetok"
nl p14 docs/p14.md
LAND_TEST="echo \"\${GH_TOKEN:-none}\" >> $T/gatetok" lland p14 > "$T/o39"; rc=$?; rm -f "$HK/pre-push"
[ $rc = 0 ] && [ -s "$T/pushtok" ] && [ "$(sort -u "$T/pushtok")" = fake-token ] && [ "$(cat "$T/gatetok")" = none ] && ! grep -q fake-token "$T/o39"; ok $? "git push gets i2cjak's GH_TOKEN, the gate gets none, it is never printed (rc $rc)"
! grep -n -E '(^|[^a-z_])git (fetch|push)[^#]*origin' "$ROOT/scripts/land.sh" | grep -v -E '^[0-9]+:\s*#|gitr '; ok $? "every git fetch/push against origin goes through gitr (i2cjak's token)"
grep -q 'not running git' "$ROOT/scripts/land.sh" && (export FAKE_NOLOGIN=1; gh_prog=$LAND_GH; eval "$(grep '^gitr()' "$ROOT/scripts/land.sh")"; ! gitr --version >/dev/null 2>&1); ok $? "gitr runs no git when i2cjak's token cannot be read"
unset FAKE_LOCKFILE
# 40-44. admin bypass when BLOCKED on review (CODEOWNERS) and MERGEABLE; never bypasses CONFLICTING/DIRTY/BEHIND/CHANGES_REQUESTED or non-admin
echo BLOCKED > "$FAKE/mergestate"; echo REVIEW_REQUIRED > "$FAKE/review"; echo MERGEABLE > "$FAKE/mergeable"
nl p15 docs/p15.md
(cd "$T/l-p15" && FAKE_ADMIN=true LAND_TEST=true sh scripts/land.sh --dry-merge 2>&1) > "$T/o40a"; rc=$?
[ $rc = 0 ] && grep -q "would run: gh pr merge [0-9]* --rebase --admin --match-head-commit" "$T/o40a" && ! git --git-dir="$ORIGIN" cat-file -e main:docs/p15.md 2>/dev/null; ok $? "admin BLOCKED dry-merge: says --admin, merges nothing (rc $rc)"
: > "$FAKE/mergeargs"
FAKE_ADMIN=true FAKE_IOS=failure LAND_TEST=true lland p15 > "$T/ios-red"; rc=$?
[ $rc = 1 ] && grep -q "ios check .*ended with failure" "$T/ios-red" && ! git --git-dir="$ORIGIN" cat-file -e main:docs/p15.md 2>/dev/null; ok $? "ios failure blocks an admin merge"
FAKE_ADMIN=true FAKE_IOS=skipped LAND_TEST=true lland p15 > "$T/ios-skipped"; rc=$?
[ $rc = 1 ] && grep -q 'ended with skipped' "$T/ios-skipped"; ok $? "skipped ios cannot merge"
FAKE_ADMIN=true FAKE_IOS=churn LAND_TRIES=2 LAND_TEST=true lland p15 > "$T/ios-churn"; rc=$?
[ $rc = 1 ] && grep -q 'after 2 iOS waits' "$T/ios-churn"; ok $? "a moving main cannot restart iOS waits forever"
touch "$FAKE/ios-pending"
FAKE_ADMIN=true LAND_TEST=true lland p15 > "$T/o40b"; rc=$?
[ $rc = 0 ] && grep -q "outside the land lock" "$T/o40b" && grep -q "review override available after iOS checks" "$T/o40b" && grep -q "admin=1" "$FAKE/mergeargs" && git --git-dir="$ORIGIN" cat-file -e main:docs/p15.md; ok $? "admin BLOCKED (REVIEW_REQUIRED) + MERGEABLE: merges with --admin (rc $rc)"
# 40c. main moves while ios runs: the rebased head's own result, kept by CI (scripts/ios-keep.py), is waited for in the same lock. One wait is allowed here, so a second would fail
keepland() { rm -f "$FAKE"/ios-first "$FAKE"/ios-moved "$FAKE"/ios.*; (export FAKE_ADMIN=true FAKE_IOS=rebased LAND_TRIES=1 LAND_TEST=true; lland "$1"); }
nl k1 docs/k1.md; FAKE_IOS_NEXT=success keepland k1 > "$T/o40c"; rc=$?
[ $rc = 0 ] && grep -q "in the lock, for it to be kept" "$T/o40c" && git --git-dir="$ORIGIN" cat-file -e main:docs/k1.md; ok $? "a green ios and a main that moved: the kept result is waited for in the lock, then merged (rc $rc)"
# the old head's success merges nothing: the new head's own result decides, failed, cancelled or still open
for end in failure cancelled; do nl "k-$end" "docs/k-$end.md"; FAKE_IOS_NEXT=$end keepland "k-$end" > "$T/o40d"; rc=$?
  [ $rc = 1 ] && grep -q "ended with $end" "$T/o40d" && ! git --git-dir="$ORIGIN" cat-file -e "main:docs/k-$end.md" 2>/dev/null; ok $? "a rebased head whose ios ended with $end is not merged on the old head's success (rc $rc)"; done
nl k2 docs/k2.md; LAND_KEEP_S=0 FAKE_IOS_NEXT=pending keepland k2 > "$T/o40e"; rc=$?
[ $rc = 1 ] && grep -q "after 1 iOS waits" "$T/o40e" && ! git --git-dir="$ORIGIN" cat-file -e main:docs/k2.md 2>/dev/null; ok $? "a rebased head whose ios is still open after the wait is not merged, and the lock is released (rc $rc)"
echo NONE > "$FAKE/review"; nl p16 docs/p16.md; : > "$FAKE/mergeargs"
FAKE_ADMIN=true LAND_TEST=true lland p16 > "$T/o41"; rc=$?
[ $rc = 0 ] && grep -q "admin=1" "$FAKE/mergeargs" && git --git-dir="$ORIGIN" cat-file -e main:docs/p16.md; ok $? "admin BLOCKED (NONE) + MERGEABLE: merges with --admin (rc $rc)"
echo CHANGES_REQUESTED > "$FAKE/review"; nl p17 docs/p17.md; : > "$FAKE/mergeargs"
FAKE_ADMIN=true LAND_TEST=true lland p17 > "$T/o42"; rc=$?
[ $rc = 3 ] && grep -q "changes requested" "$T/o42" && [ ! -s "$FAKE/mergeargs" ]; ok $? "admin BLOCKED + CHANGES_REQUESTED: refuses to bypass (rc $rc)"
echo REVIEW_REQUIRED > "$FAKE/review"; echo CONFLICTING > "$FAKE/mergeable"; nl p18 docs/p18.md; : > "$FAKE/mergeargs"
FAKE_ADMIN=true LAND_TRIES=2 LAND_TEST=true lland p18 > "$T/o43"; rc=$?
[ $rc = 1 ] && grep -q "still CONFLICTING after 2 tries" "$T/o43" && [ ! -s "$FAKE/mergeargs" ]; ok $? "admin BLOCKED + CONFLICTING: refuses to merge (rc $rc)"
echo MERGEABLE > "$FAKE/mergeable"; echo DIRTY > "$FAKE/mergestate"; nl p19 docs/p19.md; : > "$FAKE/mergeargs"
FAKE_ADMIN=true LAND_TRIES=2 LAND_TEST=true lland p19 > "$T/o44"; rc=$?
[ $rc = 1 ] && grep -q "still DIRTY after 2 tries" "$T/o44" && [ ! -s "$FAKE/mergeargs" ]; ok $? "admin DIRTY: still refuses to merge (rc $rc)"
echo BLOCKED > "$FAKE/mergestate"; echo REVIEW_REQUIRED > "$FAKE/review"; nl p20 docs/p20.md; : > "$FAKE/mergeargs"
FAKE_ADMIN=false LAND_TEST=true lland p20 > "$T/o45"; rc=$?
[ $rc = 3 ] && grep -q "waiting for an approving review" "$T/o45" && [ ! -s "$FAKE/mergeargs" ]; ok $? "non-admin BLOCKED + REVIEW_REQUIRED: exits 3, never bypasses (rc $rc)"
rm -f "$FAKE/mergeable"
# 50-58. CI is the gate (no LAND_TEST): pushed at once, `check` for exactly that head decides; the gate from here only when CI has no run or no machine
echo CLEAN > "$FAKE/mergestate"; echo APPROVED > "$FAKE/review"
printf '#!/bin/bash\necho "gate: ran from here" >&2; echo g >> %s\nexit ${GATE_RC:-0}\n' "$T/localgate" > "$T/standin-gate"
ciland() { : > "$T/localgate"; : > "$FAKE/ci-heads"; cp "$T/standin-gate" "$T/l-$1/scripts/land-gate.sh"; git -C "$T/l-$1" update-index --skip-worktree scripts/land-gate.sh 2>/dev/null; (cd "$T/l-$1" && unset LAND_TEST && sh scripts/land.sh 2>&1); }
on_main() { git --git-dir="$ORIGIN" cat-file -e "main:docs/$1.md" 2>/dev/null; }
nl c1 docs/c1.md; touch "$FAKE/ci-wait"; head=$(git -C "$T/l-c1" rev-parse HEAD); ciland c1 > "$T/o50"; rc=$?
[ $rc = 0 ] && on_main c1 && [ ! -s "$T/localgate" ] && [ "$(sort -u "$FAKE/ci-heads")" = "$head" ] && grep -q "gate passed in [0-9]*s (CI)" "$T/o50" && [ "$(grep -n "opened PR" "$T/o50" | cut -d: -f1)" -lt "$(grep -n "gate passed" "$T/o50" | cut -d: -f1)" ]; ok $? "pushed and opened first, then CI's check on that very head, then merged; no gate from here (rc $rc)"
for end in failure cancelled skipped timed_out; do nl "c-$end" "docs/c-$end.md"; FAKE_CI=$end ciland "c-$end" > "$T/o51"; rc=$?
  [ $rc = 1 ] && ! on_main "c-$end" && [ ! -s "$T/localgate" ] && grep -q "FAILED: CI" "$T/o51" && [ -f "$FAKE/pr.c-$end" ]; ok $? "CI's check ended with $end: nothing merged, and no second try from here (rc $rc)"; done
nl c9 docs/c9.md; echo null > "$FAKE/ci-edited"; ciland c9 > "$T/o59"; rc=$?; rm -f "$FAKE/ci-edited"
[ $rc = 0 ] && on_main c9 && grep -q "gate passed in [0-9]*s (CI)" "$T/o59"; ok $? "the title was edited: the run that skipped everything is passed over for the one that tests (rc $rc)"
nl c2 docs/c2.md; FAKE_CI=pending FAKE_CI_JOBS='{"id":2,"name":"hub linux","status":"completed","conclusion":"failure","created_at":"2026-01-01T00:00:00Z"},' ciland c2 > "$T/o52"; rc=$?
[ $rc = 1 ] && ! on_main c2 && grep -q "CI failed on PR #[0-9]*: hub linux (https" "$T/o52"; ok $? "a job that failed stops the land at once, by name, with the rest still running (rc $rc)"
nl c3 docs/c3.md; FAKE_CI=pending LAND_CHECK_S=0 ciland c3 > "$T/o53"; rc=$?
[ $rc = 1 ] && ! on_main c3 && grep -q "did not end in 0s" "$T/o53" && [ ! -s "$T/localgate" ]; ok $? "a check that never ends is a failure (rc $rc)"
nl c4 docs/c4.md; FAKE_CI=none LAND_RUN_S=0 ciland c4 > "$T/o54"; rc=$?
[ $rc = 0 ] && on_main c4 && [ -s "$T/localgate" ] && grep -q "CI cannot test this now: GitHub has started no run.*Running the gate from here instead" "$T/o54"; ok $? "no run for the head: the gate from here, and it says so (rc $rc)"
job() { printf '{"id":%s,"name":"%s","status":"%s","conclusion":%s,"created_at":"%s","labels":["self-hosted","%s","backplane"]},' "$1" "$2" "$3" "$4" "${6:-2026-01-01T00:00:00Z}" "$5"; }
stuck=$(job 2 "window linux" queued null linux); plan=$(job 3 plan completed '"success"' linux); export FAKE_GATE_RAN=$T/localgate
nl c5 docs/c5.md; echo "$plan$stuck" > "$FAKE/ci-then"; FAKE_CI=pending FAKE_CI_JOBS=$stuck ciland c5 > "$T/o55"; rc=$?
[ $rc = 0 ] && on_main c5 && [ -s "$T/localgate" ] && grep -q "no machine has taken window linux for 15 minutes. Running the gate from here" "$T/o55"; ok $? "a Linux job no machine takes: the gate from here, and it says so (rc $rc)"
# after that gate CI is asked again: red stops it, green is said, and a Windows or Mac job is waited for and decides
nl d1 docs/d1.md; echo "$plan$stuck$(job 4 "hub macos" completed '"failure"' macos)" > "$FAKE/ci-then"; FAKE_CI=pending FAKE_CI_JOBS=$stuck ciland d1 > "$T/o60"; rc=$?
[ $rc = 1 ] && ! on_main d1 && [ -s "$T/localgate" ] && grep -q "CI failed on PR #[0-9]*: hub macos (https" "$T/o60"; ok $? "CI went red while the gate ran from here: nothing merged (rc $rc)"
nl d2 docs/d2.md; echo end=success > "$FAKE/ci-then"; FAKE_CI=pending FAKE_CI_JOBS=$stuck ciland d2 > "$T/o61"; rc=$?
[ $rc = 0 ] && on_main d2 && grep -q "CI's check is green by now too" "$T/o61"; ok $? "CI went green while the gate ran from here: said (rc $rc)"
for end in success failure; do nl "d3-$end" "docs/d3-$end.md"; printf '%s\n' "$stuck" "$plan$stuck$(job 4 "hub windows" in_progress null windows)" "$plan$stuck$(job 4 "hub windows" completed "\"$end\"" windows)" > "$FAKE/ci-then"
  FAKE_CI=pending FAKE_CI_JOBS=$stuck ciland "d3-$end" > "$T/o62"; rc=$?
  { [ $end = success ] && [ $rc = 0 ] && on_main "d3-$end"; } || { [ $end = failure ] && [ $rc = 1 ] && ! on_main "d3-$end"; } && grep -q "still waiting for CI's hub windows, which it cannot stand in for" "$T/o62"; ok $? "the gate from here is green and a Windows job still runs: waited for, and its $end decides (rc $rc)"; done
for end in cancelled startup_failure timed_out; do nl "d7-$end" "docs/d7-$end.md"; echo "$plan$stuck$(job 4 "hub windows" completed "\"$end\"" windows)" > "$FAKE/ci-then"; FAKE_CI=pending FAKE_CI_JOBS=$stuck ciland "d7-$end" > "$T/o66"; rc=$?
  [ $rc = 1 ] && ! on_main "d7-$end" && [ -s "$T/localgate" ] && grep -q "CI failed on PR #[0-9]*: hub windows (https" "$T/o66"; ok $? "the gate from here is green, hub windows ended $end and check is still pending: nothing merged (rc $rc)"; done
rm -f "$FAKE/ci-then"
# what the gate from here cannot stand in for is never a reason for it, however long it waits
for w in "hub windows:windows" "hub macos:macos"; do n=d4-${w#*:}; nl "$n" "docs/$n.md"; FAKE_CI=pending FAKE_CI_JOBS=$(job 2 "${w%:*}" queued null "${w#*:}") LAND_CHECK_S=1 ciland "$n" > "$T/o63"; rc=$?
  [ $rc = 1 ] && ! on_main "$n" && [ ! -s "$T/localgate" ] && [ "$(grep -c "waiting for a machine for ${w%:*}: no gate here can stand in for it" "$T/o63")" = 1 ] && grep -q "did not end in 1s" "$T/o63"; ok $? "a ${w#*:} job waits for its machine: said once, no gate from here, no merge without it (rc $rc)"; done
nl d5 docs/d5.md; FAKE_CI=pending FAKE_CI_JOBS=$(job 2 ios queued null linux) LAND_CHECK_S=1 ciland d5 > "$T/o64"; rc=$?
[ $rc = 1 ] && [ ! -s "$T/localgate" ] && ! grep -q "ios.*for a machine\|no machine has taken" "$T/o64"; ok $? "ios waiting for its machine is no reason for the gate from here (rc $rc)"
nl d6 docs/d6.md; echo end=success > "$FAKE/ci-then"; FAKE_CI_JOBS=none LAND_QUEUE_S=0 ciland d6 > "$T/o65"; rc=$?; rm -f "$FAKE/ci-then"
[ $rc = 0 ] && on_main d6 && [ -s "$T/localgate" ] && grep -q "its run has had no job for 0 minutes" "$T/o65"; ok $? "a run held back, without a job: the gate from here (rc $rc)"
nl c6 docs/c6.md; GATE_RC=1 FAKE_CI=pending FAKE_CI_JOBS=$stuck ciland c6 > "$T/o56"; rc=$?
[ $rc = 1 ] && ! on_main c6 && grep -q "the gate failed (above); the branch is pushed and PR #[0-9]* stays open" "$T/o56"; ok $? "the gate from here fails: nothing merged (rc $rc)"
nl c7 docs/c7.md; FAKE_IOS=failure ciland c7 > "$T/o57"; rc=$?
[ $rc = 1 ] && ! on_main c7 && grep -q "ios check .*ended with failure" "$T/o57"; ok $? "a green check and a red ios: nothing merged (rc $rc)"
# main moves while CI tests: rebased in the lock, `ios` asked for the new head, `check` not again (that is the rule for every gate)
nl c8 docs/c8.md; head=$(git -C "$T/l-c8" rev-parse HEAD); rm -f "$FAKE"/ios-first "$FAKE"/ios-moved "$FAKE"/ios.*; FAKE_IOS=rebased FAKE_IOS_NEXT=success ciland c8 > "$T/o58"; rc=$?
[ $rc = 0 ] && on_main c8 && [ "$(sort -u "$FAKE/ci-heads")" = "$head" ] && [ "$(git --git-dir="$ORIGIN" rev-parse main)" != "$head" ] && [ "$(ls "$FAKE"/ios.* | wc -l)" = 2 ]; ok $? "main moved: ios on the rebased head, no second check (rc $rc)"
[ $fails = 0 ] && echo "land_pr_test: all passed" || { echo "land_pr_test: $fails failed"; exit 1; }
