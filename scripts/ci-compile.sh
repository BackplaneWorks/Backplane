#!/bin/bash
# ci-compile.sh [host|gpui|guard|bins|audit ...]: what a pull request compiles without running it (ci.yml, job `compile`; scripts/ci-plan.py says which).
#   host gpui guard   the crate and its tests for x86_64-pc-windows-gnu, as scripts/windows-check.sh has it for a lane: an error in code that is Windows' alone
#   audit             the one exception: the guard's tests, half a minute, when only the sources they read changed
#   bins              the hub's programs without cfg(test): product code that names a test-only item
# One line of work a crate, side by side: the hub's two share a target directory, so they take turns.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd); export WIN_MINGW_FETCH=1
. "$root/scripts/lib-winmingw.sh"
win=; bins=; audit=; for w in "$@"; do case "$w" in host|gpui|guard) win="$win $w";; bins) bins=1;; audit) audit=1;; *) echo "ci-compile: unknown: $w" >&2; exit 2;; esac; done
[ "$#" -gt 0 ] || { echo "ci-compile: nothing to compile" >&2; exit 2; }
[ -z "$win" ] || win_mingw_env || exit   # (after `||` its own search for a toolchain may come back empty without ending this script)
heavy() { ${BP_HEAVY:-} "$@"; }
one() { # one CRATE
  local s=$SECONDS
  cd "$root/native/$1"
  case " $win " in *" $1 "*) heavy cargo check --locked --target x86_64-pc-windows-gnu --all-targets || { echo "::error::native/$1 does not compile for Windows"; return 1; };; esac
  [ "$1$bins" != host1 ] || heavy cargo check --locked --bins || { echo "::error::the hub's programs do not compile without cfg(test)"; return 1; }
  [ "$1$audit" != guard1 ] || heavy cargo test --locked || { echo "::error::the guard's tests failed"; return 1; }
  echo "ci-compile: $1: $((SECONDS - s))s"
}
pids=(); rc=0
for c in host gpui guard; do
  case " $win ${bins:+host} ${audit:+guard} " in *" $c "*) ( set -e; one "$c" ) 2>&1 & pids+=("$!");; esac
done
for p in "${pids[@]}"; do wait "$p" || rc=1; done
exit "$rc"
