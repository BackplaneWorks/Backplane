#!/bin/bash
# ci-nextest.sh ARGS...: `cargo nextest run ARGS --no-fail-fast` for ci.yml, and one more chance for tests a starved machine failed.
# A virtual machine may get far less processor than it shows (Linux counts what its host withheld as `steal`), and then tests that wait for something for a
# limited time fail with nothing wrong. So: when tests failed and the host withheld BP_CI_STEAL_PCT (20) percent or more of the processor time wanted during
# the run, the failed ones, at most 25, run once more, two at a time with the machine to themselves. What fails again fails the job; what passes is named
# as a warning. On a machine that had its processor, and where steal is not counted (macOS, Windows), a failure is a failure.
set -uo pipefail
steal() { [ ! -r "${BP_CI_STAT:-/proc/stat}" ] || awk '/^cpu /{ print $2 + $3 + $4 + $7 + $8, $9 }' "${BP_CI_STAT:-/proc/stat}"; }
log=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/nextest.XXXXXX") || exit 1; trap 'rm -f "$log"' EXIT
was=$(steal)
${BP_HEAVY:-} cargo nextest run "$@" --no-fail-fast 2>&1 | tee "$log"; rc=${PIPESTATUS[0]}
[ "$rc" != 0 ] || exit 0
now=$(steal); [ -n "$was" ] && [ -n "$now" ] || exit "$rc"
pct=$(awk -v a="$was" -v b="$now" 'BEGIN { split(a, x); split(b, y); u = y[1] - x[1]; s = y[2] - x[2]; print (u + s > 0) ? int(100 * s / (u + s)) : 0 }')
plain=$(sed $'s/\x1b\\[[0-9;]*m//g' "$log")
# the names, from the summary's lines: `FAIL [ 1.234s] (12/34) package::binary module::test`; another way to end (a signal, a leak) is no matter of time
failed=$(printf '%s\n' "$plain" | sed -nE 's/^ *(TRY [0-9]+ )?(FAIL|TIMEOUT) \[[^]]*\] *(\( *[0-9]+\/[0-9]+\) *)?[^ ]+ ([A-Za-z0-9_:]+)$/\4/p' | sort -u)
n=$(printf '%s' "$failed" | grep -c .); said=$(printf '%s\n' "$plain" | sed -nE 's/^ *Summary .* tests run: .*/&/p' | tail -n 1 | grep -oE '[0-9]+ (failed|timed out)' | awk '{ n += $1 } END { print n + 0 }')
if [ "$pct" -lt "${BP_CI_STEAL_PCT:-20}" ]; then echo "ci-nextest: the host withheld $pct% of the processor time: no second chance"; exit "$rc"; fi
if [ "$n" = 0 ] || [ "$n" != "$said" ] || [ "$n" -gt 25 ]; then echo "ci-nextest: $said tests failed, $n of them by name: no second chance"; exit "$rc"; fi
echo "ci-nextest: the host withheld $pct% of the processor time during this run: the $n failed tests again, by themselves"
only=$(printf '%s\n' "$failed" | sed 's/.*/test(=&)/' | paste -sd '|' - | sed 's/|/ | /g')
# without the first run's own filter and retries: an `-E` of its own, and every other argument as it was
again=(); skip=; for a in "$@"; do if [ -n "$skip" ]; then skip=; continue; fi; case "$a" in -E|--retries) skip=1;; *) again+=("$a");; esac; done
cargo nextest run ${again[@]+"${again[@]}"} --no-fail-fast --test-threads 2 -E "$only" || { echo "::error::failed twice, the second time with the machine to themselves"; exit 1; }
printf '%s\n' "$failed" | sed "s/.*/::warning::passed only with the machine to itself (the host withheld $pct% of the processor): &/"
