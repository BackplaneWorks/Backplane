#!/usr/bin/env bash
# scripts/runners/: the runner setup scripts' dry runs (nothing is installed, registered or started: every file they would install is staged and
# read here) and the job-completed hook on a made-up runner directory. The PowerShell ones run when pwsh is here (PWSH names it; CI's image has it).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd); R="$ROOT/scripts/runners"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/runner-setup.XXXXXX"); trap 'chmod -R u+rwX "$tmp" 2>/dev/null; rm -rf "$tmp"' EXIT
pwsh=${PWSH:-$(command -v pwsh 2>/dev/null || true)}
fail() { echo "FAIL: $*" >&2; exit 1; }
has() { grep -qF -- "$2" "$1" || fail "$1 lacks: $2"; }
hasnt() { ! grep -qF -- "$2" "$1" || fail "$1 must not have: $2"; }

bash -n "$R/setup-linux.sh"; sh -n "$R/setup-macos.sh"; sh -n "$R/job-completed.sh"

# --- Linux: a dry run on a made-up 32-core, 64 GB machine
out="$tmp/linux.out"
BP_CI_NCPU=32 BP_CI_MEM_KB=67108864 bash "$R/setup-linux.sh" --stage "$tmp/linux" --root /data/bp-ci --name-prefix box > "$out" 2>&1 || { cat "$out"; fail "setup-linux.sh dry run"; }
has "$out" "dry run, nothing was changed"
has "$out" "4 runner(s) box-ci-1..4"
s="$tmp/linux/bpci.slice"; u="$tmp/linux/bp-ci-runner@.service"
has "$s" "CPUQuota=2400%"                      # 75 % of 32 cores
has "$s" "MemoryMax=26843545K"                 # 40 % of 64 GB
has "$s" "MemoryHigh=22817013K"
has "$s" "CPUWeight=50"; has "$s" "IOWeight=50"; has "$s" "ManagedOOMMemoryPressure=kill"
has "$u" "User=bp-ci"; has "$u" "Slice=bpci.slice"; has "$u" "ProtectHome=yes"; has "$u" "ProtectSystem=strict"
has "$u" "NoNewPrivileges=yes"; has "$u" "ReadWritePaths=/data/bp-ci"; has "$u" "CapabilityBoundingSet="
has "$u" "ExecStartPre=+/usr/bin/install -o root -g root -m 0644 /data/bp-ci/hooks/env-%i /data/bp-ci/runner-%i/.env"
[ "$(cat "$tmp/linux/hooks/runner-guard.roles")" = ci ] || fail "the Linux runner's role is ci"
cmp -s "$tmp/linux/hooks/runner-guard.sh" "$ROOT/scripts/runner-guard.sh" || fail "the staged guard is not scripts/runner-guard.sh"
for i in 1 2 3 4; do
  e="$tmp/linux/hooks/env-$i"
  has "$e" "ACTIONS_RUNNER_HOOK_JOB_STARTED=/data/bp-ci/hooks/runner-guard.sh"
  has "$e" "ACTIONS_RUNNER_HOOK_JOB_COMPLETED=/data/bp-ci/hooks/job-completed.sh"
  has "$e" "BP_CI_CACHE=/data/bp-ci/cache"; has "$e" "HOME=/data/bp-ci/home/$i"; has "$e" "CARGO_BUILD_JOBS=6"
