#!/bin/bash
# Exercise the real gate with a synthetic Cargo listing and no compilation or publish.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib-bptmp.sh"
d=$(mktemp -d "$BP_TMP/gate-timeout.XXXXXX")
trap 'rm -rf "$d"' EXIT
mkdir -p "$d/native/host" "$d/bin"
export BUILD_ROOT=$d GPUI_DEV_DIR=$d/dev BP_GATE_OK=$d/ok BPT_BASE=$d/tmp
export PATH=$d/bin:$PATH BQ_HELD=1 BP_REMOTE_CORE=1 NO_SCCACHE=1 JOBS=1
export GATE_SKIP_SUITES="window voice guard" BP_GATE_TEST_SECS=1
unset MAIN_PREV BP_BOAT_IDX BACKPLANE_DEV_STATUS BP_NO_FLAKE_RETRY BACKPLANE_DEV_PROFILE
cat > "$d/bin/cargo" <<'SH'
#!/bin/sh
[ "$1" = test ] || { touch "$BUILD_ROOT/built"; exit 1; }
echo "  Executable unittests src/main.rs ($BUILD_ROOT/bin/fake-hub)"
SH
cat > "$d/bin/fake-hub" <<'SH'
#!/bin/sh
echo "$*" >> "$BUILD_ROOT/runs"
case " $* " in
  *" --exact "*) [ "$mode" = retry ] || exit 0;;
  *)
    echo 'test a ... FAILED'
    [ "$mode" = first ] || exit 101;;
esac
exec sleep 30
SH
chmod +x "$d/bin/"*
for mode in first retry recover; do
  export mode
  : > "$d/runs"
  rm -f "$d/dev/.last-failure"
  rc=0
  timeout -k 2 10 "$root/scripts/dev-build.sh" --gate --no-cut > "$d/log" 2>&1 || rc=$?
  if [ "$mode" = recover ]; then
    # An ordinary libtest failure still gets its successful retry and reaches the fake build.
    grep -q 'flake-retry passed' "$d/log" && [ -e "$d/built" ] || { cat "$d/log"; exit 1; }
    continue
  fi
  [ "$rc" = 1 ] && grep -q 'fake-hub timed out after 1s' "$d/dev/.last-failure" && [ ! -e "$d/built" ] ||
    { cat "$d/log"; exit 1; }
  if [ "$mode" = first ]; then
    # An unrelated FAILED line cannot turn an incomplete run into a passing retry.
    [ "$(wc -l < "$d/runs")" = 1 ]
  else
    grep -q 'a --exact --test-threads=1' "$d/runs"
  fi
done
echo 'dev-build timeout checks passed'
