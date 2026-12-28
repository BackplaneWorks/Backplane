#!/bin/bash
# The copies between here and a Boat box end when their line is dead and are left alone when it is only slow (scripts/boat-line.py, scripts/lib-boat.sh
# bo_back and bo_pull, the artifacts of scripts/boat-job.sh).
#   test/boat-pull.sh            exit 0 when it holds; every case at the same time
#   test/boat-pull.sh CASE       one case (the list is CASES below)
#   BOAT_SCRIPTS=DIR             the scripts to test (default: this checkout's)
# Only a stand-in `boat` may ever answer here: the scripts tested are a copy that names it by its full path, PATH holds links to the tools named below and
# nothing else, and the test refuses to run (exit 2) when any folder on that PATH has another boat. (Dec 26: a test's leftovers reached the real one.)
set -eu
CASES="pull pull-start pull-half pull-half-twice pull-slow job job-half job-half-twice job-failed push-half push-slow orphan told"
if [ $# = 0 ]; then
  pids=(); bad=0
  for c in $CASES; do bash "$0" "$c" & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || bad=1; done
  [ "$bad" = 0 ] || exit 1
  echo "boat-pull: ok"; exit 0
fi
case=$1; root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/boat-pull.XXXXXX"); S=$T/scripts; mkdir -p "$T/bin" "$S" "$T/locks" "$T/box/ws/src" "$T/box/.bpjobs/j" "$T/box/target/x" "$T/here"
cp -r "${BOAT_SCRIPTS:-$root/scripts}/." "$S"
sed -i "s|\bboat --no-update|$T/bin/boat --no-update|g; s|sleep 20 |sleep 1 |" "$S"/lib-boat.sh "$S"/boat-*.sh
sed -i "s|\"boat\", \"--no-update\"|\"$T/bin/boat\", \"--no-update\"|g" "$S/boat-run.py"
for t in bash sh cat grep dirname basename env sleep timeout rsync git python3 mktemp rm mkdir mv cp ln ls sed date gzip gunzip base64 tr wc head tail kill cut chmod seq setsid flock sha256sum cmp stat tee find touch; do ln -s "$(command -v $t)" "$T/bin/$t"; done
export PATH=$T/bin BOAT_API_URL=http://127.0.0.1:9 PULL_T=$T
IFS=: read -ra dirs <<< "$PATH"
for d in "${dirs[@]}"; do [ "$d" = "$T/bin" ] || [ ! -e "$d/boat" ] || { echo "boat-pull: REFUSED: a boat that is not the stand-in is on PATH: $d/boat" >&2; rm -rf "$T"; exit 2; }; done
export BUILD_LOCK_DIR=$T/locks XDG_STATE_HOME=$T/state BP_BOAT_POOL=1 BP_BOAT_COPY_QUIET=2 BP_BOAT_GUARD_EVERY=9999999999
unset BP_BOAT_IDX BP_BOAT_KEY BP_BOAT_IDLE BP_BOAT_TTL BP_NO_BOAT BP_ON_BOAT BJ_PIDFILE
: > "$T/calls"; : > "$T/err"
mine() { env -u PULL_T bash -c 'grep -lsaF "PULL_T=$1" /proc/[0-9]*/environ | cut -d/ -f3' _ "$T"; }   # what this case started
gone() { local n=0; while [ -n "$(mine)" ]; do n=$((n + 1)); [ "$n" -lt "$1" ] || return 1; sleep 0.2; done; }
trap ': > "$T/over"; kill $(jobs -p) 2> /dev/null || :; gone 5 || { kill $(mine) 2> /dev/null || :; gone 10 || kill -9 $(mine) 2> /dev/null || :; }; rm -rf "$T"' EXIT
fail() { echo "boat-pull: FAILED: $case: $*" >&2; { echo "  calls:"; cat "$T/calls"; echo "  stderr:"; tail -15 "$T/err"; } | cut -c1-250 >&2; exit 1; }

cat > "$T/bin/boat" <<'EOF'
#!/bin/bash
# one box, bx_0: its home is $PULL_T/box
unknown() { echo "UNKNOWN call: $all" | tee -a "$PULL_T/calls" >&2; exit 64; }
all="$*"; [ "$1" = --no-update ] || unknown; shift; box=$PULL_T/box
if [ -e "$PULL_T/over" ]; then st=stopped; else st=idle; fi
case "$1 $2" in
  "list --all") echo "{\"sandboxes\":[{\"id\":\"bx_0\",\"name\":\"bp-build-0\",\"state\":\"$st\"}]}" ;;
  "info bx_0") echo "{\"sandbox\":{\"id\":\"bx_0\",\"state\":\"$st\"}}" ;;
  "extend bx_0"|"stop bx_0") ;;
  "ssh bx_0") [ "$3" = -- ] || unknown; shift 3; exec python3 -I "$PULL_T/line.py" "$@" ;;
  "exec bx_0") [ "$3" = --json ] || unknown
    case "$4" in
      --timeout) HOME=$box bash -c "$6" | python3 -I -c 'import sys,json; print(json.dumps({"stdout": sys.stdin.read()}))' ;;
      --detach) HOME=$box bash -c "$5" > "$PULL_T/job.out" 2>&1 < /dev/null; echo $? > "$PULL_T/job.rc"; echo '{"pid":1}' ;;
      --attach) echo "{\"type\":\"exit\",\"exitCode\":$(cat "$PULL_T/job.rc")}" ;;
      *) unknown ;;
    esac ;;
  *) unknown ;;
