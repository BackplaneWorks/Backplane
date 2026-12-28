#!/bin/bash
# The ssh and scp shims for Boat (scripts/boat-shim, scripts/lib-boat-ssh.sh) reach the real program whatever is on PATH, and the copy to a box
# (scripts/lib-boat.sh bo_sync) ends when its line is dead.
#   test/boat-shim.sh            exit 0 when it holds; every case at the same time
#   test/boat-shim.sh CASE       one case (the list is CASES below)
#   BOAT_SCRIPTS=DIR             the scripts to test (default: this checkout's); OLD_SHIM=DIR a shim folder from before, for the case `mixed`
# Nothing real is in reach: PATH holds links to the tools named here and stand-ins for ssh, scp and boat, and the shims' last resort, /usr/bin/ssh, is a trap.
set -eu
CASES="two scp mixed one-on-path wrapper forking dead stalls slow"
if [ $# = 0 ]; then
  pids=(); bad=0
  for c in $CASES; do bash "$0" "$c" & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || bad=1; done
  [ "$bad" = 0 ] || exit 1
  echo "boat-shim: ok"; exit 0
fi
case=$1; root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/boat-shim.XXXXXX"); mkdir -p "$T/bin" "$T/with space" "$T/box/ws/src" "$T/a" "$T/b"
for w in a b; do cp -r "${BOAT_SCRIPTS:-$root/scripts}/." "$T/$w"; sed -i "s|/usr/bin/\$1|$T/trap|" "$T/$w/boat-shim/real.sh"; done
for t in bash sh cat grep dirname basename env sleep timeout rsync git python3 mktemp rm mkdir sed date gzip base64 tr wc head tail kill cut chmod cp gunzip seq; do ln -s "$(command -v $t)" "$T/bin/$t"; done
printf '#!/bin/sh\necho "TRAP $*" >> "%s/calls"\nexit 99\n' "$T" > "$T/trap"
for n in ssh scp; do printf '#!/bin/sh\necho "%s $*" >> "%s/calls"\nexit 7\n' $n "$T" > "$T/bin/$n"; done; chmod +x "$T/trap" "$T/bin/ssh" "$T/bin/scp"
: > "$T/calls"; : > "$T/err"; export SHIM_T=$T PATH=$T/bin
mine() { env -u SHIM_T bash -c 'grep -lsaF "SHIM_T=$1" /proc/[0-9]*/environ | cut -d/ -f3' _ "$T"; }   # what this case started
gone() { local n=0; while [ -n "$(mine)" ]; do n=$((n + 1)); [ "$n" -lt "$1" ] || return 1; sleep 0.2; done; }
trap 'kill $(mine) 2> /dev/null || :; gone 15 || kill -9 $(mine) 2> /dev/null || :; rm -rf "$T"' EXIT
fail() { echo "boat-shim: FAILED: $case: $*" >&2; { head -c 600 "$T/calls"; tail -5 "$T/err" | cut -c1-300; } >&2; exit 1; }
O=PubkeyAcceptedAlgorithms=+ssh-ed25519
go() { rc=0; PATH=$1 timeout 5 "$2" host cmd 2>> "$T/err" || rc=$?; }       # PATH PROGRAM
reached() { [ "$rc" = 7 ] && [ "$(grep -c "^$1 " "$T/calls")" = 1 ] || fail "$2: the real $1 was not reached once (rc $rc)"; grep -q -- "-o $O.* host cmd\$" "$T/calls" || fail "$2: arguments"; : > "$T/calls"; }
A=$T/a/boat-shim B=$T/b/boat-shim

# bo_sync of a small worktree to a "box" (a folder here); LINE is what the line does
copy() { ( . "$T/a/lib-boat.sh"; rsync() { command rsync "${@/fixture:\/home\/user/fixture:$T/box}"; }; bo_b() { echo '{"stdout":""}'; }; export BUILD_LOCK_DIR=$T
    BP_BOAT_COPY_QUIET=2 LINE=$1 bo_sync fixture "$T/r" job ) 2>> "$T/err"; }
tree() { git init -q "$T/r"; head -c 400000 /dev/urandom > "$T/r/big"; echo x > "$T/r/small"
  cat > "$T/bin/boat" <<'EOF'
#!/bin/bash
# boat --no-update ssh fixture -- COMMAND: run here, over a line that is dead, stalls after a while, or is slow
[ "$1 $2 $3 $4" = "--no-update ssh fixture --" ] || { echo "UNKNOWN $*" >> "$SHIM_T/calls"; exit 64; }; shift 4
exec python3 -I "$SHIM_T/line.py" "$LINE" "$@"
EOF
  chmod +x "$T/bin/boat"; cat > "$T/line.py" <<'EOF'
import os, subprocess, sys, threading, time
kind, cmd = sys.argv[1], sys.argv[2:]
if kind == "dead": time.sleep(60); sys.exit(1)
p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def back():
    while d := os.read(p.stdout.fileno(), 65536):
        if stalled: time.sleep(60)      # a dead line is silent both ways
        os.write(1, d)
    os._exit(p.wait())      # the line ends with the command, as ssh does
stalled = False; sent = 0; t = threading.Thread(target=back); t.start()
while d := os.read(0, 40000):
    if kind == "stalls" and sent > 100000: stalled = True; time.sleep(60)
    if kind == "slow": time.sleep(len(d) / 50000)      # 400 kB in 8 s: four times the limit
    p.stdin.write(d); p.stdin.flush(); sent += len(d)
p.stdin.close(); t.join()
EOF
}
case "$case" in
two) # two worktrees' shims on PATH, in both orders
  go "$A:$B:$T/bin" ssh; reached ssh "a, b"; go "$B:$A:$T/bin" ssh; reached ssh "b, a"; go "$A:$T/bin" ssh; reached ssh "one" ;;
