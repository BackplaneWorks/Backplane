#!/bin/bash
# Offline regression for the automatic reaper. FIFO handshakes, no timing sleeps.
set -eu
cd "$(dirname "$0")/.."
. scripts/lib-bptmp.sh
d=$(mktemp -d)
trap 'rm -rf -- "$d"' EXIT
export BUILD_LOCK_DIR=$d PATH=$d:/usr/bin:/bin
unset BP_BOAT_IDLE
mkfifo "$d/event" "$d/resume"
exec 5<> "$d/event" 6<> "$d/resume"
cat > "$d/boat" <<'FAKE'
#!/bin/bash
cd "$BUILD_LOCK_DIR" || exit 1
case "$2" in
  list)
    if [ -e twice ]; then echo '{"sandboxes":[]}'; exit; fi
    echo '{"sandboxes":['
    if [ ! -e polled ]; then
      for i in 0 1 2; do
        printf '{"name":"bp-build-%s","id":"%s","state":"ready"},' "$i" "$i"
      done
    fi
    echo '{"name":"bp-build-3","id":"3","state":"ready"}]}';;
  stop)
    echo "$3" >> stops
    if [ "$3" = 0 ] || [ "$3" = 1 ]; then
      for fd in 8 9; do
        if [ -e "/proc/self/fd/$fd" ]; then echo "$fd" >> inherited; fi
      done
      echo "$3" > event
      read -rt 5 < resume || exit 2
    fi
    [ "$3" != 1 ];;
esac
FAKE
cat > "$d/sleep" <<'FAKE'
#!/bin/bash
cd "$BUILD_LOCK_DIR" || exit 1
if [ -e polled ]; then touch twice; else touch polled; fi
echo poll > event
read -rt 5 < resume
FAKE
chmod +x "$d/boat" "$d/sleep"
exec 7> "$d/boat.3"
flock -n 7
for i in 0 1 2; do echo 0 > "$d/boat.$i.last"; done
timeout 15 bash scripts/boat-pool.sh reap 5>&- 6>&- 7>&- &
pid=$!
expect() { read -rt 5 event <&5 && [ "$event" = "$1" ] || { echo "expected $1, got ${event:-timeout}"; exit 1; }; }
free() { flock -n "$d/boat.$1" true; }
races=0
for i in 0 1; do
  expect "$i"
  if free "$i"; then races=$((races+1)); fi
  free "$((1-i))"
  # A job finishes on box 2 while stop is blocked on a different box.
  ( flock -n 9 && date +%s > "$d/boat.2.last" ) 9> "$d/boat.2"
  echo go >&6
done
expect poll
for i in 0 1 2; do free "$i"; done
if free reaper; then exit 1; fi
echo go >&6
expect poll  # Only the busy box remains. It must keep the reaper active.
echo go >&6
wait "$pid"
free reaper
echo "same-index acquisitions during stop: $races/2"
[ "$(cat "$d/stops")" = $'0\n1' ]
[ "$(wc -l < "$d/boat.log")" = 1 ]
[ "$races" = 0 ] && [ ! -e "$d/inherited" ]
