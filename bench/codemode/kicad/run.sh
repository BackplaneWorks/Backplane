#!/bin/bash
# Run from a Backplane worktree. Pass an installed runtime directory and a
# free loopback port. Keep only metrics in the output JSON.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
. scripts/lib-bptmp.sh
rt=${1:?KiCad runtime directory required}
port=${2:?free test port required}
shift 2
base=bench/codemode/kicad
hub=${HUB:-$PWD/native/host/target/fast/backplane-hub}
test -x "$hub" && test -x "$rt/bin/kicad-cli" || { echo "Missing hub or KiCad CLI" >&2; exit 1; }
dir=$(mktemp -d "$BP_TMP/kicad-bench.XXXXXXXX")
work=$dir/fixture
echo "Disposable benchmark under $dir" >&2
bun "$base/fixture.mjs" "$hub" "$rt" "$work" "$port" >"$dir/fixture.log" 2>&1 &
pid=$!
finish() {
    if [ -d "$work" ]; then touch "$work/stop"; fi
    wait "$pid" || tail -12 "$dir/fixture.log" >&2
}
trap finish EXIT
for _ in {1..300}; do
    [ ! -f "$work/fixture.json" ] || break
    kill -0 "$pid" 2>/dev/null || exit 1
    sleep .25
done
test -f "$work/fixture.json"
"${PYTHON:-python3}" "$base/compare.py" "$work" "$@" >&2
cat "$work/results.json"