done
hasnt "$out" "config.sh"
# with a token: registration is planned, the token itself is in no output
printf 'SECRET-REG-TOKEN\n' > "$tmp/tok"
BP_CI_NCPU=8 BP_CI_MEM_KB=16777216 bash "$R/setup-linux.sh" --stage "$tmp/linux2" --name-prefix box2 --token-file "$tmp/tok" > "$out" 2>&1 || { cat "$out"; fail "setup-linux.sh dry run with a token"; }
has "$out" "./config.sh"; has "$out" "--unattended"; has "$out" "box2-ci-1"; hasnt "$out" "SECRET-REG-TOKEN"
[ -f "$tmp/tok" ] || fail "a dry run must leave the token file"
has "$out" "1 runner(s)"
# refused: a root where the units hide everything, bad numbers, an empty token file
for bad in "--root /home/user/ci" "--root relative" "--root /tmp/ci" "--count 0" "--count x" "--mem-pct 95" "--cpu-pct 5" "--user a;b" "--bogus"; do
  # shellcheck disable=SC2086
  if bash "$R/setup-linux.sh" --stage "$tmp/bad" $bad >/dev/null 2>&1; then fail "setup-linux.sh accepted $bad"; fi
done
: > "$tmp/empty"; if bash "$R/setup-linux.sh" --stage "$tmp/bad" --token-file "$tmp/empty" >/dev/null 2>&1; then fail "setup-linux.sh accepted an empty token file"; fi

# --- Linux as containers: the plan for a made-up 16-core, 32 GB machine; nothing is built or started
bash -n "$ROOT/scripts/ci-linux/up-ci.sh"; bash -n "$ROOT/scripts/ci-linux/entrypoint-ci.sh"
up() { BP_CI_NCPU=16 BP_CI_MEM_KB=33554432 bash "$ROOT/scripts/ci-linux/up-ci.sh" --dry-run --state "$tmp/up" "$@"; }
printf 'SECRET-REG-TOKEN\n' | up --prefix box --count 2 > "$out" 2>&1 || { cat "$out"; fail "up-ci.sh dry run"; }
has "$out" "dry run, nothing was started"; has "$out" "put the registration token in bp-ci-1"; hasnt "$out" "SECRET-REG-TOKEN"
[ "$(grep -c 'docker run -d ' "$out")" = 4 ] || fail "two runners and the two small ones"
grep 'docker run -d ' "$out" > "$tmp/up.runs"
while read -r line; do
  for w in "--cap-drop ALL" "--security-opt no-new-privileges" "--restart unless-stopped" "$tmp/up/hooks:/opt/bp/hooks:ro" "$tmp/up/hooks/env:/ci/runner/.env:ro"; do
    case "$line" in *"$w"*) ;; *) fail "a CI container without $w: $line";; esac
  done
  case "$line" in *--privileged*|*docker.sock*|*"--network host"*|*"-v /:"*|*"-v /home:"*|*"-v $HOME:"*) fail "a CI container reaches the host: $line";; esac
done < "$tmp/up.runs"
has "$tmp/up.runs" "--name box-ci-2 --hostname box-ci-2"; has "$tmp/up.runs" "RUNNER_LABEL=backplane-light"; has "$tmp/up.runs" 'RUNNER_LABEL=backplane\,backplane-main'
has "$tmp/up.runs" "--cpus 6 --cpu-shares 512 --memory 6553m --memory-swap 6553m"   # 75 % of 16 cores and 40 % of 32 GB, by two
[ "$(cat "$tmp/up/hooks/runner-guard.roles")" = ci ] || fail "the containers' role is ci"
cmp -s "$tmp/up/hooks/runner-guard.sh" "$ROOT/scripts/runner-guard.sh" || fail "the containers' guard is not scripts/runner-guard.sh"
has "$tmp/up/hooks/env" "ACTIONS_RUNNER_HOOK_JOB_STARTED=/opt/bp/hooks/job-started.sh"; has "$tmp/up/hooks/env" "BP_CI_OWN_TMP=1"
up --no-light < /dev/null > "$out" 2>&1; hasnt "$out" "backplane-light"; hasnt "$out" "registration token in"
for bad in "--count 0" "--count 9" "--mem-pct 95" "--cpu-pct 5" "--prefix a;b" "--bogus"; do
  # shellcheck disable=SC2086
  if up $bad < /dev/null > /dev/null 2>&1; then fail "up-ci.sh accepted $bad"; fi
