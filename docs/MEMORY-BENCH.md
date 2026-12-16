# Workspace memory benchmarks

Run `scripts/memory-gate.sh` from the worktree root on Linux. It prints a directory
under `build/memory` containing the raw samples. Keep generated results outside Git.
The default gate checks the retained and peak Rust heap, allocation traffic,
struct sizes, hub RSS and Bun cache budgets against the measured reference
values in `scripts/memory-budget.py`. Use `--heap-only` to exclude process RSS.
The strict 50 MiB and 10× total RSS limits can fail even when the heap passes.

Each native workload runs alone with the `memory-bench` feature. The allocator
counts successful Rust allocation requests across threads, including the new
size of each reallocation. It subtracts initial live bytes for the retained and
peak measurements. The hub uses 96 projects, 576 threads and 62,720 messages.
It drains deferred work before teardown. A shared value is counted where the
last reference drops. The GPUI test includes alternating thread and plot
returns. Bun measures heap after collection and reports cold and warmed caches
separately.

## Comparing builds

Save the sample directories from two runs as `BASE` and `CANDIDATE` shell variables.
For a full comparison on the same host, use the same compiler, Bun version and
workload for both. Budget failures return 1. The separate verifier checks sample
consistency and arithmetic regardless of the budget result.

```bash
scripts/memory-budget.py --baseline "$BASE" "$CANDIDATE" > build/memory/report.md
python3 -B scripts/memory-proof-check.py "$BASE" "$CANDIDATE" --report build/memory/report.md
```

## Standalone hub

For each revision, set `OUT` to its sample directory. Build the normal server
without the test allocator and collect the following files before changing
revisions. Use the same profile on both sides. The socket driver creates a
private home and stand-ins. It uses four clients for sequential views and
four, five and eight concurrent clients for warm revisits and stale tokens.

```bash
profile=release  # or fast
(cd native/host && ../../scripts/cargo-q build --locked --offline --profile "$profile" --bin backplane-hub)
probe=(python3 -B test/e2e/memory_workspace.py --profile "$profile")
"${probe[@]}" --verify > "$OUT/verify-$profile.jsonl"
for n in '' 2 3; do
    "${probe[@]}" > "$OUT/server$n-$profile.jsonl"
    "${probe[@]}" --stress > "$OUT/stress$n-$profile.jsonl"
done
```

After collecting both sides, compare per-run medians and verify mapping partitions,
warm delta counts and independent reconstructions.

```bash
scripts/memory-budget.py --server --profile "$profile" --baseline "$BASE" "$CANDIDATE" > build/memory/server.md
python3 -B scripts/memory-proof-check.py --profile "$profile" "$BASE" "$CANDIDATE" --report build/memory/server.md
```

RSS includes resident executable and library pages. Anonymous, private dirty
and allocator counters overlap. Avoid adding them to RSS. The optional
`--desktop` probe uses a worktree-built client with Xvfb, i3 and Mesa.
