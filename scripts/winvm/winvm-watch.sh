#!/usr/bin/env bash
# The desktop's watcher over Backplane's Azure Windows VMs, run by cron every 10 minutes
# (scripts/winvm/winvm-cron-install.sh). A third layer under each VM's own idle watchdog
# (bp-idle-watchdog.ps1) and Azure's daily auto-shutdown:
#  - a VM that is stopped but not deallocated (it still bills for compute) is deallocated at once;
#  - a running VM whose locks have all been free for 30 minutes or more is deallocated;
#  - while bp-win's lock is held, its watchdog's hold is kept at least 60 minutes ahead (the VM can't see
#    the lock), never shortened;
#  - bp-win (the UI test box) is first asked (Azure Run Command) whether its watchdog saw an ssh or RDP
#    session, test process, copy, write or hold in the last 30 minutes, and is left running if so.
#  - a release whose Windows job waits for bp-winbuild starts it, and bp-winbuild stays up while one runs there (release-job.sh beside this script;
#    scripts/release-dispatch.sh starts it at once, this is for a tag nobody watches). Azure's daily shutdown of it, which ends a build at that minute, is off for as long.
# A lock is held when someone has a flock on /tmp/bp-<name>.lock: the hub's named locks (lock_acquire,
# work_run lock:) and scripts/bp-lock.sh both take it. Looking it up in /proc/locks never takes it.
#
#   scripts/winvm/winvm-watch.sh            # one pass (what cron runs)
#   scripts/winvm/winvm-watch.sh --dry-run  # say what it would do
set -uo pipefail
export PATH=/usr/local/bin:/usr/bin:/bin:$PATH
rg=${WINVM_RG:-$(awk -F= '$1=="WINVM_RG"{gsub(/^["\047]|["\047]$/,"",$2); print $2; exit}' "${BP_CI_RUNNERS_CONF:-$HOME/.config/bp-ci/runners.env}" 2>/dev/null || true)}
: "${rg:?set WINVM_RG or configure WINVM_RG in ~/.config/bp-ci/runners.env}"
free_limit_min=${WINVM_FREE_MINUTES:-30}
state=${WINVM_STATE:-$HOME/.cache/bp-winvm}
dry=; [ "${1:-}" = --dry-run ] && dry=1
mkdir -p "$state"
log() { printf '%s %s\n' "$(date -u +%FT%TZ)" "$*" | tee -a "$state/watch.log"; }
# VM, its locks, whether to ask its watchdog about sessions first
# (bp-win-gate: scripts/land.sh's Windows gate, scripts/land-windows.sh, which runs on bp-win or else bp-winbuild)
vms=(
  "bp-winbuild|winbuild-vm bp-win-gate|no"
  "bp-win|bp-win-ui winbuild bp-win-gate|yes"
)