done

# --- macOS: both roles, in a made-up home
mh="$tmp/machome"; mkdir -p "$mh"
HOME="$mh" sh "$R/setup-macos.sh" --stage "$tmp/mac-ci" --role ci --name mini-ci > "$out" 2>&1 || { cat "$out"; fail "setup-macos.sh ci dry run"; }
has "$out" "labels self-hosted,macos,arm64,backplane,"; has "$out" "dry run, nothing was changed"; hasnt "$out" "config.sh"
[ "$(cat "$tmp/mac-ci/hooks/runner-guard.roles")" = ci ] || fail "the macOS ci runner's role is ci"
has "$tmp/mac-ci/env" "HOME=$mh/bp-runner-ci/home"; has "$tmp/mac-ci/env" "BP_CI_CACHE=$mh/bp-runner-ci/cache"
has "$tmp/mac-ci/env" "ACTIONS_RUNNER_HOOK_JOB_STARTED=$mh/bp-runner-ci/hooks/runner-guard.sh"
HOME="$mh" sh "$R/setup-macos.sh" --stage "$tmp/mac-sign" --role signing > "$out" 2>&1 || { cat "$out"; fail "setup-macos.sh signing dry run"; }
has "$out" "backplane-signing"
[ "$(cat "$tmp/mac-sign/hooks/runner-guard.roles")" = "release nightly testflight" ] || fail "the signing runner's roles"
hasnt "$tmp/mac-sign/env" "HOME="; hasnt "$tmp/mac-sign/env" "BP_CI_CACHE"
for p in "$tmp/mac-ci/works.backplane.runner.ci.plist" "$tmp/mac-sign/works.backplane.runner.signing.plist"; do
  python3 - "$p" <<'PY'
import plistlib, sys
d = plistlib.load(open(sys.argv[1], "rb"))
assert d["ProgramArguments"][0].endswith("/runner/run.sh") and d["KeepAlive"] is True and d["ProcessType"] == "Standard" and d["Nice"] == 10 and d["LowPriorityIO"] is True, d
PY
done
# the daemon form: the same role from boot with nobody signed in, as an account of its own, never the signing role
sh "$R/setup-macos.sh" --stage "$tmp/mac-d" --role ci --daemon --name mini-d > "$out" 2>&1 || { cat "$out"; fail "setup-macos.sh daemon dry run"; }
has "$out" "dry run, nothing was changed"; [ "$(cat "$tmp/mac-d/hooks/runner-guard.roles")" = ci ] || fail "the daemon's role is ci"
has "$tmp/mac-d/env" "ACTIONS_RUNNER_HOOK_JOB_STARTED=/opt/bp-ci/hooks/runner-guard.sh"
python3 - "$tmp/mac-d/works.backplane.runner.ci.plist" <<'PY'
import plistlib, sys
d = plistlib.load(open(sys.argv[1], "rb"))
assert d["UserName"] == d["GroupName"] == "bp-ci" and d["KeepAlive"] is True and d["RunAtLoad"] is True and d["Nice"] == 10, d
PY
# --desktop: in the account's own session, with the label of the jobs that open a window; only ever with --daemon
sh "$R/setup-macos.sh" --stage "$tmp/mac-g" --role ci --daemon --desktop --name mini-g > "$out" 2>&1 || { cat "$out"; fail "setup-macos.sh desktop dry run"; }
has "$out" "backplane,backplane-gui"; has "$tmp/mac-g/works.backplane.runner.ci.plist" "<string>/opt/bp-ci/hooks/run-in-session.sh</string><string>bp-ci</string>"
[ -x "$tmp/mac-g/hooks/run-in-session.sh" ] || fail "setup-macos.sh --desktop did not stage run-in-session.sh"
if grep -q "UserName" "$tmp/mac-g/works.backplane.runner.ci.plist"; then fail "--desktop must start as root: it enters the account's session"; fi
if grep -q "backplane-gui" "$tmp/mac-d/works.backplane.runner.ci.plist" "$tmp/mac-d/env"; then fail "a runner without --desktop got backplane-gui"; fi
has "$tmp/mac-d/env" "BP_CI_CACHE=/Users/bp-ci/cache"
if sh "$R/setup-macos.sh" --stage "$tmp/mac-x" --role ci --desktop >/dev/null 2>&1; then fail "setup-macos.sh took --desktop without --daemon"; fi
if sh "$R/setup-macos.sh" --stage "$tmp/mac-x" --role signing --daemon >/dev/null 2>&1; then fail "setup-macos.sh put the signing role in the CI daemon"; fi
# THE tier wall on a Mac: the ci role refuses an account that holds the signing identity
mkdir -p "$mh/.bp-sign"
if HOME="$mh" sh "$R/setup-macos.sh" --stage "$tmp/mac-bad" --role ci > "$out" 2>&1; then fail "setup-macos.sh put the ci role in an account with ~/.bp-sign"; fi
has "$out" "signing material"
HOME="$mh" sh "$R/setup-macos.sh" --stage "$tmp/mac-sign2" --role signing >/dev/null 2>&1 || fail "the signing role belongs in that account"
rmdir "$mh/.bp-sign"; mkdir -p "$mh/backplane-ios"; : > "$mh/backplane-ios/signing.env"
if HOME="$mh" sh "$R/setup-macos.sh" --stage "$tmp/mac-bad" --role ci >/dev/null 2>&1; then fail "setup-macos.sh put the ci role in an account with signing.env"; fi
if HOME="$mh" sh "$R/setup-macos.sh" --role both >/dev/null 2>&1; then fail "setup-macos.sh accepted --role both"; fi
if sh "$R/setup-macos.sh" --apply --role signing --stage "$tmp/mac-x" >/dev/null 2>&1 && [ "$(uname -s)" != Darwin ]; then fail "setup-macos.sh --apply ran off a Mac"; fi

