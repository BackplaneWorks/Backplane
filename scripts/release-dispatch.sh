#!/usr/bin/env bash
# Bring up the self-hosted release runners a release.yml run will ask for, hold each machine's lock while its jobs run, and stop them after
# (docs/release-runners.md). GitHub cannot start on-demand local runners or deallocated VMs, so this runs from an operator workstation:
#
#   scripts/release-dispatch.sh dispatch [--ref main] [-f tag=v0.0.0-dryrun.N ...]   start release.yml by hand (a dry run) and see it through
#   scripts/release-dispatch.sh watch RUN_ID                                          the same for a run already started (a tag push, a nightly)
#
# Private hostnames, SSH aliases, Windows service names, runner directories, and label-to-host mappings live out-of-repo in:
#   ~/.config/bp-ci/runners.env   (override path with BP_CI_RUNNERS_CONF; env vars override file entries)
# Supported config keys:
#   BP_WIN_RUNNER_HOST, BP_WIN_RUNNER_SERVICE, BP_WIN_RUNNER_LOCK, BP_WIN_RUNNER_BUILD_LABELS, BP_WIN_RUNNER_SMOKE_LABELS
#   BP_WINBUILD_LABEL, BP_WINBUILD_LOCK, BP_WIN_MANUAL_LABELS
#   BP_MAC_PRIMARY_HOST, BP_MAC_PRIMARY_DIR, BP_MAC_PRIMARY_LOCK, BP_MAC_PRIMARY_BUILD_LABELS, BP_MAC_PRIMARY_SMOKE_LABELS
#   BP_MAC_SECONDARY_HOST, BP_MAC_SECONDARY_DIR, BP_MAC_SECONDARY_LOCK, BP_MAC_SECONDARY_BUILD_LABELS, BP_MAC_SECONDARY_SMOKE_LABELS
#   BP_LINUX_RUNNER_BOX, BP_LINUX_RUNNER_HOST, BP_LINUX_RUNNER_CONTAINER, BP_LINUX_RUNNER_LOCK, BP_LINUX_RUNNER_LABELS
#   BP_ANDROID_RUNNER_HOST, BP_ANDROID_RUNNER_DIR, BP_ANDROID_RUNNER_LOCK, BP_ANDROID_RUNNER_LABELS
# Only release.yml can publish. Propagate its final result, including a failed
# telemetry check after the build runners have already stopped.
set -euo pipefail
repo=BackplaneWorks/Backplane; here=$(cd "$(dirname "$0")" && pwd)
. "$here/lib-boat-ssh.sh"   # boat ssh works under a hardened ~/.ssh/config
. "$here/lib-fleet.sh"      # reads out-of-repo ~/.config/bp-ci/runners.env
mode=${1:?usage: release-dispatch.sh dispatch [--ref REF] [-f k=v ...] | watch RUN_ID}; shift
# gh 2.46 has no `gh variable get`: read the list once (a failure to read is fatal, never "unset": an empty answer started no machine on rc.2's first run)
vars=$(gh variable list -R "$repo" --json name,value 2>&1) || { echo "release-dispatch: cannot read the repo variables: $vars" >&2; exit 1; }
var() { printf '%s' "$vars" | python3 -c 'import json,sys; print(next((v["value"] for v in json.load(sys.stdin) if v["name"] == sys.argv[1]), ""), end="")' "$1"; }
cfg() {
  local key=$1 fallback=${2:-}
  if [ -n "${!key+x}" ]; then printf '%s' "${!key}"
  else
    local v; v=$(bp_fleet_get "$key")
    printf '%s' "${v:-$fallback}"
  fi
}
has_word() { [ -n "$2" ] && case " $1 " in *" $2 "*) return 0;; esac; return 1; }