esac
EOF
# The line. `faults` says what each copy meets, one word each, the last one for all that follow: ok; start (dead at once); half (dead after 1 MB); slow
# (3 MB in 7 s). A dead line brings nothing any more but still takes all that is written to it, as the buffers of a dead connection do.
cat > "$T/line.py" <<'EOF'
import os, subprocess, sys, threading, time
T = os.environ["PULL_T"]; cmd = [a.replace("/home/user", T + "/box") for a in sys.argv[1:]]; pull = "--sender" in cmd
way = "pull" if pull else "push"
try: words = open(T + "/faults." + way).read().split()
except OSError: words = ["ok"]
n = sum(l.startswith(way) for l in open(T + "/calls")); kind = words[min(n, len(words) - 1)]
open(T + "/calls", "a").write("%s %s\n" % (way, kind)); dead = kind == "start"
def put(fd, d):
    while d:
        try: d = d[os.write(fd, d):]
        except BlockingIOError: time.sleep(0.01)
def get(fd):
    while True:
        try: return os.read(fd, 65536)
        except BlockingIOError: time.sleep(0.01)
p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def there():
    global dead
    sent = 0
    while d := get(0):
        if not pull and kind == "slow": time.sleep(len(d) / 430000)
        sent += len(d)
        if not pull and kind == "half" and sent > 1000000: dead = True
        if not dead: put(p.stdin.fileno(), d)
    if not dead: p.stdin.close()
threading.Thread(target=there, daemon=True).start(); came = 0
while d := os.read(p.stdout.fileno(), 65536):
    if pull and kind == "slow": time.sleep(len(d) / 430000)
    came += len(d)
    if pull and kind == "half" and came > 1000000: dead = True
    if dead: time.sleep(1000)
    put(1, d)
while dead: time.sleep(1000)
os._exit(p.wait())
EOF
chmod +x "$T/bin/boat"

faults() { echo "${*:2}" > "$T/faults.$1"; }
tries() { [ "$(grep "^$1" "$T/calls" | cut -d' ' -f2 | tr '\n' ' ')" = "$2 " ] || fail "the tries were not: $2"; }
said() { [ "$(grep -c "^boat: the copy back stood still for 2 s$1" "$T/err")" = "$2" ] || fail "not said $2 times: stood still$1"; }
in_time() { [ $((SECONDS - s)) -lt "$1" ] || fail "it took $((SECONDS - s)) s"; }
# what the box built: big and small, with their hashes, as boat-artifacts.py leaves them; here an older big
built() { head -c 3000000 /dev/urandom > "$T/box/target/x/big"; echo small > "$T/box/target/x/small"; mkdir -p "$T/here/x"; echo old > "$T/here/x/big"
  (cd "$T/box/target"; printf 'x/big\nx/small\n' > "$T/box/.bpjobs/j/artifacts"; sha256sum x/big x/small > "$T/box/.bpjobs/j/sha256"); }