# --- Windows
if [ -n "$pwsh" ]; then
  for f in "$R/setup-windows.ps1" "$R/job-completed.ps1" "$R/run-in-session.ps1" "$ROOT/scripts/runner-guard.ps1"; do
    # shellcheck disable=SC2016  # PowerShell's variables, not sh's
    BP_PARSE="$f" "$pwsh" -NoLogo -NoProfile -NonInteractive -Command '$e = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($env:BP_PARSE, [ref]$null, [ref]$e); if ($e.Count) { $e | ForEach-Object { [Console]::Error.WriteLine($_.ToString()) }; exit 1 }' || fail "$f does not parse"
  done
  "$pwsh" -NoLogo -NoProfile -NonInteractive -File "$R/setup-windows.ps1" -Stage "$tmp/win" -Name win01-ci > "$out" 2>&1 || { cat "$out"; fail "setup-windows.ps1 dry run"; }
  has "$out" "dry run, nothing was changed"; has "$out" "labels self-hosted,windows,x64,backplane,backplane-main, role ci"; hasnt "$out" "register the runner"
  [ "$(tr -d '\r\n' < "$tmp/win/hooks/runner-guard.roles")" = ci ] || fail "the Windows runner's role is ci"
  cmp -s "$tmp/win/hooks/runner-guard.ps1" "$ROOT/scripts/runner-guard.ps1" || fail "the staged guard is not scripts/runner-guard.ps1"
  has "$tmp/win/env" 'ACTIONS_RUNNER_HOOK_JOB_STARTED=C:\bp-ci\hooks\runner-guard.ps1'
  has "$tmp/win/env" 'ACTIONS_RUNNER_HOOK_JOB_COMPLETED=C:\bp-ci\hooks\job-completed.ps1'
  "$pwsh" -NoLogo -NoProfile -NonInteractive -File "$R/setup-windows.ps1" -Stage "$tmp/wing" -Name win01-ci -Desktop > "$out" 2>&1 || { cat "$out"; fail "setup-windows.ps1 -Desktop dry run"; }
  has "$out" "by the task 'Backplane CI runner win01-ci' in place of the service"; if grep -q "start the service" "$out"; then fail "-Desktop still starts a service"; fi
  [ -s "$tmp/wing/hooks/run-in-session.ps1" ] || fail "setup-windows.ps1 -Desktop did not stage run-in-session.ps1"
  [ ! -e "$tmp/win/hooks/run-in-session.ps1" ] || fail "setup-windows.ps1 staged run-in-session.ps1 without -Desktop"
  if [ "$(uname -s)" = Linux ] && "$pwsh" -NoLogo -NoProfile -NonInteractive -File "$R/setup-windows.ps1" -Apply -Stage "$tmp/winx" >/dev/null 2>&1; then fail "setup-windows.ps1 -Apply ran off Windows"; fi
  win=" and Windows"