# Repo variables, or the same names in the environment (e.g. a branch test run)
win=${RELEASE_WIN_RUNNER-$(var RELEASE_WIN_RUNNER)}
mac=${RELEASE_MAC_RUNNER-$(var RELEASE_MAC_RUNNER)}
lin=${RELEASE_LINUX_RUNNER-$(var RELEASE_LINUX_RUNNER)}
and=${RELEASE_ANDROID_RUNNER-$(var RELEASE_ANDROID_RUNNER)}
mac_smoke=${RELEASE_MAC_SMOKE_RUNNER-$(var RELEASE_MAC_SMOKE_RUNNER)}
win_smoke=${RELEASE_WIN_SMOKE_RUNNER-$(var RELEASE_WIN_SMOKE_RUNNER)}
lin_smoke=${RELEASE_LINUX_SMOKE_RUNNER-$(var RELEASE_LINUX_SMOKE_RUNNER)}

# Out-of-repo runner dispatch configuration (~/.config/bp-ci/runners.env, with env var overrides)
win_host=$(cfg BP_WIN_RUNNER_HOST)
win_service=$(cfg BP_WIN_RUNNER_SERVICE)
win_lock=$(cfg BP_WIN_RUNNER_LOCK win-release)
win_build_labels=$(cfg BP_WIN_RUNNER_BUILD_LABELS "bp-win-release")
win_smoke_labels=$(cfg BP_WIN_RUNNER_SMOKE_LABELS "bp-win-smoke")
winbuild_label=$(cfg BP_WINBUILD_LABEL "bp-winbuild-release")
winbuild_lock=$(cfg BP_WINBUILD_LOCK "winbuild-vm")
win_manual_labels=$(cfg BP_WIN_MANUAL_LABELS "bp-win-nightly")

mac1_host=$(cfg BP_MAC_PRIMARY_HOST)
mac1_dir=$(cfg BP_MAC_PRIMARY_DIR)
mac1_lock=$(cfg BP_MAC_PRIMARY_LOCK mac-release)
mac1_build_labels=$(cfg BP_MAC_PRIMARY_BUILD_LABELS "bp-mac")
mac1_smoke_labels=$(cfg BP_MAC_PRIMARY_SMOKE_LABELS "")

mac2_host=$(cfg BP_MAC_SECONDARY_HOST)
mac2_dir=$(cfg BP_MAC_SECONDARY_DIR)
mac2_lock=$(cfg BP_MAC_SECONDARY_LOCK mac-heavy)
mac2_build_labels=$(cfg BP_MAC_SECONDARY_BUILD_LABELS "")
mac2_smoke_labels=$(cfg BP_MAC_SECONDARY_SMOKE_LABELS "bp-mac-smoke bp-mac")

box=$(cfg BP_LINUX_RUNNER_BOX "$(cat "$HOME/.config/bp-ci/linux-box" 2>/dev/null || true)")
lin_host=$(cfg BP_LINUX_RUNNER_HOST "$(cat "$HOME/.config/bp-ci/linux-host" 2>/dev/null || true)")
lin_container=$(cfg BP_LINUX_RUNNER_CONTAINER "bp-linux-release-runner")
lin_lock=$(cfg BP_LINUX_RUNNER_LOCK "linux-release")
lin_labels=$(cfg BP_LINUX_RUNNER_LABELS "bp-linux-release")

and_host=$(cfg BP_ANDROID_RUNNER_HOST)
and_dir=$(cfg BP_ANDROID_RUNNER_DIR)
and_lock=$(cfg BP_ANDROID_RUNNER_LOCK "android-release")
and_labels=$(cfg BP_ANDROID_RUNNER_LABELS "bp-android-release")

# Validate each active RELEASE_* label against configured runner slots
if [ -n "$win" ]; then
  if has_word "$win_build_labels" "$win"; then
    [ -n "$win_host" ] && [ -n "$win_service" ] || { echo "release-dispatch: RELEASE_WIN_RUNNER=$win requires BP_WIN_RUNNER_HOST and BP_WIN_RUNNER_SERVICE in ~/.config/bp-ci/runners.env" >&2; exit 1; }
  elif [ "$win" = "$winbuild_label" ] || has_word "$win_manual_labels" "$win"; then :
  else echo "release-dispatch: RELEASE_WIN_RUNNER=$win is not a configured runner (check ~/.config/bp-ci/runners.env)" >&2; exit 1; fi