pull() { s=$SECONDS; rc=0; timeout 25 bash -c '. "$1/lib-boat.sh"; bo_pull bx_0 j /home/user/target "$2"' _ "$S" "$T/here" 2>> "$T/err" || rc=$?; }
whole() { cmp -s "$T/box/target/x/big" "$T/here/x/big" || fail "big is not the box's"; }
clean() { [ -z "$(find "$T/here" "$T/state" -name '.*.??????' 2> /dev/null)" ] || fail "a half file was left behind"; }
# a worktree and a job that makes two artifacts: out/ (big and small) and log.txt; $1 is the job's exit code
job() { mkdir -p "$T/r/scripts"; git init -q "$T/r"; cp "$S/boat-prune.py" "$T/r/scripts/"; s=$SECONDS; rc=0
  (cd "$T/r"; exec timeout 25 flock -n -o "$T/locks/boat.0" env BP_BOAT_IDX=0 "$S/boat-job.sh" --artifact out --artifact log.txt -- \
    bash -c "mkdir out; head -c 3000000 /dev/urandom > out/big; echo small > out/a-small; echo log > log.txt; exit $1") > "$T/out" 2>> "$T/err" || rc=$?
  A=$(echo "$T"/state/backplane/boat/jobs/*/artifacts); }
case "$case" in
pull) built; pull; [ "$rc" = 0 ] || fail "rc $rc"; whole; tries pull ok ;;
pull-start) built; faults pull start ok; pull; [ "$rc" = 0 ] || fail "rc $rc"; whole; tries pull "start ok"; said ": trying it once more" 1; in_time 12 ;;
pull-half) built; faults pull half ok; pull; [ "$rc" = 0 ] || fail "rc $rc"; whole; tries pull "half ok"; said ": trying it once more" 1; in_time 12 ;;
pull-half-twice) # it has failed: no third try, and the file here is still the old one, whole
  built; faults pull half; pull; [ "$rc" = 30 ] || fail "rc $rc"; tries pull "half half"; said ": trying it once more" 1; said " again: it failed" 1; in_time 15
  [ "$(cat "$T/here/x/big")" = old ] || fail "big was replaced"; clean ;;
pull-slow) # more than three times the limit in all, and never cut
  built; faults pull slow; pull; [ "$rc" = 0 ] || fail "rc $rc"; whole; tries pull slow; [ $((SECONDS - s)) -ge 6 ] || fail "the line was not slow" ;;
job) job 0; [ "$rc" = 0 ] || fail "rc $rc"; cmp "$T/box/ws/src/out/big" "$A/out/big" && [ "$(cat "$A/log.txt" "$A/out/a-small")" = $'log\nsmall' ] || fail "artifacts"; [ ! -e "$A/.part" ] || fail ".part is left" ;;
job-half) faults pull half ok; job 0; [ "$rc" = 0 ] || fail "rc $rc"; cmp "$T/box/ws/src/out/big" "$A/out/big" || fail "artifact"; [ -e "$A/log.txt" ] || fail "log.txt"; tries pull "half ok ok"; said ": trying it once more" 1 ;;
job-half-twice) # the command passed, its artifact did not come: a failure, nothing under the artifact's name, and no more waiting for the next one
  faults pull half; job 0; [ "$rc" = 99 ] || fail "rc $rc"; [ ! -e "$A/out" ] && [ ! -e "$A/log.txt" ] || fail "a broken copy has the artifact's name"
  [ "$(find "$A" -type f | wc -l)" = 1 ] && [ "$(cat "$A/out.incomplete/a-small")" = small ] || fail "what is left: $(find "$A")"
  tries pull "half half"; said " again: it failed" 1; grep -q 'artifact log.txt: not copied: the line to the box is dead' "$T/err" || fail "log.txt: not said"; in_time 20; clean ;;
job-failed) # the command's own failure stays the result
  faults pull start; job 5; [ "$rc" = 5 ] || fail "rc $rc"; tries pull "start start" ;;
push-half|push-slow) # the copy to a box, with rsync's --timeout: the same watch, as it runs over the same line
  mkdir "$T/up"; head -c 3000000 /dev/urandom > "$T/up/big"; faults push "${case#push-}"; s=$SECONDS; rc=0
  timeout 25 rsync -rlp --timeout=2 -e "$S/boat-ssh.sh" "$T/up/" "bx_0:/home/user/up/" 2>> "$T/err" || rc=$?
  if [ "$case" = push-slow ]; then [ "$rc" = 0 ] && cmp "$T/up/big" "$T/box/up/big" || fail "rc $rc"; [ $((SECONDS - s)) -ge 6 ] || fail "the line was not slow"
  else [ "$rc" != 0 ] && [ "$rc" != 124 ] || fail "rc $rc"; in_time 8; [ ! -e "$T/box/up/big" ] || fail "half a file has its name"; fi ;;
orphan) # rsync itself is killed: its line does not stay behind
  mkdir "$T/up"; echo x > "$T/up/f"; faults push start; timeout -s KILL 1 rsync -rlp --timeout=60 -e "$S/boat-ssh.sh" "$T/up/" "bx_0:/home/user/up/" 2>> "$T/err" || :
  grep -q push "$T/calls" || fail "the line was never there" ;;
told) # rsync's own timer was first: it ends its helpers with SIGUSR1, and the line goes with the watch
  mkdir "$T/up"; echo x > "$T/up/f"; faults push start; rsync -rlp --timeout=60 -e "$S/boat-ssh.sh" "$T/up/" "bx_0:/home/user/up/" 2>> "$T/err" &
  until grep -q push "$T/calls"; do sleep 0.1; done
  for p in $(mine); do case "$(tr '\0' ' ' < "/proc/$p/cmdline")" in *boat-line.py*) w=$p;; esac; done; kill -USR1 "$w"; wait || : ;;
*) fail "no such case" ;;
esac
: > "$T/over"; gone 50 || fail "still running: $(for p in $(mine); do tr '\0' ' ' < "/proc/$p/cmdline" | cut -c1-120 | head -1; done)"
! grep UNKNOWN "$T/calls" || fail "a call the stand-in does not know"
echo "ok: $case"
