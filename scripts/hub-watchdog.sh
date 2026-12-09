#!/bin/bash
# The outside watchdog: the last layer, for when the hub, its guard or the watcher cannot help themselves (docs/HUB-RESILIENCE.md). Bub runs inside the hub, so nothing inside it can bring it back.
# It shares nothing with the hub or fresh-watch.sh: a systemd --user timer runs one `check` every 30 s, and all it keeps between checks is a small state folder.
#   scripts/hub-watchdog.sh check       one look; what the timer runs
#   scripts/hub-watchdog.sh status      what it last saw, and whether the timer is on
#   scripts/hub-watchdog.sh install     write the user units and turn the timer on
#   scripts/hub-watchdog.sh ensure      the same, only when the units are not this script's or the timer is not running (fresh-watch.sh, each start)
#   scripts/hub-watchdog.sh uninstall   turn it off and remove the units
# What a check does: /hello on the hub, and the watcher's process.
#   A hub still starting is left to its guard, for WATCHDOG_BOOT seconds. A person's `fresh.sh stop` is respected.
#   After WATCHDOG_TRIES failed checks: `fresh.sh stop`, `fresh.sh start`. If the hub still does not answer, `dev-cut.sh back` and the same again.
#   A dead watcher is started again. Each restart waits longer than the one before (WATCHDOG_BACKOFF, doubling, at most WATCHDOG_BACKOFF_MAX), so it can never become a restart loop.
#   The hub's disk and the temp folder: either nearly full (under 1 GiB, or under 5 % and 10 GiB: the guard's rule) is logged and put on the desktop once, and again when there is room.
#   A full /tmp (a RAM tmpfs shared by every agent) fails agents' writes with ENOSPC or EDQUOT just as a full disk does; restarting the hub does not free it.
#   A start that failed on the accounts ("could not start claude: Accounts are not available", a profile to reconnect): the hub retries those itself, so any in the log
#   is a guard failure. Each one is logged, put on the desktop once a batch, and the hub is asked to start those turns again (POST /dev/account-retry, the token on stdin).
#   Every action goes to $D/watchdog.log.
# Env: FRESH_DIR, FRESH_PORT, GPUI_DEV_DIR, FRESH_TAILNET_PORT, DISPLAY (as fresh.sh), WATCHDOG_TRIES (3), WATCHDOG_BOOT (900 s), WATCHDOG_WAIT (120 s for a restart to answer), WATCHDOG_BACKOFF (120 s),
#      WATCHDOG_BACKOFF_MAX (3600 s), WATCHDOG_CALM (600 s of health before the backoff resets), WATCHDOG_WATCHER (0: do not look after fresh-watch.sh),
#      WATCHDOG_STUCK (300 s: a check lock taken this long is logged), WATCHDOG_SYSTEMCTL (systemctl; tests stub it).
set -u
unset BACKPLANE_AGENT_OWNER   # the hub reaps what carries its mark: nothing started from here may
HERE=$(cd "$(dirname "$0")" && pwd)
D=${FRESH_DIR:-$HOME/.backplane-gpui-fresh}; PORT=${FRESH_PORT:-3797}; DEV=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}
TRIES=${WATCHDOG_TRIES:-3}; BOOT=${WATCHDOG_BOOT:-900}; WAIT=${WATCHDOG_WAIT:-120}; BACK=${WATCHDOG_BACKOFF:-120}; BACKMAX=${WATCHDOG_BACKOFF_MAX:-3600}; CALM=${WATCHDOG_CALM:-600}; WATCHER=${WATCHDOG_WATCHER:-1}
FRESH=${WATCHDOG_FRESH:-$HERE/fresh.sh}; CUT=${WATCHDOG_CUT:-$HERE/dev-cut.sh}; WATCH=${WATCHDOG_WATCH:-$HERE/fresh-watch.sh}
STUCK=${WATCHDOG_STUCK:-300}; SYSCTL=${WATCHDOG_SYSTEMCTL:-systemctl}; ST=$D/.watchdog; LOCK=$ST/run.lock; LOG=$D/watchdog.log; UNITS=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
log() { printf '%s %s\n' "$(date '+%F %T')" "$*" >> "$LOG"; }
get() { cat "$ST/$1" 2>/dev/null || echo "${2:-0}"; }
put() { printf '%s\n' "$2" > "$ST/$1"; }
now() { date +%s; }
hello() { curl -sf -m5 -o /dev/null "http://127.0.0.1:$PORT/hello"; }
# the hub's own word, when /hello has none: ok, degraded, starting, hung, down, or nothing at all
health_body() { curl -s -m5 "http://127.0.0.1:$PORT/healthz" 2>/dev/null; }
health() { health_body | python3 -I -c 'import json,sys
try: print(json.loads(sys.stdin.read()).get("status",""))
except ValueError: pass'; }
dump_hub_threads() {
  local pid="" f
  for f in "$D/home/hub.lock" "$D/hub.pid"; do
    [ -f "$f" ] || continue
    pid=$(awk '{for(i=1;i<=NF;i++) if($i~/^[0-9]+$/){print $i; exit}}' "$f" 2>/dev/null)
    [ -n "$pid" ] && [ -d "/proc/$pid/task" ] && break
    pid=""
  done
  [ -n "$pid" ] || return 0
  log "capturing thread dump for hung hub pid $pid"
  local t comm wchan
  for t in "/proc/$pid/task"/*; do
    [ -d "$t" ] || continue
    comm=$(tr -d '\n' < "$t/comm" 2>/dev/null || echo '?')
    wchan=$(tr -d '\n' < "$t/wchan" 2>/dev/null || echo '?')
    log "  tid=${t##*/} comm=$comm wchan=$wchan"
  done
}
# space: "PATH FREE TOTAL" in bytes
space() { df -B1 --output=target,avail,size "$1" 2>/dev/null | awk 'NR==2 {print $1, $2, $3}'; }
low() { [ "$1" -lt 1073741824 ] || { [ $(( $1 * 20 )) -lt "$2" ] && [ "$1" -lt 10737418240 ]; }; }   # the guard's rule (plan.rs low_space)
space_check() {
  local k p mnt free total
  for k in home temp; do
    if [ "$k" = home ]; then p=$D; else p=${TMPDIR:-/tmp}; fi
    read -r mnt free total <<< "$(space "$p")"; [ -n "${total:-}" ] || continue
    if low "$free" "$total"; then
      [ "$(get "low-$k")" = 1 ] && continue; put "low-$k" 1
      local m="$mnt is nearly full: $((free/1048576)) MB free of $((total/1073741824)) GB"; [ "$k" = temp ] && m="$m; agents' temporary files will fail to write (ENOSPC, EDQUOT)"
      log "$m"; command -v notify-send > /dev/null && notify-send -a Backplane "Backplane: $mnt nearly full" "$m" 2>/dev/null &
    elif [ "$(get "low-$k")" = 1 ]; then put "low-$k" 0; log "room again on $mnt: $((free/1073741824)) GB free"; fi
  done
}
# account_check: the spawn failures on the accounts written since the last look (the log's offset in $ST/acct-offset; the first look starts at the end, so history is not news)
ACCT_RE='"kind":"spawn","summary":"could not start [a-z]*: [^"]*(Accounts are not available|Reconnect and select this account|status check did not finish|select this account again)'
account_check() {
  local ev=$D/home/events.jsonl off size new n ths r
  [ -f "$ev" ] || return 0
  size=$(stat -c %s "$ev" 2>/dev/null || echo 0); off=$(get acct-offset -1)
  if [ "$off" = -1 ] || [ "$size" -lt "$off" ]; then put acct-offset "$size"; return 0; fi
  [ "$size" -gt "$off" ] || return 0
  new=$(tail -c +"$((off + 1))" "$ev" | head -c "$((size - off))" | grep -E "$ACCT_RE")
  put acct-offset "$size"
  [ -n "$new" ] || return 0
  n=$(printf '%s\n' "$new" | wc -l); ths=$(printf '%s\n' "$new" | grep -o '"thread":"[^"]*"' | cut -d'"' -f4 | sort -u | tr '\n' ' ')
  log "account guard: $n start(s) failed on the accounts: ${ths% }; asking the hub to start them again"
  command -v notify-send > /dev/null && notify-send -a Backplane "Backplane: a turn could not start on an account" "$n start(s): ${ths% }. Retrying." 2>/dev/null &
  r=$(printf 'Authorization: Bearer %s\n' "$(cat "$D/home/token" 2>/dev/null)" | curl -s -m10 -X POST -H @- "http://127.0.0.1:$PORT/dev/account-retry" 2>/dev/null) || r="no answer"
  log "account guard: the hub answered: $r"
}
# busy: this check found the lock taken. A check lasts at most the unit's TimeoutStartSec (600 s) and the timer never starts one while one runs, so a lock taken for
# WATCHDOG_STUCK seconds is a leak: say so, with who holds it, every WATCHDOG_STUCK seconds while it lasts. The watchdog can never be silent again.
busy() {
  local since t holders p
  since=$(get busy-since); [ "$since" != 0 ] || { put busy-since "$(now)"; return; }
  t=$(( $(now) - since )); [ "$t" -ge "$STUCK" ] || return 0
  [ $(( $(now) - $(get said-busy) )) -ge "$STUCK" ] || return 0
  put said-busy "$(now)"
  holders=; for p in $(fuser "$LOCK" 2>/dev/null); do holders="$holders $p($(cat "/proc/$p/comm" 2>/dev/null || echo '?'))"; done
  log "the check lock $LOCK has been taken for $t s: no check runs. Held by:${holders:- (fuser shows nobody)}"
  command -v notify-send > /dev/null && notify-send -a Backplane "Backplane: the hub watchdog is stuck" "Its lock has been taken for $((t/60)) min, so it is not looking after the hub. See $LOG" 2>/dev/null &
}
watcher_up() { pgrep -f "fresh-watch\.sh" > /dev/null; }
relaunching() { # the watcher is swapping builds right now: its own status says so, and it is fresh
  local f=$DEV/STATUS; [ -f "$f" ] && grep -q '"phase":"relaunching"' "$f" && [ $(( $(now) - $(stat -c %Y "$f") )) -lt "$WAIT" ]
}
restart_hub() {
  log "restarting: fresh.sh stop, fresh.sh start"
  FRESH_RESTART=1 "$FRESH" stop >> "$LOG" 2>&1
  if ! "$FRESH" start >> "$LOG" 2>&1; then
    log "fresh.sh start failed"
    if [ -n "${FRESH_TAILNET_PORT:-}" ] && ! hello; then
      log "retrying fresh.sh start without FRESH_TAILNET_PORT (degrading to local HTTP)"
      env -u FRESH_TAILNET_PORT "$FRESH" start >> "$LOG" 2>&1 || log "degraded fresh.sh start failed"
    fi
  fi
  local i=0; while [ "$i" -lt "$WAIT" ]; do if hello && [ "$(health)" != "hung" ]; then log "the hub answers again"; return 0; fi; sleep 1; i=$((i+1)); done
  log "the hub did not answer in $WAIT s"; return 1
}
start_watcher() {
  log "fresh-watch.sh is not running: starting it"
  if command -v systemd-run > /dev/null && [ -z "${WATCHDOG_NO_SCOPE:-}" ]; then
    setsid systemd-run --user --scope -q -- "$WATCH" >> "$D/watch.log" 2>&1 < /dev/null &
  else setsid "$WATCH" >> "$D/watch.log" 2>&1 < /dev/null & fi
}

