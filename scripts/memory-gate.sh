#!/usr/bin/env bash
# Compare fresh processes to the recorded baseline. Keep the logs on failure.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build/memory
out=$(mktemp -d build/memory/run.XXXXXXXX)
echo "Writing samples to $out" >&2
for crate in host gpui; do
    scripts/memory-bench.sh "$crate" 2>&1 | tee "$out/$crate.log"
done
(cd web && bun memory-bench.ts) | tee "$out/web.log"
for mode in normal mixed images; do
    (cd web && bun memory-mixed.ts "$mode") | tee "$out/$mode.json"
done
(cd web && bun memory-mixed.ts normal warm) | tee "$out/warm.json"
exec python3 scripts/memory-budget.py "$out" "$@"
