#!/usr/bin/env bash
# Linux. Use the same profile, allocator and single-test process for both revisions.
set -eu
cd "$(dirname "$0")/.."
export BP_NO_BOAT=1 BACKPLANE_NO_SCOPE=1
unset DISPLAY WAYLAND_DISPLAY
for crate in ${*:-host gpui}; do
    case "$crate" in
        host) bin=backplane-hub ;;
        gpui) bin=backplane-gpui ;;
        *) echo "expected host or gpui" >&2; exit 2 ;;
    esac
    (cd "native/$crate" && ../../scripts/cargo-q test --offline --bin "$bin" --features memory-bench -- --ignored --exact memory_bench::workspace --nocapture --test-threads=1)
done
