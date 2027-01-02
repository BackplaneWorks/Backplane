#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Exercise the desktop watcher with Azure and lock stand-ins; never contacts a VM.
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
. "$HERE/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/bp-winvm-proof-XXXX")
trap 'rm -rf "$T"' EXIT
# Source definitions, replacing external commands before running the unchanged main loop.
sed '/^for entry in /,$d' "$HERE/scripts/winvm/winvm-watch.sh" > "$T/functions"
sed -n '/^for entry in /,$p' "$HERE/scripts/winvm/winvm-watch.sh" > "$T/loop"
export WINVM_STATE=$T/state WINVM_RG=test-rg
. "$T/functions"
release_job() { [[ ${RELEASE:-1} == 0 ]] && echo 77; return "${RELEASE:-1}"; }
held() { [[ ${HELD:-} == "$1" ]]; }
az() {
  case "$*" in
    *get-instance-view*) echo "PowerState/${POWER:-running}" ;;
    "vm start "*) printf '%s\n' "$*" >> "$T/starts" ;;
    *"network nsg rule show"*) return 1 ;;
    "resource update "*) [[ $* == *"-n shutdown-computevm-bp-winbuild "* ]] && [[ ! -f $T/no-schedule ]] && grep -oE 'status=[A-Za-z]+' <<<"$*" | cut -d= -f2 >> "$T/schedule" ;;
    *run-command*)
      if [[ $* == *hold-until* ]]; then printf '%s\n' "$*" >> "$T/holds"; echo kept
      elif [[ $STATUS == unavailable ]]; then return 1
      else printf '%s' "$STATUS"; fi ;;
    *deallocate*) printf '%s\n' "$*" >> "$T/deallocations" ;;
    *) echo "unexpected Azure call $*" >&2; return 1 ;;
  esac
}
# timeout is only a wrapper around our Azure stand-in.
timeout() { shift; "$@"; }
run_case() {
  local scenario=$1 expected=$2
  rm -f "$T/deallocations" "$T/holds"
  mkdir -p "$WINVM_STATE"
  date -d '5 hours ago' +%s > "$WINVM_STATE/bp-win.free-since"
  date -d '5 hours ago' +%s > "$WINVM_STATE/bp-winbuild.free-since"
  . "$T/loop" > "$T/output"
  if [[ $expected == keep ]]; then
    if [[ -f $T/deallocations ]] && grep -q -- '-n bp-win ' "$T/deallocations"; then cat "$T/output"; echo "FAIL $scenario"; exit 1; fi
  else
    grep -q -- '-n bp-win ' "$T/deallocations" || { cat "$T/output"; echo "FAIL $scenario"; exit 1; }
  fi
  echo "PASS $scenario"
}
now=$(date -u +%FT%TZ)
old=$(date -u -d '5 hours ago' +%FT%TZ)
STATUS="{\"at\":\"$now\",\"busy\":true,\"why\":\"process python\",\"lastBusy\":\"$now\"}"
run_case 'active Python after five hours' keep
STATUS="{\"at\":\"$now\",\"busy\":false,\"lastBusy\":\"$now\"}"
run_case 'recent activity' keep
STATUS="{\"at\":\"$now\",\"busy\":true,\"why\":\"hold until tomorrow\"}"
run_case 'hold without lastBusy' keep
STATUS="{\"at\":\"$now\",\"busy\":false,\"dryRun\":true,\"lastBusy\":\"$old\"}"
run_case 'dry run blocks desktop shutdown too' keep
STATUS="{\"at\":\"$old\",\"busy\":false,\"lastBusy\":\"$old\"}"
run_case 'stale watchdog' keep
STATUS=broken
run_case 'invalid watchdog' keep
STATUS=unavailable
run_case 'unavailable watchdog' keep
STATUS="{\"at\":\"$now\",\"busy\":false,\"lastBusy\":\"$old\"}"
run_case 'fresh confirmed idle can deallocate' stop
HELD=bp-win-ui
run_case 'UI lock keeps VM up and extends hold' keep
[[ -s $T/holds ]] || { echo 'FAIL no hold refresh'; exit 1; }
HELD=bp-win-gate
run_case 'Windows gate lock keeps VM up and extends hold' keep
[[ -s $T/holds ]] || { echo 'FAIL no hold refresh for the gate'; exit 1; }
HELD=
dry=1
run_case 'desktop dry run never deallocates' keep
[[ ! -f $T/deallocations ]] || { echo 'FAIL dry-run mutation'; exit 1; }
dry=
winbuild_case() { # NAME RELEASE POWER EXPECTED: what the watcher does with bp-winbuild, its locks free for five hours
  rm -f "$T/deallocations" "$T/starts"; mkdir -p "$WINVM_STATE"; date -d "${5:-5 hours ago}" +%s > "$WINVM_STATE/bp-winbuild.free-since"
  RELEASE=$2 POWER=$3; . "$T/loop" > "$T/output"; RELEASE=1 POWER=running
  local did=nothing
  [[ ! -f $T/starts ]] || did=start
  if [[ -f $T/deallocations ]] && grep -q -- '-n bp-winbuild ' "$T/deallocations"; then did=stop; fi
  [[ $did == "$4" ]] || { cat "$T/output"; echo "FAIL $1: $did, expected $4"; exit 1; }
  echo "PASS $1"
}
winbuild_case 'a release job keeps the build VM up' 0 running nothing
winbuild_case 'no release job: the free build VM stops' 1 running stop
winbuild_case 'a waiting release job starts the build VM' 0 deallocated start
winbuild_case 'nothing waits: the build VM stays off' 1 deallocated nothing
winbuild_case 'GitHub unknown: an hour free is left running' 2 running nothing '1 hour ago'
winbuild_case 'GitHub unknown: not for ever' 2 running stop
# Azure's daily shutdown is off while a release needs the build VM, also with its lock held, and on again after; asked of Azure only when it changes
shut_case() { # NAME RELEASE HELD EXPECTED: the changes made so far, in order
  RELEASE=$2 HELD=$3; . "$T/loop" > "$T/output"; RELEASE=1 HELD=
  local did; did=$(paste -sd' ' "$T/schedule" 2>/dev/null || true)
  [[ $did == "$4" ]] || { cat "$T/output"; echo "FAIL $1: '$did', expected '$4'"; exit 1; }
  echo "PASS $1"
}
rm -f "$T/schedule" "$WINVM_STATE"/*.no-daily-shutdown
shut_case 'no release: the daily shutdown is left alone' 1 '' ''
touch "$T/no-schedule"; shut_case 'Azure refuses: nothing is recorded' 0 '' ''; rm "$T/no-schedule"
shut_case 'a release turns it off, its lock held or not' 0 winbuild-vm 'Disabled'
shut_case 'still the same release: once is enough' 0 '' 'Disabled'
shut_case 'GitHub unknown: unchanged' 2 '' 'Disabled'
touch "$T/no-schedule"; shut_case 'Azure refuses to turn it on' 1 '' 'Disabled'; rm "$T/no-schedule"
shut_case 'the next pass turns it on again' 1 '' 'Disabled Enabled'
shut_case 'and leaves it' 1 winbuild-vm 'Disabled Enabled'
echo 'PASS desktop watcher proofs (Azure and locks simulated)'
