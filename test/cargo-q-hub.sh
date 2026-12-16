#!/bin/bash
set -eu
root=$(git rev-parse --show-toplevel)
. "$root/scripts/lib-bptmp.sh"
d=$(mktemp -d "$BP_TMP/cargo-hub.XXXXXX")
trap 'rm -rf "$d"' EXIT
mkdir -p "$d"/{bin,native/host,native/gpui}
export BQ_HELD=1 NO_SCCACHE=1 PATH=$d/bin:$PATH LOG=$d/log CARGO_TARGET_DIR=$d/target BPT_BASE=$d/temp
unset BP_BOAT_IDX BP_TEST_REPORT_COMPILER BUILD_SLOTS BQ_MAX_JOBS
cat > "$d/bin/cargo" <<'SH'
#!/bin/bash
if [ -n "${CHECK_JOBS:-}" ]; then
  case " $* " in
    *" --no-run "*) [ "$3" = 1 ] || exit 45;;
    *) [ "$3" -gt 1 ] || exit 46;;
  esac
fi
echo "$*" | sed -E 's/ -j [0-9]+ / /' >> "$LOG"
case " $* " in *" --no-run "*) exit "${PRE_RC:-0}";; esac
exit "${RUN_RC:-0}"
SH
chmod +x "$d/bin/cargo"
cd "$d/native/host"
q=$root/scripts/cargo-q
"$q" test --locked --offline -- --skip example
printf '%s\n' 'test --locked --offline --no-run --bin backplane-hub' 'test --locked --offline -- --skip example' | diff -u - "$LOG"
: > "$LOG"
BP_ON_BOAT=1 BP_NO_BOAT=1 CHECK_JOBS=1 bash -c '
  awk() {
    case "$*" in *"/proc/meminfo"*) echo 15;; *) command awk "$@";; esac
  }
  nproc() { echo 8; }
  export -f awk nproc
  "$1" test --locked --
' sh "$q"
: > "$LOG"
rc=0; PRE_RC=43 "$q" test --locked -- || rc=$?
[ "$rc" = 43 ] && [ "$(wc -l < "$LOG")" = 1 ] || exit 1
: > "$LOG"
rc=0; RUN_RC=42 "$q" test --locked -- || rc=$?
[ "$rc" = 42 ] && [ "$(wc -l < "$LOG")" = 2 ] || exit 1
: > "$LOG"
"$q" test --offline filtered
"$q" test --lib
"$q" test -j1 --locked
"$q" test --no-run
cd ../gpui
"$q" test --locked --offline
[ "$(wc -l < "$LOG")" = 5 ]
echo "ok: sequence plain hub tests, preserve filters and propagate either failure"
