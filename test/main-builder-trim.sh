#!/bin/bash
# Only a made-up target, including its build locks.
set -eu
python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 11))' || exit 0
# Only this session creates or opens the private target. Unrelated services
# on the host can share our uid while denying access to their /proc entries.
if [ "${1:-}" != --session ]; then exec setsid --wait bash "$0" --session; fi
repo=$(cd "$(dirname "$0")/.." && pwd)
. "$repo/scripts/lib-bptmp.sh"
base=$(mktemp -d "$BP_TMP/main-trim.XXXXXX")
cache=$base
trap 'rm -rf -- "$base" "$cache"' EXIT
# Some filesystems report mtime for atime even after touch -a. Put just the
# tiny cache and its hard link on tmpfs there. The fake checkout needs exec.
touch -d '22 days ago' "$base/stamp"
touch -a "$base/stamp"
if [ "$(stat -c %X "$base/stamp")" = "$(stat -c %Y "$base/stamp")" ]; then
  cache=$(mktemp -d /dev/shm/main-trim.XXXXXX)
fi
export BP_DATA=$cache MAIN_TARGET=$cache/main-build GC_CTIME=0
profile=$MAIN_TARGET/host/fast
inc=$profile/incremental
mkdir -p "$inc"
touch "$profile"/.cargo-{build-lock,artifact-lock,lock}
run_trim() { "$repo/scripts/worktree-gc.sh" --main-incremental-only "$@"; }
group() { printf '%s/%s-%013d' "$inc" "$1" "$2"; }
session=s-abc-def-0123456789012345678901234
make_group() {
  local d
  d=$(group "$1" "$2")
  mkdir -p "$d/$session"
  echo data > "$d/$session/query-cache.bin"
  find "$d" -exec touch -d "$3 days ago" {} +
}
for crate in first second; do
  make_group "$crate" 1 20
  make_group "$crate" 2 12
  make_group "$crate" 3 9
done
make_group young 1 2
make_group young 2 1
make_group young 3 0
for n in 4 5 6 7 9; do make_group first "$n" 22; done
ln "$(group first 4)/$session/query-cache.bin" "$cache/link"
ln -s "$base" "$(group first 5)/$session/linked"
touch "$(group first 6)/.bp-keep"
mkdir "$(group first 7)/s-abc-def-working"
make_group young 8 22
touch -a "$(group young 8)/$session/query-cache.bin"
exec 7<"$(group first 9)/$session/query-cache.bin"
ln -s "$MAIN_TARGET/host" "$MAIN_TARGET/gpui"
out=$(run_trim --dry-run)
echo "$out"
grep -q 'dry-run 2 groups .* bytes' <<<"$out"
for lock in "$MAIN_TARGET" "$profile/.cargo-build-lock"; do
  ( flock -s 8; run_trim --apply ) 8<"$lock"
  test -d "$(group first 1)" && test -d "$(group second 1)" || exit 1
done
# Make the permission races deterministic. The child holds an inherited fd
# without naming the group in its command line or environment.
python3 -I - "$repo/scripts/worktree-gc.sh" "$session" <<'PY'
import os, subprocess, sys
from pathlib import Path

inc = Path(os.environ["MAIN_TARGET"])/"host/fast/incremental"
first, second = (inc/(name + "-0000000000001") for name in ("first", "second"))
trim = [sys.argv[1], "--main-incremental-only"]
child = """
import ctypes, sys
prctl = ctypes.CDLL(None).prctl
assert prctl(4, 0, 0, 0, 0) == 0  # PR_SET_DUMPABLE
print("ready", flush=True)
if sys.stdin.readline().strip() == "readable":
    assert prctl(4, 1, 0, 0, 0) == 0
    sys.stdin.read()
"""