else win=" (no pwsh here: Windows not run)"; fi

# --- job-completed.sh: the checkout and the temp files go, the caches stay, nothing outside _work is touched
w="$tmp/r/_work"; mkdir -p "$w/Backplane/Backplane/.git/hooks" "$w/_temp/x" "$tmp/cache/target/r1/native/host" "$tmp/cache/target/r1/native/gpui" "$tmp/cache/sccache" "$tmp/outside/keep"
echo evil > "$w/Backplane/Backplane/.git/hooks/pre-checkout"; echo t > "$w/_temp/x/f"; echo o > "$tmp/outside/keep/f"; echo c > "$tmp/cache/sccache/obj"
mkdir -p "$w/Backplane/Backplane/ro"; echo r > "$w/Backplane/Backplane/ro/f"; chmod -R a-w "$w/Backplane/Backplane/ro"
touch -d '10 days ago' "$tmp/cache/target/r1/native/gpui"
env -i PATH="$PATH" GITHUB_WORKSPACE="$w/Backplane/Backplane" RUNNER_TEMP="$w/_temp" BP_CI_CACHE="$tmp/cache" RUNNER_NAME=r1 BP_CI_MIN_FREE_GB=0 sh "$R/job-completed.sh" >/dev/null || fail "job-completed.sh must exit 0"
[ ! -e "$w/Backplane/Backplane" ] || fail "the checkout is still there"
{ [ -d "$w/_temp" ] && [ -z "$(ls -A "$w/_temp")" ]; } || fail "the temp directory was not emptied"
{ [ -f "$tmp/cache/sccache/obj" ] && [ -d "$tmp/cache/target/r1/native/host" ]; } || fail "the caches must stay"
[ ! -e "$tmp/cache/target/r1/native/gpui" ] || fail "a target/ unused for 10 days must go"
# a workspace that is not below _work, or is a link out of it, is never deleted
ln -s "$tmp/outside/keep" "$w/link"
for ws in "$tmp/outside/keep" "$w/link" "/" "" "relative/_work/x"; do
  env -i PATH="$PATH" GITHUB_WORKSPACE="$ws" RUNNER_TEMP="$ws" sh "$R/job-completed.sh" >/dev/null || fail "job-completed.sh must exit 0"
done
[ -f "$tmp/outside/keep/f" ] || fail "job-completed.sh deleted outside _work"
# as the runner starts it, bash -e, with a directory nobody can delete from: still exit 0, and the rest is done
mkdir -p "$w/Backplane/Backplane" "$w/_temp/a"; mkdir -p "$tmp/bin"; printf '#!/bin/sh\nexit 1\n' > "$tmp/bin/find"; chmod +x "$tmp/bin/find"
env -i PATH="$tmp/bin:$PATH" GITHUB_WORKSPACE="$w/Backplane/Backplane" RUNNER_TEMP="$w/_temp" BP_CI_CACHE="$tmp/cache" RUNNER_NAME=r1 BP_CI_MIN_FREE_GB=0 \
  bash --noprofile --norc -e -o pipefail "$R/job-completed.sh" >/dev/null || fail "job-completed.sh must exit 0 under bash -e"
