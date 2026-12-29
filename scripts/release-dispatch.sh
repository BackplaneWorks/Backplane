#!/usr/bin/env bash
# Bring up the self-hosted release runners a release.yml run will ask for, hold each machine's lock while its jobs run, and let go of them after
# (docs/release-runners.md). GitHub cannot start our on-demand local runners or deallocated VMs, so this runs on the desktop:
#
#   scripts/release-dispatch.sh dispatch [--ref main] [-f tag=v0.0.0-dryrun.N ...]   start release.yml by hand (a dry run) and see it through
#   scripts/release-dispatch.sh watch RUN_ID                                          the same for a run already started (a tag push, a nightly)
#
# Which machines: the repo variables (all local machines first, Azure/Boat fallbacks optional):
#   RELEASE_MAC_RUNNER=bp-mac01|bp-mac           backplane-mac01 (primary M4 Pro, ~/bp-runner, lock mac01-release)
#   RELEASE_MAC_RUNNER=hs-mac-mini               hs-mac-mini (second Mac, ~/bp-runner, lock mac-heavy)
#   RELEASE_MAC_SMOKE_RUNNER=bp-mac-smoke        hs-mac-mini (~/bp-runner, lock mac-heavy)
#   RELEASE_LINUX_RUNNER=bp-linux-release        h@backplane (ubuntu:22.04 container bp-linux-release-runner, lock linux-release; or Boat box in ~/.config/bp-ci/linux-box)
#   RELEASE_LINUX_SMOKE_RUNNER=bp-linux-release  same container on h@backplane (or Boat box)
#   RELEASE_ANDROID_RUNNER=bp-android-release    h@backplane (~/bp-android-runner, lock android-release)
#   RELEASE_WIN_RUNNER=bp-win01|bp-win-release   backplane-win01 (local Windows service, lock win01-release)
#   RELEASE_WIN_SMOKE_RUNNER=bp-win01|bp-win-smoke  backplane-win01 (local Windows service, lock win01-release)
#   RELEASE_WIN_RUNNER=bp-winbuild-release       Azure fallback bp-winbuild (scripts/winbuild-up.sh, lock winbuild-vm)
# Only release.yml can publish. Propagate its final result, including a failed
# telemetry check after the build runners have already stopped.
set -euo pipefail
repo=BackplaneWorks/Backplane; here=$(cd "$(dirname "$0")" && pwd)
. "$here/lib-boat-ssh.sh"   # boat ssh works under a hardened ~/.ssh/config
mode=${1:?usage: release-dispatch.sh dispatch [--ref REF] [-f k=v ...] | watch RUN_ID}; shift
# gh 2.46 has no `gh variable get`: read the list once (a failure to read is fatal, never "unset": an empty answer started no machine on rc.2's first run)
vars=$(gh variable list -R "$repo" --json name,value 2>&1) || { echo "release-dispatch: cannot read the repo variables: $vars" >&2; exit 1; }
var() { printf '%s' "$vars" | python3 -c 'import json,sys; print(next((v["value"] for v in json.load(sys.stdin) if v["name"] == sys.argv[1]), ""), end="")' "$1"; }
# the variables, or the same names in the environment (a branch's test run, where the workflow takes the labels as inputs)
win=${RELEASE_WIN_RUNNER-$(var RELEASE_WIN_RUNNER)}
mac=${RELEASE_MAC_RUNNER-$(var RELEASE_MAC_RUNNER)}
lin=${RELEASE_LINUX_RUNNER-$(var RELEASE_LINUX_RUNNER)}
and=${RELEASE_ANDROID_RUNNER-$(var RELEASE_ANDROID_RUNNER)}
mac_smoke=${RELEASE_MAC_SMOKE_RUNNER-$(var RELEASE_MAC_SMOKE_RUNNER)}
win_smoke=${RELEASE_WIN_SMOKE_RUNNER-$(var RELEASE_WIN_SMOKE_RUNNER)}
lin_smoke=${RELEASE_LINUX_SMOKE_RUNNER-$(var RELEASE_LINUX_SMOKE_RUNNER)}
box=$(cat "$HOME/.config/bp-ci/linux-box" 2>/dev/null || true)
lin_host=${BP_LINUX_RUNNER_HOST:-$(cat "$HOME/.config/bp-ci/linux-host" 2>/dev/null || true)}