release_job() { "$(dirname "$(readlink -f "$0")")/${WINVM_RELEASE_JOB:-release-job.sh}" 2>/dev/null; }   # 0: one waits or runs; 1: none; 2: unknown
held() { # held NAME: a flock on /tmp/bp-NAME.lock, from /proc/locks
  local f=/tmp/bp-$1.lock dev maj min ino
  [ -e "$f" ] || return 1
  dev=$((16#$(stat -c %D "$f"))); ino=$(stat -c %i "$f")
  maj=$(( (dev >> 8) & 0xfff )); min=$(( (dev & 0xff) | ((dev >> 12) & 0xfff00) ))
  grep -q " $(printf '%02x:%02x:%d' "$maj" "$min" "$ino") " /proc/locks
}
deallocate() { # deallocate VM WHY
  log "$1: deallocating ($2)"
  [ -n "$dry" ] && { log "$1: dry run, not deallocated"; return; }
  if az vm deallocate -g "$rg" -n "$1" --no-wait -o none 2>>"$state/watch.log"; then
    log "$1: deallocate requested"; rm -f "$state/$1.free-since"
  else log "$1: deallocate FAILED"; fi
}
daily_shutdown() { # daily_shutdown VM Disabled|Enabled: Azure's auto-shutdown, off while a release needs the VM; the marker says it was us, so it goes on again
  local mark=$state/$1.no-daily-shutdown
  if [ "$2" = Disabled ]; then [ ! -f "$mark" ] || return 0; else [ -f "$mark" ] || return 0; fi
  [ -n "$dry" ] && { log "$1: dry run, daily shutdown not set to $2"; return; }
  touch "$mark"   # before the change: a pass cut off here is put right by the next one without a release
  if az resource update -g "$rg" --resource-type Microsoft.DevTestLab/schedules -n "shutdown-computevm-$1" --set "properties.status=$2" -o none 2>>"$state/watch.log"; then
    log "$1: daily shutdown $2"; [ "$2" = Disabled ] || rm -f "$mark"
  else log "$1: daily shutdown could not be set to $2"; [ "$2" = Enabled ] || rm -f "$mark"; fi
}
extend_hold() { # extend_hold VM: its watchdog hold to now + WINVM_LOCK_HOLD_MINUTES, never shorter than it is
  local until out
  until=$(date -u -d "+${WINVM_LOCK_HOLD_MINUTES:-60} minutes" +%FT%TZ)
  [ -n "$dry" ] && { log "$1: dry run, hold not extended to $until"; return; }
  # Run Command, never ssh (an ssh login is activity to the watchdog). Rewrites the file only when the new
  # time is later than the one there, so a lane's longer hold (winvm-hold.sh) is never shortened.
  out=$(timeout 240 az vm run-command invoke -g "$rg" -n "$1" --command-id RunPowerShellScript --scripts "
\$f = 'C:\\ProgramData\\bp-watchdog\\hold-until.txt'; \$new = [datetime]'$until'
\$old = \$null; if (Test-Path \$f) { try { \$old = [datetime](Get-Content \$f -Raw).Trim() } catch { } }
if (\$old -and \$old -ge \$new) { \"kept \$(\$old.ToUniversalTime().ToString('o'))\" }
else { Set-Content -LiteralPath \$f -Value '$until'; 'set $until' }" --query 'value[0].message' -o tsv 2>&1) || out="FAILED: $out"
  log "$1: hold for the lock: $(printf '%s' "$out" | tr -d '\r' | head -c 200)"
}
session_recent() { # session_recent VM: its watchdog saw a session or a job within the free limit
  # Asked through Azure Run Command, never ssh: an ssh login is activity to the watchdog
  local s
  s=$(timeout 240 az vm run-command invoke -g "$rg" -n "$1" --command-id RunPowerShellScript \
      --scripts 'Get-Content C:\ProgramData\bp-watchdog\status.json -Raw' --query 'value[0].message' -o tsv 2>/dev/null) || { echo "watchdog unavailable: left running"; return 0; }
  printf '%s' "$s" | FREE="$free_limit_min" python3 -I -c '
import json, os, sys
from datetime import datetime, timezone
try:
    s = json.loads(sys.stdin.read().lstrip("\ufeff"))
    now = datetime.now(timezone.utc)
    at = datetime.fromisoformat(s["at"])
    if not 0 <= (now - at).total_seconds() <= 600:
        print("watchdog stale: left running"); sys.exit(0)
    if s.get("dryRun"):
        print("watchdog dry run: left running"); sys.exit(0)
    if s["busy"]:
        print(s.get("why") or "busy"); sys.exit(0)
    busy = s.get("lastBusy")
    if busy and (now - datetime.fromisoformat(busy)).total_seconds() < int(os.environ["FREE"]) * 60:
        print(s.get("why") or "busy %s" % busy); sys.exit(0)
except (ValueError, KeyError, TypeError):
    print("watchdog invalid: left running"); sys.exit(0)
sys.exit(1)'
}

for entry in "${vms[@]}"; do
  IFS='|' read -r vm locks ask <<<"$entry"
  power=$(az vm get-instance-view -g "$rg" -n "$vm" \
    --query "instanceView.statuses[?starts_with(code,'PowerState/')].code|[0]" -o tsv 2>>"$state/watch.log")
  power=${power#PowerState/}
  if [ "$vm" = bp-winbuild ]; then   # asked once a pass
    rc=0; run=$(release_job) || rc=$?
    case $rc in 0) daily_shutdown "$vm" Disabled;; 1) daily_shutdown "$vm" Enabled;; esac
  fi
  case "$power" in
    deallocated|deallocating) rm -f "$state/$vm.free-since"
      if [ "$vm" = bp-winbuild ] && [ "$rc" = 0 ]; then
        log "$vm: release run $run waits for it: starting"
        [ -n "$dry" ] || az vm start -g "$rg" -n "$vm" --no-wait -o none 2>>"$state/watch.log" || log "$vm: start FAILED"
        continue
      fi
      # a deallocated VM keeps no port 22 open: the direct path's rules (winbuild-up.sh's winbuild-ssh, land-windows.sh's land-gate-ssh) a run
      # left (--keep-up, a caller without winbuild-down.sh, the VM's own watchdog) are closed here
      for r in winbuild-ssh land-gate-ssh; do
        az network nsg rule show -g "$rg" --nsg-name "$vm-gate-nsg" -n "$r" -o none 2>/dev/null || continue
        if [ -n "$dry" ]; then log "$vm: deallocated, NSG rule $r still open: dry run, not closed"
        elif az network nsg rule delete -g "$rg" --nsg-name "$vm-gate-nsg" -n "$r" -o none 2>>"$state/watch.log"; then log "$vm: deallocated, closed the NSG rule $r a run left"
        else log "$vm: deallocated, could not close the NSG rule $r"; fi
      done
      continue ;;
    stopped|stopping) deallocate "$vm" "powered off but not deallocated: it still bills"; continue ;;
    running|starting) ;;
    *) log "$vm: power state unknown ('$power')"; continue ;;
  esac
  holder=
  for l in $locks; do held "$l" && { holder=$l; break; }; done
  if [ -n "$holder" ]; then
    rm -f "$state/$vm.free-since"; log "$vm: $power, lock $holder held"
    # The VM can't see the desktop's locks: while one is held, keep its watchdog's hold at least
    # WINVM_LOCK_HOLD_MINUTES (60) ahead, so it outlasts the lock by 30 minutes or more (this runs every 10)
    [ "$ask" = yes ] && extend_hold "$vm"
    continue
  fi
  if [ "$vm" = bp-winbuild ] && [ "$rc" = 0 ]; then rm -f "$state/$vm.free-since"; log "$vm: $power, release run $run uses it"; continue; fi
  [ -f "$state/$vm.free-since" ] || date +%s > "$state/$vm.free-since"
  free_min=$(( ($(date +%s) - $(cat "$state/$vm.free-since")) / 60 ))
  if [ "$free_min" -lt "$free_limit_min" ]; then log "$vm: $power, locks ($locks) free for $free_min min"; continue; fi
  # GitHub did not answer: a release may be running there, so it gets longer, not forever
  if [ "$vm" = bp-winbuild ] && [ "$rc" = 2 ] && [ "$free_min" -lt $((free_limit_min * 3)) ]; then log "$vm: locks free for $free_min min, releases unknown; left running"; continue; fi
  if [ "$ask" = yes ] && why=$(session_recent "$vm"); then
    # Live activity and holds have no hard cap. Azure's 07:00 UTC shutdown remains bp-win's backstop.
    log "$vm: locks free for $free_min min, but its watchdog saw: $why; left running"; continue
  fi
  deallocate "$vm" "locks ($locks) free for $free_min min"
done
tail -n 2000 "$state/watch.log" > "$state/watch.log.tmp" && mv "$state/watch.log.tmp" "$state/watch.log"