# a nearly full disk drops this runner's target directories, and only this runner's
mkdir -p "$tmp/cache/target/r2/native/host"
env -i PATH="$PATH" BP_CI_CACHE="$tmp/cache" RUNNER_NAME=r1 BP_CI_MIN_FREE_GB=99999999 sh "$R/job-completed.sh" >/dev/null
{ [ -z "$(ls -A "$tmp/cache/target/r1")" ] && [ -d "$tmp/cache/target/r2/native/host" ]; } || fail "low disk: only this runner's target directories go"

# the heavy lock on a Mac whose runner launchd started: macOS's nohup ends at once there ("can't detach from console"), so the hook may not need it
h=$tmp/hook; mkdir -p "$h/bin"; cp scripts/ci-linux/job-started.sh "$h/"; : > "$h/runner-guard.sh"; echo "$h/the.lock" > "$h/heavy.lock"
printf '#!/bin/sh\necho Darwin\n' > "$h/bin/uname"; printf '#!/bin/sh\nexit 127\n' > "$h/bin/nohup"; printf '#!/bin/sh\nexit 0\n' > "$h/bin/sleep"
printf '#!/bin/sh\n[ "$1 $2 $4" = "-k -t %s" ] || exit 64\nshift 4; exec "$@"\n' "$h/the.lock" > "$h/bin/lockf"; chmod +x "$h"/bin/*
# The runner's worker starts the hook, then works. The lock's holder (its pid is in the.pid) lives as long as the worker, and no longer.
printf '#!/bin/sh\nexec /bin/sleep 0.1\n' > "$h/bin/sleep"
printf '#!/bin/sh\n[ "$1 $2 $4" = "-k -t %s" ] || exit 64\nshift 4; echo $$ > "%s"; exec "$@"\n' "$h/the.lock" "$h/the.pid" > "$h/bin/lockf"
printf '#!/bin/sh\nsh "%s" > "%s" 2>&1 || { echo failed >> "%s"; exit 1; }\necho working >> "%s"\ncat > /dev/null\n' "$h/job-started.sh" "$h/out" "$h/out" "$h/out" > "$h/Runner.Worker"; chmod +x "$h/Runner.Worker"
mkfifo "$h/job"; PATH=$h/bin:$PATH sh "$h/Runner.Worker" < "$h/job" & worker=$!
exec 8> "$h/job"
for _ in $(seq 100); do grep -q "working\|failed" "$h/out" 2>/dev/null && break; /bin/sleep 0.1; done
grep -q working "$h/out" || { cat "$h/out" >&2; echo "the Mac's job-started hook did not get the free lock" >&2; exit 1; }
has "$h/out" "the lock is ours"
holder=$(cat "$h/the.pid"); /bin/sleep 0.5; kill -0 "$holder" 2>/dev/null || fail "the Mac's lock must be held while the job works"
exec 8>&-; wait "$worker"
for _ in $(seq 50); do kill -0 "$holder" 2>/dev/null || break; /bin/sleep 0.1; done
if kill -0 "$holder" 2>/dev/null; then kill "$holder"; fail "the Mac's lock must go with the job's worker"; fi
printf '#!/bin/sh\nexit 0\n' > "$h/bin/ps"; chmod +x "$h/bin/ps"   # nobody above it is a worker (on a CI runner somebody is)
if PATH=$h/bin:$PATH sh "$h/job-started.sh" > "$h/out" 2>&1; then fail "a lock nothing would give back must not be taken"; fi
has "$h/out" "no Runner.Worker above this hook"
echo "runner_setup_test: ok (Linux, macOS$win; job-completed)"