# a RELEASE_* value this script cannot start a machine for is an error, never a job left queued
case "$win" in ''|bp-win01|bp-win-release|bp-winbuild-release|bp-win-nightly) ;; *) echo "release-dispatch: RELEASE_WIN_RUNNER=$win is not a runner this script knows" >&2; exit 1;; esac
case "$mac" in ''|bp-mac|bp-mac01|hs-mac-mini) ;; *) echo "release-dispatch: RELEASE_MAC_RUNNER=$mac is not a runner this script knows" >&2; exit 1;; esac
case "$lin" in ''|bp-linux-release) ;; *) echo "release-dispatch: RELEASE_LINUX_RUNNER=$lin is not a runner this script knows" >&2; exit 1;; esac
case "$and" in ''|bp-android-release) ;; *) echo "release-dispatch: RELEASE_ANDROID_RUNNER=$and is not a runner this script knows" >&2; exit 1;; esac
case "$mac_smoke" in ''|bp-mac|bp-mac01|bp-mac-smoke|hs-mac-mini) ;; *) echo "release-dispatch: RELEASE_MAC_SMOKE_RUNNER=$mac_smoke is not a runner this script knows" >&2; exit 1;; esac
case "$win_smoke" in ''|bp-win01|bp-win-smoke|bp-win-nightly) ;; *) echo "release-dispatch: RELEASE_WIN_SMOKE_RUNNER=$win_smoke is not a runner this script knows" >&2; exit 1;; esac
case "$lin_smoke" in ''|bp-linux-release) ;; *) echo "release-dispatch: RELEASE_LINUX_SMOKE_RUNNER=$lin_smoke is not a runner this script knows" >&2; exit 1;; esac
[ "$win" != bp-win-nightly ] || echo "release-dispatch: bp-win-nightly is started by hand (this script starts no bp-win); make sure it is up" >&2
[ "$win_smoke" != bp-win-nightly ] || echo "release-dispatch: bp-win-nightly is started by hand (this script starts no bp-win); make sure it is up" >&2

# Resolve Linux runner host when no Boat box is named: ~/.config/bp-ci/linux-host (defaulting to local running container, else ssh backplane).
if { [ "$lin" = bp-linux-release ] || [ "$lin_smoke" = bp-linux-release ]; } && [ -z "$box" ] && [ -z "$lin_host" ] && [ "$mode" != _resolve ]; then
  if [ -n "$(docker ps -q -f name=bp-linux-release-runner 2>/dev/null)" ]; then
    lin_host=local
  elif ssh -o BatchMode=yes backplane "docker ps -aq -f name=bp-linux-release-runner" 2>/dev/null | grep -q .; then
    lin_host=backplane
  else
    echo "release-dispatch: RELEASE_LINUX_RUNNER is set, but bp-linux-release-runner is not running locally, not found on backplane, and no Boat box is named" >&2; exit 1
  fi
fi
[ "$mode" != _resolve ] || { echo "win=$win mac=$mac lin=$lin and=$and mac_smoke=$mac_smoke win_smoke=$win_smoke lin_smoke=$lin_smoke"; exit 0; }

# the job "$2" (e.g. "build windows-x64", "smoke darwin-arm64", "build android"; bare target means "build <target>") of run $1
job_status() {
  local name=$2
  case "$name" in "build "*|"smoke "*) ;; *) name="build $name";; esac
  gh run view "$1" -R "$repo" --json jobs -q ".jobs[] | select(.name == \"$name\" or (.name | endswith(\" / $name\"))) | .status" 2>/dev/null | head -1 | grep . || echo none
}
# wait for one or more jobs of run $1 to complete (or the run to complete without them)
wait_jobs() {
  local run=$1; shift
  local j s pending
  while :; do
    pending=0
    for j in "$@"; do
      s=$(job_status "$run" "$j")
      [ "$s" = completed ] && continue
      [ "$s" = none ] && [ "$(gh run view "$run" -R "$repo" --json status -q .status)" = completed ] && continue
      pending=1
    done
    [ "$pending" = 0 ] && return 0
    sleep 30
  done
}

# internal: wait for one or more jobs (run under a machine's lock above)
if [ "$mode" = _wait ]; then wait_jobs "$@"; exit 0; fi

