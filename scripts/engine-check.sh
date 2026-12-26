#!/bin/bash
# engine-check.sh: does the client compile with the embedded browser engine, tests included? The merge gate's step for a PR that touches the client
# (scripts/land-gate.sh). Its unit tests and its Windows check are built without the engine, so code only the engine's build has could break unseen.
# The features are those of the desktop's own main builds (scripts/dev-build.sh with BACKPLANE_DEV_PROFILE=1). `cargo check` makes no program: nothing
# here can ship, and release.yml still refuses a program built with dev-profile (scripts/check-no-dev-profile.sh).
# The engine's files are not in the repo: its crate fetches them the first time a target folder needs them. When they, or a crate, cannot be fetched
# (tried twice), that says nothing about the change: exit 3, "not checked", which the gate says in its summary and does not fail for.
# Exit 0 it compiles, 1 it does not, 3 not checked. Env: LAND_GATE_CARGO (the cargo command; default scripts/cargo-q).
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd); cargo=${LAND_GATE_CARGO:-$ROOT/scripts/cargo-q}
[ -f "$ROOT/scripts/lib-bptmp.sh" ] && . "$ROOT/scripts/lib-bptmp.sh"
export CEF_PATH=${CEF_PATH:-$HOME/.cache/backplane/cef-rs}   # a run on this machine: the copy dev-build.sh keeps (a Boat box has its own)
log=$(mktemp "${BP_TMP:-${TMPDIR:-/tmp}}/engine-check.XXXXXX") || exit 1; trap 'rm -f "$log"' EXIT
# not_fetched: it ended before any of our code was compiled, for want of a file from the network
not_fetched() {
  ! grep -qE '^error\[E[0-9]+\]|^error: could not compile' "$log" &&
    grep -qE 'failed to run custom build command for `cef-dll-sys|--offline was specified|failed to download|unable to get packages from source|[Cc]ould not resolve host|failed to get `[^`]*` as a dependency' "$log"; }
cd "$ROOT/native/gpui" || exit 1
for offline in --offline ''; do   # the second time the network may be asked for a crate this machine lacks (on a box it always may)
  "$cargo" check --locked ${offline:+"$offline"} --features cef,dev-profile --tests 2>&1 | tee "$log"; rc=${PIPESTATUS[0]}
  [ "$rc" = 0 ] && exit 0
  not_fetched || exit 1
  echo "engine-check: the engine or a crate could not be fetched${offline:+: trying once more}"
done
echo "engine-check: NOT CHECKED: whether the client compiles with the embedded browser engine is not known (run scripts/engine-check.sh)"
exit 3
