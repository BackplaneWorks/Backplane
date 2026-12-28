#!/bin/bash
# The real scripts/fresh-watch.sh and fresh.sh, a real guard, hub and window, on a folder of its own with generated data: a relaunch on a build whose folds changed, and what can happen on the way.
#   test/switch/fresh_prefold_e2e.sh OLD NEW LOG [PORT=3951] [DISPLAY_NUMBER=84]
# OLD and NEW: folders with backplane, backplane-hub, backplane-gpui and assets/, their hubs with other fold stamps. LOG: a generated events.jsonl (never a real one), big enough that
# a fold takes a quarter of a minute or more. Prints PASS or FAIL per check; exit 1 on any FAIL, 2 when it would touch another install. Stops only what it started.
set -u
OLD=$(cd "${1:?usage: fresh_prefold_e2e.sh OLD NEW LOG [PORT] [DISPLAY_NUMBER]}" && pwd); NEW=$(cd "${2:?NEW}" && pwd); LOG=$(realpath "${3:?LOG}"); PORT=${4:-3951}; N=${5:-84}
R=$(cd "$(dirname "$0")/../.." && pwd); ME=$(getent passwd "$(id -u)" | cut -d: -f6); . "$R/scripts/lib-bptmp.sh"
W0=$(realpath -m "${E2E_DIR:-${BP_TMP:-/tmp}}"); live() { case "$1/" in "$ME"/.backplane*|"$ME"/.local/share/backplane*) return 0;; esac; return 1; }
! live "$W0" || { echo "REFUSED: $W0 is a live folder" >&2; exit 2; }
T=$(mktemp -d "$W0/fresh-e2e-XXXXXX") || exit 2
V=(HOME="$T/user" FRESH_DIR="$T/fresh" FRESH_PORT="$PORT" GPUI_DEV_DIR="$T/dev" BACKPLANE_DEV_STATUS="$T/dev/STATUS" XDG_RUNTIME_DIR="$T/run" TMPDIR="$T/tmp" XDG_CONFIG_HOME="$T/user/.config" XDG_CACHE_HOME="$T/user/.cache" XDG_DATA_HOME="$T/user/.local/share")
refuse() { echo "REFUSED: $*" >&2; rm -rf "$T"; exit 2; }
# every folder is inside this run's own, by its real path, and that is inside no install; the port is nobody's. Asked again before each start
safe() {
  local v p t; t=$(realpath -m "$T"); ! live "$t" || refuse "$t is a live folder"
  for v in "${V[@]}"; do p=${v#*=}; case "$v" in FRESH_PORT=*) case "$p" in 3787|3788|3797) refuse "port $p is a live hub's";; esac; [ "$p" -ge 3900 ] && [ "$p" -lt 5000 ] || refuse "port $p";; *) p=$(realpath -m "$p"); case "$p/" in "$t"/*) ;; *) refuse "$v is outside $t";; esac;; esac; done
}
safe; ! live "$LOG" || refuse "$LOG is a live log"
curl -s -m1 -o /dev/null "http://127.0.0.1:$PORT/hello" && refuse "port $PORT answers"; [ ! -e "/tmp/.X11-unix/X$N" ] || refuse "display :$N exists"
echo "this run's own places, checked:"; printf '  %s\n' "${V[@]}"
mkdir -p "$T"/{user,fresh/home,dev/builds,run,tmp,bin,agents}; chmod 700 "$T/run"
RT=/run/user/$(id -u); [ ! -d "$RT/systemd" ] || ln -s "$RT/systemd" "$T/run/systemd"   # scopes, and nothing else of the person's session
for a in claude codex grok muse agy opencode pi omp tailscale notify-send secret-tool; do printf '#!/bin/sh\nexit 1\n' > "$T/bin/$a"; chmod +x "$T/bin/$a"; cp "$T/bin/$a" "$T/agents/"; done
E=(env -i "${V[@]}" PATH="$T/bin:/usr/bin:/bin" LC_ALL=C.UTF-8 DISPLAY=":$N" VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json BACKPLANE_COPY=1 BACKPLANE_PASSIVE=1 BACKPLANE_AGENTS="$T/agents" BACKPLANE_CKPT_INITIAL_SECS=1 BACKPLANE_PREFOLD_CHECK_SECS=3 FRESH_NO_WATCHDOG=1 FRESH_AGENT= GPUI_RELOAD_POLL=1 GPUI_RELOAD_CAP=300)
H=$T/fresh/home; D=$T/dev; HL=$T/fresh/hub.log; WP=; XP=; PP=; fails=0
ok() { echo "PASS $*"; }; no() { echo "FAIL $*"; fails=$((fails+1)); }; check() { local w=$1; shift; if "$@"; then ok "$w"; else no "$w"; fi; }
wait_for() { local n=$1 i=0; shift; while [ $i -lt $((n*10)) ]; do "$@" && return 0; sleep 0.1; i=$((i+1)); done; return 1; }
finish() { trap - EXIT INT TERM; for p in "$WP" "$PP"; do [ -z "$p" ] || kill "$p" 2>/dev/null; done; "${E[@]}" BIN="$D/builds/old" "$T/scripts/fresh.sh" stop > /dev/null 2>&1; [ -z "$XP" ] || kill "$XP" 2>/dev/null
  [ -z "${E2E_KEEP:-}" ] && rm -rf "$T" || echo "kept: $T"; }
trap finish EXIT INT TERM
mkdir "$T/scripts"; cp "$R/scripts/fresh-watch.sh" "$R/scripts/fresh.sh" "$T/scripts/"
build() { local d=$D/builds/$1; mkdir -p "$d"; ln -s "$2/backplane-gpui" "$2/assets" "$d/"; cp "$2/backplane" "$2/backplane-hub" "$d/"; printf '\n#%s' "$1" >> "$d/backplane-hub"; }   # (the same hub in another file: another build)
publish() { echo "$1" > "$D/CURRENT.w"; mv "$D/CURRENT.w" "$D/CURRENT"; echo "-- $1 published"; }
shown() { [ "$(cat "$D/.fresh-shown" 2>/dev/null)" = "$1" ]; }
hub() { pgrep -f "^$D/builds/[^ ]*/backplane-hub --home $H" | head -1; }
folding() { pgrep -f "^$D/builds/$1/backplane-hub --prefold --home $H\$"; }
half() { grep -q '"lines":' < <(head -c 200 "$H/ckpt-spare/agents.json" 2>/dev/null); }
stamps() { local f; for f in agents.json bots.json model.bin state.json commands.json; do head -c 200 "$H/ckpt/$f" 2>/dev/null | grep -o '"stamp":[0-9]*'; done | paste -sd' '; }
saved() { [ "$(stamps | wc -w)" = 5 ]; }
fresh_log() { tail -c +"$((OFF + 1))" "$HL"; }; mark() { OFF=$(stat -c %s "$HL"); }
taken() { fresh_log | grep -c 'folded before the start'; }
# how long the hub did not serve, from the probe's lines "MS CODE"
down() { python3 -I -c 'import sys
a=[l.split() for l in open(sys.argv[1])]; a=[(int(t),c=="200") for t,c in a if int(t)>=int(sys.argv[2])]; best=0; s=None
for t,up in a:
    if up and s is not None: best=max(best,t-s); s=None
    if not up and s is None: s=t
print(best)' "$T/probe" "$1"; }
unfold() { rm -rf "$H/ckpt-spare"; }   # so the next build has everything to fold
build old "$OLD"; build same "$OLD"; build new "$NEW"; build old2 "$OLD"; build new2 "$NEW"; build new3 "$NEW"; build old3 "$OLD"
cp "$LOG" "$H/events.jsonl"; touch "$T/fresh/.fresh"; echo "fresh.sh" > "$H/hub.owner"; B0=$(stat -c %s "$LOG")
Xvfb ":$N" -screen 0 1280x800x24 -nolisten tcp > /dev/null 2>&1 < /dev/null & XP=$!; sleep 1

publish old; echo old > "$D/.fresh-shown"; safe; "${E[@]}" BIN="$D/builds/old" "$T/scripts/fresh.sh" start
wait_for 120 saved; check "the old build runs under a guard and has saved its folds" saved; S0=$(stamps); W0=$(cat "$T/fresh/client.pid")
( TOK=$(cat "$H/token"); while :; do printf '%s %s\n' "$(date +%s%3N)" "$(curl -s -m1 -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $TOK" "http://127.0.0.1:$PORT/healthz")"; sleep 0.1; done ) > "$T/probe" & PP=$!
safe; "${E[@]}" "$T/scripts/fresh-watch.sh" < /dev/null > "$T/watch.log" 2>&1 & WP=$!; sleep 2

t=$(date +%s%3N); mark; publish same; wait_for 60 shown same; check "a build whose folds did not change is up" shown same
echo "   down $(down "$t") ms, $(( $(date +%s%3N) - t )) ms after it was published"; check "it folded nothing" test "$(taken)" = 0; wait_for 30 saved

t=$(date +%s%3N); mark; publish new; wait_for 20 folding new; check "a build whose folds changed folds first" folding new; HP=$(hub); sleep 5; check "the old hub serves meanwhile" test "$(hub)" = "$HP" -a "$(down "$t")" = 0
wait_for 280 shown new; sleep 1; check "then it is up" shown new; K=$(taken); echo "   down $(down "$t") ms, $(( $(date +%s%3N) - t )) ms after it was published, $K files folded before the start"
check "it started on the folded files" test "$K" -ge 1; check "the window is a new process and runs" sh -c "[ '$W0' != '$(cat "$T/fresh/client.pid")' ] && kill -0 $(cat "$T/fresh/client.pid")"
checked() { [ "$(fresh_log | grep -c 'is what the log says')" = "$K" ]; }; wait_for 200 checked; check "each of them was checked against the log afterwards and is right" checked; wait_for 60 saved; check "the folds are the new build's" test "$(stamps)" != "$S0"

unfold; mark; publish old2; wait_for 20 folding old2; wait_for 60 half; t=$(date +%s%3N); : > "$D/RESTART"; gone() { [ "$(down "$t")" -gt 0 ] || ! folding old2 > /dev/null; }
wait_for 20 gone; u=$(date +%s%3N); check "Restart now during a fold goes at once ($((u-t)) ms)" test $((u-t)) -lt 3000; wait_for 200 shown old2; check "and the build is up" shown old2; check "no fold is left over" sh -c "! pgrep -f -- '--prefold --home $H\$'"
echo "   down $(down "$t") ms, $(taken) files folded before the start"; wait_for 60 saved

unfold; mark; publish new2; wait_for 20 folding new2; wait_for 60 half; publish new3; wait_for 30 folding new3; check "a build that comes during a fold folds instead" sh -c "! pgrep -f '^$D/builds/new2/backplane-hub --prefold'"
wait_for 280 shown new3; check "and is the one that comes up" sh -c "[ '$(cat "$D/.fresh-shown")' = new3 ] && ! grep -q 'relaunching on new2' '$T/watch.log'"; check "it went on from what the other had saved" sh -c "grep -E 'agents.json through ([0-9]+) lines' '$T/fresh/prefold.log' | grep -vqE 'through ([0-9]+) lines \(\1 folded'"
echo "   $(taken) files folded before the start"; wait_for 60 saved

unfold; mark; t=$(date +%s%3N); publish old3; wait_for 20 folding old3; wait_for 60 half; kill -9 "$(folding old3 | head -1)"; wait_for 200 shown old3; check "a fold killed half-way does not stop the relaunch" shown old3
echo "   down $(down "$t") ms, $(taken) files folded before the start"; check "what it had saved was used" test "$(taken)" -ge 1

check "every byte of the log that was there is there" cmp -s -n "$B0" "$LOG" "$H/events.jsonl"; check "no build was marked bad" test ! -s "$D/BAD"; safe
[ "$fails" = 0 ] && echo "all checks passed" || { echo "$fails checks FAILED"; tail -n 30 "$T/watch.log"; tail -n 20 "$HL" | cut -c1-200; tail -n 5 "$T/fresh/client.log" | cut -c1-200; }
[ "$fails" = 0 ]