run=
if [ "$mode" = dispatch ]; then
  ref=main; args=()
  while [ $# -gt 0 ]; do case "$1" in --ref) ref=$2; shift 2;; -f) args+=(-f "$2"); shift 2;; *) echo "unknown $1" >&2; exit 2;; esac; done
  before=$(gh run list -R "$repo" -w release.yml -e workflow_dispatch -L 1 --json databaseId -q '.[0].databaseId' || true)
  gh workflow run release.yml -R "$repo" --ref "$ref" "${args[@]}"
  for _ in $(seq 30); do
    run=$(gh run list -R "$repo" -w release.yml -e workflow_dispatch -L 1 --json databaseId -q '.[0].databaseId' || true)
    [ -n "$run" ] && [ "$run" != "$before" ] && break; sleep 4
  done
  [ -n "$run" ] && [ "$run" != "$before" ] || { echo "release-dispatch: the dispatched run did not appear" >&2; exit 1; }
elif [ "$mode" = watch ]; then run=${1:?watch RUN_ID}
else echo "usage: release-dispatch.sh dispatch|watch" >&2; exit 2; fi
echo "release-dispatch: run $run (https://github.com/$repo/actions/runs/$run); windows: ${win:-github}, mac: ${mac:-github}, linux: ${lin:-github}, android: ${and:-github}"

pids=()

# Windows: local backplane-win01 (bp-win01 / bp-win-release / bp-win-smoke)
win01_jobs=()
case "$win" in bp-win01|bp-win-release) win01_jobs+=("build windows-x64");; esac
case "$win_smoke" in bp-win01|bp-win-smoke) win01_jobs+=("smoke windows-x64");; esac
if [ ${#win01_jobs[@]} -gt 0 ]; then
  "$here/bp-lock.sh" win01-release -- bash -c '
    self=$1; run=$2; shift 2
    ssh -o BatchMode=yes backplane-win01 "powershell -NoProfile -Command \"Start-Service actions.runner.BackplaneWorks-Backplane.bp-win01\"" && echo "release-dispatch: backplane-win01 runner up"
    "$self" _wait "$run" "$@"; r=$?
    ssh -o BatchMode=yes backplane-win01 "powershell -NoProfile -Command \"Stop-Service actions.runner.BackplaneWorks-Backplane.bp-win01 -Force\"" >/dev/null 2>&1 || true
    echo "release-dispatch: backplane-win01 runner stopped"; exit $r' _ "$0" "$run" "${win01_jobs[@]}" &
  pids+=($!)
fi

# Windows Azure fallback: bp-winbuild-release
if [ "$win" = bp-winbuild-release ]; then
  "$here/bp-lock.sh" winbuild-vm -- bash -c '"$1/winbuild-up.sh" >/dev/null && echo "release-dispatch: bp-winbuild up" && "$2" _wait "$3" "build windows-x64"' _ "$here" "$0" "$run" &
  pids+=($!)
fi

# macOS primary: backplane-mac01 (bp-mac01 or bp-mac)
mac01_jobs=()
case "$mac" in bp-mac01|bp-mac) mac01_jobs+=("build darwin-arm64");; esac
case "$mac_smoke" in bp-mac01) mac01_jobs+=("smoke darwin-arm64");; esac
if [ ${#mac01_jobs[@]} -gt 0 ]; then
  "$here/bp-lock.sh" mac01-release -- bash -c '
    self=$1; run=$2; shift 2
    ssh -o BatchMode=yes backplane-mac01 "cd ~/bp-runner && df -h ~ | tail -1 && perl -MPOSIX -e \"setsid(); exec @ARGV\" ./run.sh >> runner.log 2>&1 < /dev/null & echo \$! > runner.pid" && echo "release-dispatch: backplane-mac01 runner up"
    "$self" _wait "$run" "$@"; r=$?
    ssh -o BatchMode=yes backplane-mac01 "cd ~/bp-runner && p=\$(cat runner.pid 2>/dev/null) && [ -n \"\$p\" ] && kill -TERM -- -\$p; rm -f runner.pid"; echo "release-dispatch: backplane-mac01 runner stopped"; exit $r' _ "$0" "$run" "${mac01_jobs[@]}" &
  pids+=($!)
fi

# macOS secondary / smoke: hs-mac-mini (hs-mac-mini, bp-mac-smoke, or bp-mac smoke)
mini_jobs=()
case "$mac" in hs-mac-mini) mini_jobs+=("build darwin-arm64");; esac
case "$mac_smoke" in bp-mac-smoke|hs-mac-mini|bp-mac) mini_jobs+=("smoke darwin-arm64");; esac
if [ ${#mini_jobs[@]} -gt 0 ]; then
  "$here/bp-lock.sh" mac-heavy -- bash -c '
    self=$1; run=$2; shift 2
    ssh -o BatchMode=yes hs-mac-mini "cd ~/bp-runner && df -h ~ | tail -1 && perl -MPOSIX -e \"setsid(); exec @ARGV\" ./run.sh >> runner.log 2>&1 < /dev/null & echo \$! > runner.pid" && echo "release-dispatch: hs-mac-mini runner up"
    "$self" _wait "$run" "$@"; r=$?
    ssh -o BatchMode=yes hs-mac-mini "cd ~/bp-runner && p=\$(cat runner.pid 2>/dev/null) && [ -n \"\$p\" ] && kill -TERM -- -\$p; rm -f runner.pid"; echo "release-dispatch: hs-mac-mini runner stopped"; exit $r' _ "$0" "$run" "${mini_jobs[@]}" &
  pids+=($!)
fi

# Linux x64: ubuntu:22.04 container on h@backplane (or Boat box fallback in ~/.config/bp-ci/linux-box)
lin_jobs=()
[ "$lin" = bp-linux-release ] && lin_jobs+=("build linux-x64")
[ "$lin_smoke" = bp-linux-release ] && lin_jobs+=("smoke linux-x64")
if [ ${#lin_jobs[@]} -gt 0 ]; then
  if [ -n "$box" ]; then
    "$here/bp-lock.sh" linux-release -- bash -c '
      box=$1; self=$2; run=$3; shift 3
      boat --no-update resume "$box" >/dev/null 2>&1 || true
      for _ in $(seq 60); do boat --no-update ssh "$box" -- "docker start bp-linux-release-runner >/dev/null 2>&1; docker ps -q -f name=bp-linux-release-runner" 2>/dev/null | grep -q . && break; sleep 10; done
      echo "release-dispatch: linux runner box $box up"
      "$self" _wait "$run" "$@"; r=$?
      boat --no-update stop "$box" >/dev/null 2>&1 && echo "release-dispatch: linux runner box $box stopped"; exit $r' _ "$box" "$0" "$run" "${lin_jobs[@]}" &
    pids+=($!)
  elif [ -n "$lin_host" ] && [ "$lin_host" != local ]; then
    "$here/bp-lock.sh" linux-release -- bash -c '
      host=$1; self=$2; run=$3; shift 3
      ssh -o BatchMode=yes "$host" "docker start bp-linux-release-runner >/dev/null && docker ps -q -f name=bp-linux-release-runner" >/dev/null && echo "release-dispatch: linux runner on $host up"
      "$self" _wait "$run" "$@"; r=$?
      ssh -o BatchMode=yes "$host" "docker stop bp-linux-release-runner >/dev/null 2>&1 || true"; echo "release-dispatch: linux runner on $host stopped"; exit $r' _ "$lin_host" "$0" "$run" "${lin_jobs[@]}" &
    pids+=($!)
  fi
fi

# Android: native runner on h@backplane (~/bp-android-runner)
if [ "$and" = bp-android-release ]; then
  and_host=${lin_host:-backplane}; [ "$and_host" != local ] || and_host=backplane
  "$here/bp-lock.sh" android-release -- bash -c '
    host=$1; self=$2; run=$3
    ssh -o BatchMode=yes "$host" "cd ~/bp-android-runner && setsid ./run.sh >> runner.log 2>&1 < /dev/null & echo \$! > runner.pid" && echo "release-dispatch: android runner on $host up"
    "$self" _wait "$run" "build android"; r=$?
    ssh -o BatchMode=yes "$host" "cd ~/bp-android-runner && p=\$(cat runner.pid 2>/dev/null) && [ -n \"\$p\" ] && kill -TERM -- -\$p; rm -f runner.pid"; echo "release-dispatch: android runner on $host stopped"; exit $r' _ "$and_host" "$0" "$run" &
  pids+=($!)
fi

rc=0; for p in "${pids[@]}"; do wait "$p" || rc=1; done
gh run watch "$run" -R "$repo" --exit-status >/dev/null || rc=1
gh run view "$run" -R "$repo" --json jobs -q '.jobs[] | select(.name | test("(^| / )(build|smoke) ")) | [.name, .conclusion, .startedAt, .completedAt] | @tsv' |
  while IFS=$'\t' read -r n c s e; do
    [ -n "$e" ] && [ "$e" != 0001-01-01T00:00:00Z ] || { echo "$n: $c (not finished)"; continue; }
    awk -v n="$n" -v c="$c" -v d=$(( $(date -d "$e" +%s) - $(date -d "$s" +%s) )) 'BEGIN { printf "%-22s %-9s %5.1f min\n", n, c, d / 60 }'
  done
exit $rc