check() {
  mkdir -p "$ST"
  # one check at a time: a restart can outlast the timer. `flock -o`: flock(1) itself holds the lock and closes its descriptor before it starts the check, so nothing a check
  # starts (fresh.sh, the hub, the window, fresh-watch.sh and every agent and build after them) can carry it. Without -o flock(1) hands its open descriptor to the command:
  # it was `exec 9> lock; flock -n 9` until Nov 9 and `flock -n -E 0 check.lock "$0" check` after, the same leak both times. Each restart's fresh.sh and everything it
  # started kept the lock, and every later check left without a word (silent 2026-11-08 21:20 to 11-09, and 2026-11-11 00:06 to 11-12, the hub down 02:16-10:57 meanwhile).
  # The old files `lock` and `check.lock` may still be held by those: a new name. A check that finds the lock taken says so once it has been taken for WATCHDOG_STUCK s (busy).
  if [ -z "${WATCHDOG_LOCKED:-}" ]; then
    WATCHDOG_LOCKED=1 flock -n -o -E 75 "$LOCK" "$0" check; local rc=$?
    if [ "$rc" = 75 ]; then busy; exit 0; fi
    rm -f "$ST/busy-since"; exit "$rc"
  fi
  unset WATCHDOG_LOCKED
  if [ -e "$D/.stopped" ]; then [ "$(get said-stopped)" = 1 ] || { log "the hub was stopped by hand: leaving it stopped"; put said-stopped 1; }; put fails 0; exit 0; fi
  put said-stopped 0
  space_check
  if [ "$WATCHER" = 1 ] && ! watcher_up; then
    if [ "$(now)" -ge "$(get watcher-after)" ]; then start_watcher; put watcher-after "$(( $(now) + BACK ))"; fi
  fi
  local h=""
  if hello; then
    h=$(health)
    if [ "$h" != "hung" ]; then
      [ "$(get fails)" = 0 ] || log "the hub answers again"
      # a healthy check says so on the first one and then hourly, so the log shows the watchdog is alive without a line every 30 s
      [ $(( $(now) - $(get said-ok) )) -lt 3600 ] || { log "healthy: /hello on $PORT answers ($h), fresh-watch.sh $(watcher_up && echo alive || echo not running)"; put said-ok "$(now)"; }
      put fails 0; put started-at 0
      account_check
      if [ "$(get step)" != 0 ] && [ $(( $(now) - $(get last-restart) )) -ge "$CALM" ]; then log "calm for $CALM s: backoff reset"; put step 0; put after 0; fi
      return
    fi
  fi
  relaunching && return
  [ -n "$h" ] || h=$(health)
  if [ "$h" = starting ]; then # its guard is on it; a start that never ends is still a failure
    [ "$(get started-at)" != 0 ] || put started-at "$(now)"
    [ $(( $(now) - $(get started-at) )) -lt "$BOOT" ] && return
  fi
  local f=$(( $(get fails) + 1 )); put fails "$f"
  [ "$f" -ge "$TRIES" ] || { [ "$f" != 1 ] || { if [ "$h" = hung ]; then log "/healthz on $PORT reports hung (while /hello answered): $(health_body)"; else log "/hello on $PORT does not answer (health: $h)"; fi; }; return; }
  if [ "$(now)" -lt "$(get after)" ]; then return; fi
  local step; step=$(get step); local wait=$(( BACK << (step > 10 ? 10 : step) )); [ "$wait" -le "$BACKMAX" ] || wait=$BACKMAX
  put step "$((step+1))"; put last-restart "$(now)"; put after "$(( $(now) + wait ))"
  if [ "$h" = hung ]; then
    log "/healthz reported hung $f checks: $(health_body); restart $((step+1)), the next no sooner than $wait s from now"
    dump_hub_threads
  else
    log "/hello failed $f checks: restart $((step+1)), the next no sooner than $wait s from now"
  fi
  if restart_hub; then put fails 0; return; fi
  log "the restarted build still fails: dev-cut.sh back"
  "$CUT" back >> "$LOG" 2>&1 || log "no build to go back to"
  if restart_hub; then put fails 0; else log "still down; next try after the backoff"; fi
}

