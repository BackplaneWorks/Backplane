#!/bin/bash
# Hot reload for fresh mode (scripts/fresh.sh, ~/.backplane-gpui-fresh): follow the builds dev-cut.sh publishes and relaunch the fresh hub and window on each.
#   scripts/fresh-watch.sh            stay in the foreground (Ctrl-C stops following; the app keeps running)
# Same hub binary: only the window is reopened, at once. A new hub waits while a turn the person is waiting on runs (a thread they wrote to in the last 10 minutes),
# and never longer than GPUI_RELOAD_CAP (600 s): other turns carry on after the restart. Enter in a terminal, or the bar's Restart now, relaunches at once.
# While it waits, the new build folds the log for the checkpoints it would reject (backplane-hub --prefold, docs/STARTUP.md), beside the hub that still serves and at idle priority;
# the relaunch waits for that too, within the same cap. Restart now, Enter, the cap and a dead hub end it at once: what it saved until then still counts.
# The window comes back where it was (gpui-place.json, gpui-drafts.json in the home). A build whose hub does not answer is marked bad and the build before is put back; with a guard (docs/HUB-RESILIENCE.md) that happens inside the start.
# Env: FRESH_DIR, FRESH_PORT (as fresh.sh), GPUI_DEV_DIR, GPUI_RELOAD_POLL (s, default 2), GPUI_RELOAD_BOOT (s the hub may take to answer, default 120), GPUI_RELOAD_CAP (s a new build waits at most, default 600), FRESH_NO_PREFOLD=1 (no fold before the relaunch).
set -u
# The hub reaps every process that carries its BACKPLANE_AGENT_OWNER mark and is not its child (agents/proc.rs reap_orphans). A watcher started from an agent turn inherits the mark,
# and the first hub restart it makes would kill it, and the window it is about to open. Run again without the mark.
if [ -n "${BACKPLANE_AGENT_OWNER:-}" ]; then exec env -u BACKPLANE_AGENT_OWNER "$0" "$@"; fi
HERE=$(cd "$(dirname "$0")" && pwd)
D=${FRESH_DIR:-$HOME/.backplane-gpui-fresh}; PORT=${FRESH_PORT:-3797}; H=$D/home
DEV=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}; POLL=${GPUI_RELOAD_POLL:-2}; BOOT=${GPUI_RELOAD_BOOT:-120}; CAP=${GPUI_RELOAD_CAP:-600}
ST=${BACKPLANE_DEV_STATUS:-$DEV/STATUS}
status() { printf '{"phase":"%s","text":"%s","done":%s,"total":%s%s}\n' "$1" "$2" "${4:-0}" "${5:-0}" "${3:-}" > "$ST.w" && mv -f "$ST.w" "$ST"; }   # done/total: the countdown's fill
REQ=$DEV/RESTART   # the window's Restart now (two clicks) leaves this file: it is a press of Enter
clear_status() { rm -f "$ST" "$ST.w"; }
say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*"; }
tell() { say "$*"; notify-send -a Backplane 'Backplane GPUI (fresh)' "$*" 2>/dev/null || true; }
alive() { [ -n "${1:-}" ] && kill -0 "$1" 2>/dev/null; }
pid() { cat "$D/$1.pid" 2>/dev/null || true; }
cur() { head -1 "$DEV/CURRENT" 2>/dev/null || true; }
# BAD: every build the guard or this watcher has given up on (id, tab, why). .fresh-bad holds the newest alone.
is_bad() { [ "$1" = "$(cat "$DEV/.fresh-bad" 2>/dev/null)" ] || cut -f1 "$DEV/BAD" 2>/dev/null | grep -qxF -- "$1"; }
mark_bad() { printf '%s\n' "$1" > "$DEV/.fresh-bad"; cut -f1 "$DEV/BAD" 2>/dev/null | grep -qxF -- "$1" || printf '%s\t%s\n' "$1" "$2" >> "$DEV/BAD"; }
# which build the guard ended up on: it may have gone back by itself
# (only a guard that is running: a dead one's status.json stays behind, and a build without a guard read it as "did not hold, the guard is back on" its old build, 2026-11-09 10:54)
guard_build() { python3 -I -c 'import json,os,sys
s=json.load(open(sys.argv[1])); p=int(s.get("guardPid") or 0)
if p <= 0: sys.exit()
try: os.kill(p, 0)
except OSError: sys.exit()
print(s.get("build",""))' "$H/guard/status.json" 2>/dev/null || true; }
SHOWN=$DEV/.fresh-shown   # the build the app was last relaunched on (the hub can stay on an older one when only the window changed)
shown() { cat "$SHOWN" 2>/dev/null || true; }
running_dir() { local p; p=$(pid hub); alive "$p" && dirname "$(readlink "/proc/$p/exe" 2>/dev/null)" || true; }
hello() { printf 'Authorization: Bearer %s\n' "$(cat "$H/token" 2>/dev/null)" | curl -sf -m3 -H @- "http://127.0.0.1:$PORT/hello" >/dev/null 2>&1; }
# a number, or ? when the hub cannot say. turns running|background: running turns block a relaunch; background work (a shell or subagent at rest) is only shown
turns() {
  local r; r=$(printf 'Authorization: Bearer %s\n' "$(cat "$H/token" 2>/dev/null)" | curl -s -m3 -H @- "http://127.0.0.1:$PORT/dev/turns" 2>/dev/null) || { echo '?'; return; }
  r=$(printf '%s' "$r" | sed -n "s/.*\"${1:-running}\":\([0-9][0-9]*\).*/\1/p"); echo "${r:-?}"
}
go() {  # go BUILD_DIR WHAT(client|both): relaunch on that build
  local b=$1 p
  export BIN=$b FRESH_TAILNET_PORT=$(cat "$D/tailnet.port" 2>/dev/null || true)
  [ -n "$FRESH_TAILNET_PORT" ] || unset FRESH_TAILNET_PORT
  if [ "$2" = client ]; then p=$(pid client); alive "$p" && kill "$p"; rm -f "$D/client.pid"; sleep 1
  # the hub tells every window and phone why it goes (native/host/src/restarting.rs): this file names the build it comes back on
  else printf '{"reason":"build","build":"%s"}\n' "$(basename "$b")" > "$H/restart.next" 2>/dev/null || true
       p=$(pid hub); FRESH_RESTART=1 "$HERE/fresh.sh" stop >/dev/null; local i=0; while alive "$p" && [ $i -lt 100 ]; do sleep 0.2; i=$((i+1)); done; fi
  "$HERE/fresh.sh" start || return 1
  local i=0; while [ $i -lt "$BOOT" ]; do hello && return 0; alive "$(pid hub)" || return 1; sleep 1; i=$((i+1)); done; return 1
}
PF= PFB=   # the fold before the relaunch: its process, and the build it is for
prefold_end() { alive "$PF" && kill -9 "$PF" 2>/dev/null; PF= PFB=; }   # every file it writes is renamed into place: an end is safe anywhere
prefold() {  # prefold BUILD: once for each build that waits. A build from before the flag answers with its usage and touches nothing
  local run=() i=0 was=$PF
  if [ "$PFB" = "$1" ]; then [ -z "$PF" ] || alive "$PF" || { say "fold before the relaunch: $(tail -n 1 "$D/prefold.log" 2>/dev/null | cut -c1-200)"; PF=; }; return; fi
  prefold_end; PFB=$1; [ -z "${FRESH_NO_PREFOLD:-}" ] || return
  while alive "$was" && [ $i -lt 20 ]; do sleep 0.1; i=$((i+1)); done   # two never run at once
  systemd-run --user --scope -q true 2>/dev/null && run=(systemd-run --user --scope -q -p CPUWeight=idle -p MemoryMax=3G)
  "${run[@]}" "$DEV/builds/$1/backplane-hub" --prefold --home "$H" > "$D/prefold.log" 2>&1 < /dev/null & PF=$!
}
trap 'echo; prefold_end; say "stopped following; the app keeps running"; exit 0' INT TERM
[ -d "$H" ] || { echo "fresh-watch: no fresh home in $H: run fresh.sh start first" >&2; exit 1; }
# the hub tells every client when no watcher runs (native/host/src/restarting.rs, watcher): this file is how it knows one does
WPID=$D/watch.pid; printf '%s\n' "$$" > "$WPID"; trap 'rm -f "$WPID"' EXIT
# the watchdog that brings this watcher back when it dies: its units and timer put right if they are not (hub-watchdog.sh ensure). Only for the person's own fresh home.
[ "$D" != "$HOME/.backplane-gpui-fresh" ] || [ -n "${FRESH_NO_WATCHDOG:-}" ] || "$HERE/hub-watchdog.sh" ensure 2>&1 | while read -r l; do say "$l"; done
say "following $DEV/CURRENT (shown: $(shown), hub: $(basename "$(running_dir)"))"
rm -f "$REQ"; waiting= told=
SELF=$(cksum < "$0")
while :; do
  # a watcher outlives many merges: a new script takes over here, if it at least parses
  if [ "$SELF" != "$(cksum < "$0")" ]; then if bash -n "$0" 2>/dev/null; then say "this script changed: running the new one"; prefold_end; exec "$0" "$@"; else SELF=$(cksum < "$0"); say "this script changed and does not parse: staying on the old one"; fi; fi
  c=$(cur); now=$(shown); [ -n "$now" ] || { now=$(basename "$(running_dir)"); printf '%s\n' "$now" > "$SHOWN"; }
  if [ -z "$c" ] || [ "$c" = "$now" ] || is_bad "$c" || [ ! -d "$DEV/builds/$c" ]; then waiting=; prefold_end; sleep "$POLL"; continue; fi
  what=both; cmp -s "$(running_dir)/backplane-hub" "$DEV/builds/$c/backplane-hub" 2>/dev/null && what=client
  if [ "$what" = both ] && alive "$(pid hub)"; then
    # A new build waits only for the turns the person is waiting on (a thread they wrote to in the last 10 minutes: /dev/turns `waited`; an older hub
    # without it: every running turn), and for at most CAP seconds from when the first build began to wait: with agents always mid-turn the count of
    # running turns never reached 0 and no build applied for a day (Nov 20). Every other turn carries on after the restart ("Continuing after the restart").
    n=$(turns); w=$(turns waited); [ "$w" = '?' ] && w=$n
    [ -n "$waiting" ] || since=$(date +%s)
    left=$(( CAP - ($(date +%s) - since) )); [ "$left" -gt 0 ] || left=0
    prefold "$c"
    if { [ "$w" != 0 ] || alive "$PF"; } && [ "$left" -gt 0 ]; then
      mins=$(( (left + 59) / 60 ))
      # one desktop notification per build; the window's bar follows the count and the countdown silently
      [ "$told" = "$c" ] || [ "$w" = 0 ] || { told=$c; tell "Build $c is ready; it relaunches within $mins min, sooner when the $w turn(s) you are waiting on end (Enter relaunches now)."; }
      when="the $w turn(s) you are waiting on end"; [ "$w" != 0 ] || when="it has read the log"
      hk=; [ -r "$DEV/builds/$c/HAIKU" ] && hk=$(tr -d '"\\' < "$DEV/builds/$c/HAIKU" | paste -sd'|' | sed 's/|/ \/ /g')   # the build's haiku, on one line (a build may have none)
      tn=$n; [ "$tn" = '?' ] && tn=0
      waiting=$c; status waiting "Build ${c##*-} ready: relaunching in $mins min, or when $when" ",\"action\":\"restart\",\"turns\":$tn,\"haiku\":\"$hk\",\"deadline\":$((since + CAP))" "$((CAP - left))" "$CAP"
      if [ -e "$REQ" ]; then rm -f "$REQ"; say "relaunch asked for from the window"
      elif [ -t 0 ]; then read -r -t "$POLL" _ || continue
      else sleep "$POLL"; continue; fi
    elif [ "$w" != 0 ]; then say "relaunching after $((CAP / 60)) min with $w turn(s) still running: they carry on after the restart"
    elif [ "$n" != 0 ]; then say "relaunching with $n running turn(s) nobody is waiting on: they carry on after the restart"; fi
  fi
  waiting=; prefold_end; prev=$(running_dir); say "relaunching on $c ($what)"; status relaunching "Relaunching on build ${c##*-}"
  if go "$DEV/builds/$c" "$what"; then printf '%s\n' "$c" > "$SHOWN"; clear_status; g=$(guard_build)
    if [ "$what" = both ] && [ -n "$g" ] && [ "$g" != "$c" ]; then tell "Build $c did not hold; the guard is back on $g"; elif [ ! -x "$DEV/builds/$c/backplane" ]; then tell "Now running $c without the guard: a crash is not restarted"; else tell "Now running $c"; fi
  else
    clear_status; mark_bad "$c" "did not come up"; tell "Build $c did not come up; going back. See $D/hub.log"
    [ -n "$prev" ] && [ -x "$prev/backplane-hub" ] && go "$prev" both && { printf '%s\n' "$(basename "$prev")" > "$SHOWN"; say "back on $(basename "$prev")"; } || tell "Going back failed: the app is down. Logs are in $D"
  fi
done