scp) go "$A:$B:$T/bin" scp; reached scp "a, b"; go "$B:$A:$T/bin" scp; reached scp "b, a" ;;
mixed) # the other worktree is older: its shim skips only itself
  rm -r "$B"; if [ -n "${OLD_SHIM:-}" ]; then cp -r "$OLD_SHIM" "$B"; else mkdir "$B"
    printf '%s\n' 'bp_real() {' '  here=$(cd "$(dirname "$0")" && pwd -P); IFS=:' '  for d in $PATH; do [ -x "$d/$1" ] && [ "$(cd "$d" && pwd -P)" != "$here" ] && { echo "$d/$1"; return; }; done' '}' > "$B/real.sh"
    printf '%s\n' '#!/bin/sh' ". \"\$(dirname \"\$0\")/real.sh\"; exec \"\$(bp_real ssh)\" -o $O \"\$@\"" > "$B/ssh"; chmod +x "$B/ssh"; fi
  go "$A:$B:$T/bin" ssh; reached ssh "new, old"; go "$B:$A:$T/bin" ssh; reached ssh "old, new" ;;
one-on-path) # sourced from two worktrees one after the other, twice: the last one's folder alone, first, and the rest of PATH as it was
  p=$(PATH="$T/with space:$T/bin"; set -eu; . "$T/a/lib-boat-ssh.sh"; . "$T/b/lib-boat-ssh.sh"; . "$T/b/lib-boat-ssh.sh"; echo "$PATH")
  [ "$p" = "$B:$T/with space:$T/bin" ] || fail "PATH is $p" ;;
wrapper) # an ssh on PATH that hands over to "ssh" again leads back to the shim: a clear line, not a circle
  printf '#!/bin/sh\nexec ssh "$@"\n' > "$T/with space/ssh"; chmod +x "$T/with space/ssh"
  go "$A:$T/with space:$T/bin" ssh; [ "$rc" = 255 ] && [ "$(grep -c 'boat-shim: .*leads back' "$T/err")" = 1 ] || fail "rc $rc" ;;
forking) # the same, with a new process each time
  printf '#!/bin/sh\nssh "$@"\nexit $?\n' > "$T/with space/ssh"; chmod +x "$T/with space/ssh"
  go "$A:$T/with space:$T/bin" ssh; [ "$rc" = 255 ] && [ "$(grep -c 'boat-shim: .*leads back' "$T/err")" = 1 ] || fail "rc $rc" ;;
dead|stalls) # nothing comes over the line, from the start or from the middle on: the copy fails (bo_cargo then tries another box)
  tree; rc=0; s=$SECONDS; copy "$case" & p=$!; ( sleep 15; echo late > "$T/late"; kill $(mine) ) 2> /dev/null & w=$!; wait $p || rc=$?
  [ ! -e "$T/late" ] || fail "the copy still stood after 15 s"; kill $w 2> /dev/null; wait $w 2> /dev/null || :
  [ "$rc" != 0 ] || fail "the copy passed"; grep -q 'timeout in data' "$T/err" || fail "not for the time: rc $rc"; [ $((SECONDS - s)) -lt 12 ] || fail "too late"
  kill $(mine) 2> /dev/null || : ;;   # (the stand-in line sleeps on)
slow) # a slow line that moves is left alone, also when the whole copy takes much longer than the limit
  tree; s=$SECONDS; copy slow & wait $! || fail "the copy failed: $?"; [ $((SECONDS - s)) -ge 6 ] || fail "the line was not slow"
  [ "$(cat "$T/r/big" | git hash-object --stdin)" = "$(cat "$T/box/ws/src/big" | git hash-object --stdin)" ] || fail "the file differs" ;;
*) fail "no such case" ;;
esac
gone 25 || fail "still running: $(mine | tr '\n' ' ')"
! grep -E 'TRAP|UNKNOWN' "$T/calls" || fail "something out of reach was called"
echo "ok: $case"