fi
if [ -n "$win_smoke" ]; then
  if has_word "$win_smoke_labels" "$win_smoke"; then
    [ -n "$win_host" ] && [ -n "$win_service" ] || { echo "release-dispatch: RELEASE_WIN_SMOKE_RUNNER=$win_smoke requires BP_WIN_RUNNER_HOST and BP_WIN_RUNNER_SERVICE in ~/.config/bp-ci/runners.env" >&2; exit 1; }
  elif has_word "$win_manual_labels" "$win_smoke"; then :
  else echo "release-dispatch: RELEASE_WIN_SMOKE_RUNNER=$win_smoke is not a configured runner (check ~/.config/bp-ci/runners.env)" >&2; exit 1; fi
fi
if [ -n "$mac" ]; then
  if has_word "$mac1_build_labels" "$mac"; then
    [ -n "$mac1_host" ] && [ -n "$mac1_dir" ] || { echo "release-dispatch: RELEASE_MAC_RUNNER=$mac requires BP_MAC_PRIMARY_HOST and BP_MAC_PRIMARY_DIR in ~/.config/bp-ci/runners.env" >&2; exit 1; }
  elif has_word "$mac2_build_labels" "$mac"; then
    [ -n "$mac2_host" ] && [ -n "$mac2_dir" ] || { echo "release-dispatch: RELEASE_MAC_RUNNER=$mac requires BP_MAC_SECONDARY_HOST and BP_MAC_SECONDARY_DIR in ~/.config/bp-ci/runners.env" >&2; exit 1; }
  else echo "release-dispatch: RELEASE_MAC_RUNNER=$mac is not a configured runner (check ~/.config/bp-ci/runners.env)" >&2; exit 1; fi
fi
if [ -n "$mac_smoke" ]; then
  if has_word "$mac1_smoke_labels" "$mac_smoke"; then
    [ -n "$mac1_host" ] && [ -n "$mac1_dir" ] || { echo "release-dispatch: RELEASE_MAC_SMOKE_RUNNER=$mac_smoke requires BP_MAC_PRIMARY_HOST and BP_MAC_PRIMARY_DIR in ~/.config/bp-ci/runners.env" >&2; exit 1; }
  elif has_word "$mac2_smoke_labels" "$mac_smoke"; then
    [ -n "$mac2_host" ] && [ -n "$mac2_dir" ] || { echo "release-dispatch: RELEASE_MAC_SMOKE_RUNNER=$mac_smoke requires BP_MAC_SECONDARY_HOST and BP_MAC_SECONDARY_DIR in ~/.config/bp-ci/runners.env" >&2; exit 1; }
  else echo "release-dispatch: RELEASE_MAC_SMOKE_RUNNER=$mac_smoke is not a configured runner (check ~/.config/bp-ci/runners.env)" >&2; exit 1; fi
fi
if [ -n "$lin" ] && ! has_word "$lin_labels" "$lin"; then
  echo "release-dispatch: RELEASE_LINUX_RUNNER=$lin is not a configured runner (check ~/.config/bp-ci/runners.env)" >&2; exit 1
fi
if [ -n "$lin_smoke" ] && ! has_word "$lin_labels" "$lin_smoke"; then
  echo "release-dispatch: RELEASE_LINUX_SMOKE_RUNNER=$lin_smoke is not a configured runner (check ~/.config/bp-ci/runners.env)" >&2; exit 1
fi
if [ -n "$and" ]; then
  has_word "$and_labels" "$and" || { echo "release-dispatch: RELEASE_ANDROID_RUNNER=$and is not a configured runner (check ~/.config/bp-ci/runners.env)" >&2; exit 1; }
  [ -n "$and_host" ] || and_host=$([ "$lin_host" != local ] && printf '%s' "$lin_host" || true)
  [ -n "$and_host" ] && [ -n "$and_dir" ] || { echo "release-dispatch: RELEASE_ANDROID_RUNNER=$and requires BP_ANDROID_RUNNER_HOST and BP_ANDROID_RUNNER_DIR in ~/.config/bp-ci/runners.env" >&2; exit 1; }