render() { sed -e "s|@SCRIPT@|$HERE/hub-watchdog.sh|g" -e "s|@TAILNET@|${FRESH_TAILNET_PORT:-8451}|g" -e "s|@DISPLAY@|${DISPLAY:-:0}|g" -e "s|@MEM@|${FRESH_MEM:-20G}|g" "$HERE/systemd/backplane-hub-watchdog.$1"; }
install_units() { mkdir -p "$UNITS" && for u in service timer; do render "$u" > "$UNITS/backplane-hub-watchdog.$u" || return 1; done && $SYSCTL --user daemon-reload && $SYSCTL --user enable --now backplane-hub-watchdog.timer; }
case "${1:-}" in
  check) check;;
  status) mkdir -p "$ST"; echo "fails: $(get fails), restarts in a row: $(get step), next no sooner than: $( [ "$(get after)" -gt "$(now)" ] && date -d "@$(get after)" || echo now)"; systemctl --user is-active backplane-hub-watchdog.timer 2>/dev/null; tail -5 "$LOG" 2>/dev/null;;
  install) install_units && { mkdir -p "$ST"; put said-ok 0; log "installed: a check every 30 s ($HERE/hub-watchdog.sh)"; echo "the watchdog is on: log in $LOG"; };;
  # what fresh-watch.sh runs at each start: units that are not this script's own (Nov 18 17:47 the timer was overwritten with `systemctl show` text, no
  # OnBootSec/OnUnitInactiveSec; systemd refused it, "Timer unit lacks value setting", and for two days nothing brought a dead watcher back) or a timer
  # that is not running are written and started again, and said in the log. Nothing to do: silent.
  ensure) why=
    for u in service timer; do render "$u" | cmp -s - "$UNITS/backplane-hub-watchdog.$u" || why="${why}$u differs from $HERE/systemd/; "; done
    $SYSCTL --user is-active --quiet backplane-hub-watchdog.timer || why="${why}timer not active; "
    [ -n "$why" ] || exit 0
    if install_units; then log "repaired: ${why% }"; echo "watchdog repaired: ${why% }"; else log "repair failed: ${why% }"; echo "watchdog repair failed: ${why% }" >&2; exit 1; fi;;
  uninstall) systemctl --user disable --now backplane-hub-watchdog.timer; log "uninstalled"; rm -f "${UNITS:?}/backplane-hub-watchdog.service" "${UNITS:?}/backplane-hub-watchdog.timer"; systemctl --user daemon-reload; echo "the watchdog is off";;
  *) sed -n 2,14p "$0"; exit 2;;
esac