def reader(detached=False):
    with open(os.devnull if detached else first/sys.argv[2]/"query-cache.bin") as f:
        return subprocess.Popen([sys.executable, "-I", "-c", child], start_new_session=detached,
                                pass_fds=(f.fileno(),), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

with reader(detached=True) as service:
    assert service.stdout.readline().strip() == "ready"
    # A same-uid service outside this test session cannot stall the fixture.
    out = subprocess.check_output(trim, text=True)
    assert "dry-run 2 groups" in out, out
    for action in ("readable", "exit"):
        with reader() as worker:
            assert worker.stdout.readline().strip() == "ready"
            try: os.readlink(f"/proc/{worker.pid}/cwd")
            except PermissionError: pass
            else: break  # A privileged test process can inspect even this child.
            if action == "readable":
                out = subprocess.check_output(trim + ["--apply"], text=True)
                assert "main incremental stopped" in out and f"/proc/{worker.pid}/" in out, out
                assert first.exists() and second.exists()
            with subprocess.Popen(trim, stdout=subprocess.PIPE, text=True) as sweep:
                line = sweep.stdout.readline()
                assert "retrying" in line and f"/proc/{worker.pid}/" in line, line
                print(line.strip())
                worker.stdin.write(action + "\n")
                worker.stdin.flush()
                out = sweep.communicate(timeout=15)[0]
                assert sweep.returncode == 0 and "stopped" not in out, out
                assert str(second) in out and (str(first) in out) == (action == "exit"), out
PY
run_trim --apply
for crate in first second; do
  test ! -e "$(group "$crate" 1)"
  for n in 2 3; do test -d "$(group "$crate" "$n")"; done
done
for n in 4 5 6 7 9; do test -d "$(group first "$n")"; done
test -d "$(group young 1)"
test -d "$(group young 8)"
test -f "$cache/link"
test -L "$MAIN_TARGET/gpui"
# Run the actual loop with a fake checkout and no network, builds, janitor or notifications.
export MAIN_WT=$base/fake MAIN_NOTIFY=0 MAIN_MIN_FREE_GB=0
mkdir -p "$MAIN_WT"/{.git,scripts,bin}
cp "$repo/scripts/main-build.sh" "$MAIN_WT/scripts/"
export PATH=$MAIN_WT/bin:$PATH
cat > "$MAIN_WT/bin/git" <<'SH'
#!/bin/bash
case "$*" in
  *"worktree list"*) echo "worktree $MAIN_WT";;
  *rev-parse*) echo abc123;;
esac
SH
cat > "$MAIN_WT/scripts/dev-build.sh" <<'SH'
#!/bin/bash
set -eu
for fd in /proc/$$/fd/*; do [ "$(readlink "$fd")" != "$MAIN_TARGET" ] || exit 99; done
case "$END_GATE" in
  KILL|TERM) kill -"$END_GATE" "$$";;
  stop)
    trap 'sleep 2; if ! flock -xn "$MAIN_TARGET" true; then touch "$GPUI_DEV_DIR/clean"; fi' EXIT
    trap 'exit 143' TERM
    touch "$GPUI_DEV_DIR/ready"
    sleep 15;;
esac
SH
chmod +x "$MAIN_WT/bin/git" "$MAIN_WT/scripts/dev-build.sh"
for END_GATE in KILL TERM stop; do
  export END_GATE GPUI_DEV_DIR=$base/$END_GATE
  "$MAIN_WT/scripts/main-build.sh" --once &
  loop=$!
  if [ "$END_GATE" = stop ]; then
    for ((i=0; i<200; i++)); do [ -f "$GPUI_DEV_DIR/ready" ] && break; sleep .05; done
    test -f "$GPUI_DEV_DIR/ready"
    if flock -xn "$MAIN_TARGET" true; then exit 1; fi
    kill -TERM "$loop"
    wait "$loop"
    test -f "$GPUI_DEV_DIR/clean"
    echo "stop waited for 2 s cleanup under lock"
    flock -xn "$MAIN_TARGET" true
  else
    rc=0; wait "$loop" || rc=$?
    test "$rc" = "$((128 + $(kill -l "$END_GATE")))"
  fi
done
echo 'main-builder-trim ok'