fi

! has_word "$win_manual_labels" "$win" || echo "release-dispatch: $win is started by hand; make sure it is up" >&2
! has_word "$win_manual_labels" "$win_smoke" || echo "release-dispatch: $win_smoke is started by hand; make sure it is up" >&2

# Resolve Linux runner host when no Boat box is named: local running container if BP_LINUX_RUNNER_HOST is unset.
if { has_word "$lin_labels" "$lin" || has_word "$lin_labels" "$lin_smoke"; } && [ -z "$box" ] && [ -z "$lin_host" ] && [ "$mode" != _resolve ]; then
  if [ -n "$(docker ps -q -f "name=$lin_container" 2>/dev/null)" ]; then
    lin_host=local
  else
    echo "release-dispatch: RELEASE_LINUX_RUNNER is set, but $lin_container is not running locally and neither BP_LINUX_RUNNER_HOST nor BP_LINUX_RUNNER_BOX is configured in ~/.config/bp-ci/runners.env" >&2; exit 1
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

# Windows: local Windows service over SSH
win_jobs=()
has_word "$win_build_labels" "$win" && win_jobs+=("build windows-x64")
has_word "$win_smoke_labels" "$win_smoke" && win_jobs+=("smoke windows-x64")
if [ ${#win_jobs[@]} -gt 0 ]; then
  "$here/bp-lock.sh" "$win_lock" -- bash -c '
    host=$1; svc=$2; self=$3; run=$4; shift 4
    ssh -o BatchMode=yes "$host" "powershell -NoProfile -Command \"Start-Service $svc\"" && echo "release-dispatch: windows runner ($host) up"
    "$self" _wait "$run" "$@"; r=$?
    ssh -o BatchMode=yes "$host" "powershell -NoProfile -Command \"Stop-Service $svc -Force\"" >/dev/null 2>&1 || true
    echo "release-dispatch: windows runner ($host) stopped"; exit $r' _ "$win_host" "$win_service" "$0" "$run" "${win_jobs[@]}" &
  pids+=($!)
fi

# Windows cloud VM fallback
if [ -n "$winbuild_label" ] && [ "$win" = "$winbuild_label" ]; then
  "$here/bp-lock.sh" "$winbuild_lock" -- bash -c '"$1/winbuild-up.sh" >/dev/null && echo "release-dispatch: windows build VM up" && "$2" _wait "$3" "build windows-x64"' _ "$here" "$0" "$run" &
  pids+=($!)
fi

# macOS primary runner
mac1_jobs=()
has_word "$mac1_build_labels" "$mac" && mac1_jobs+=("build darwin-arm64")
has_word "$mac1_smoke_labels" "$mac_smoke" && mac1_jobs+=("smoke darwin-arm64")
if [ ${#mac1_jobs[@]} -gt 0 ]; then
  "$here/bp-lock.sh" "$mac1_lock" -- bash -c '
    host=$1; dir=$2; self=$3; run=$4; shift 4
    ssh -o BatchMode=yes "$host" "cd ~/$dir && df -h ~ | tail -1 && perl -MPOSIX -e \"setsid(); exec @ARGV\" ./run.sh >> runner.log 2>&1 < /dev/null & echo \$! > runner.pid" && echo "release-dispatch: macOS primary runner ($host) up"
    "$self" _wait "$run" "$@"; r=$?
    ssh -o BatchMode=yes "$host" "cd ~/$dir && p=\$(cat runner.pid 2>/dev/null) && [ -n \"\$p\" ] && kill -TERM -- -\$p; rm -f runner.pid"; echo "release-dispatch: macOS primary runner ($host) stopped"; exit $r' _ "$mac1_host" "$mac1_dir" "$0" "$run" "${mac1_jobs[@]}" &
  pids+=($!)
fi

# macOS secondary / smoke runner
mac2_jobs=()
has_word "$mac2_build_labels" "$mac" && ! has_word "$mac1_build_labels" "$mac" && mac2_jobs+=("build darwin-arm64")
has_word "$mac2_smoke_labels" "$mac_smoke" && ! has_word "$mac1_smoke_labels" "$mac_smoke" && mac2_jobs+=("smoke darwin-arm64")
if [ ${#mac2_jobs[@]} -gt 0 ]; then
  "$here/bp-lock.sh" "$mac2_lock" -- bash -c '
    host=$1; dir=$2; self=$3; run=$4; shift 4
    ssh -o BatchMode=yes "$host" "cd ~/$dir && df -h ~ | tail -1 && perl -MPOSIX -e \"setsid(); exec @ARGV\" ./run.sh >> runner.log 2>&1 < /dev/null & echo \$! > runner.pid" && echo "release-dispatch: macOS secondary runner ($host) up"
    "$self" _wait "$run" "$@"; r=$?
    ssh -o BatchMode=yes "$host" "cd ~/$dir && p=\$(cat runner.pid 2>/dev/null) && [ -n \"\$p\" ] && kill -TERM -- -\$p; rm -f runner.pid"; echo "release-dispatch: macOS secondary runner ($host) stopped"; exit $r' _ "$mac2_host" "$mac2_dir" "$0" "$run" "${mac2_jobs[@]}" &
  pids+=($!)
fi

# Linux x64: ubuntu:22.04 container over Boat box, SSH host, or local Docker
lin_jobs=()
has_word "$lin_labels" "$lin" && lin_jobs+=("build linux-x64")
has_word "$lin_labels" "$lin_smoke" && lin_jobs+=("smoke linux-x64")
if [ ${#lin_jobs[@]} -gt 0 ]; then
  if [ -n "$box" ]; then
    "$here/bp-lock.sh" "$lin_lock" -- bash -c '
      box=$1; ctr=$2; self=$3; run=$4; shift 4
      boat --no-update resume "$box" >/dev/null 2>&1 || true
      for _ in $(seq 60); do boat --no-update ssh "$box" -- "docker start $ctr >/dev/null 2>&1; docker ps -q -f name=$ctr" 2>/dev/null | grep -q . && break; sleep 10; done
      echo "release-dispatch: linux runner box $box up"
      "$self" _wait "$run" "$@"; r=$?
      boat --no-update stop "$box" >/dev/null 2>&1 && echo "release-dispatch: linux runner box $box stopped"; exit $r' _ "$box" "$lin_container" "$0" "$run" "${lin_jobs[@]}" &
    pids+=($!)
  elif [ -n "$lin_host" ] && [ "$lin_host" != local ]; then
    "$here/bp-lock.sh" "$lin_lock" -- bash -c '
      host=$1; ctr=$2; self=$3; run=$4; shift 4
      ssh -o BatchMode=yes "$host" "docker start $ctr >/dev/null && docker ps -q -f name=$ctr" >/dev/null && echo "release-dispatch: linux runner on $host up"
      "$self" _wait "$run" "$@"; r=$?
      ssh -o BatchMode=yes "$host" "docker stop $ctr >/dev/null 2>&1 || true"; echo "release-dispatch: linux runner on $host stopped"; exit $r' _ "$lin_host" "$lin_container" "$0" "$run" "${lin_jobs[@]}" &
    pids+=($!)
  fi
fi

# Android: native runner over SSH
if has_word "$and_labels" "$and"; then
  "$here/bp-lock.sh" "$and_lock" -- bash -c '
    host=$1; dir=$2; self=$3; run=$4
    ssh -o BatchMode=yes "$host" "cd ~/$dir && setsid ./run.sh >> runner.log 2>&1 < /dev/null & echo \$! > runner.pid" && echo "release-dispatch: android runner on $host up"
    "$self" _wait "$run" "build android"; r=$?
    ssh -o BatchMode=yes "$host" "cd ~/$dir && p=\$(cat runner.pid 2>/dev/null) && [ -n \"\$p\" ] && kill -TERM -- -\$p; rm -f runner.pid"; echo "release-dispatch: android runner on $host stopped"; exit $r' _ "$and_host" "$and_dir" "$0" "$run" &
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
