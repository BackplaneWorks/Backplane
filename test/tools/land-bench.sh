#!/bin/bash
# What one green land costs outside its gate: scripts/land.sh run to a merge against a local bare origin and the stand-in gh (test/land/fake-gh),
# with every gh call and every git call that goes to origin counted, and, with LAND_BENCH_LATENCY=1, each made to take what the real one took here
# (gh and git fetch measured against GitHub on 2026-12-18; `pr create`, `pr merge` and `git push` are estimates and said so). No network, no GitHub.
#   test/tools/land-bench.sh [LAND_SH]      LAND_SH: the land.sh to measure (default scripts/land.sh of this checkout)
# Prints, for a new PR that merges CLEAN and for one merged with the admin bypass: calls before the lock, calls inside the land lock, and seconds.
set -u
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../.." && pwd); LAND=$(realpath "${1:-$ROOT/scripts/land.sh}")
unset LAND_COPY LAND_HERE LAND_TEST LAND_PHASE LAND_GATED LAND_L0 GH_TOKEN BP_LOCK_NAME
T=$(mktemp -d "${TMPDIR:-/tmp}/land-bench.XXXXXX"); trap 'rm -rf "$T"' EXIT
export TMPDIR=$T/tmp ORIGIN=$T/origin.git FAKE=$T/fake LAND_REPO=x/y LAND_POLL_S=0 LAND_MIN_FREE_GB=0 CALLS=$T/calls REALGIT=$(command -v git) FAKEGH=$ROOT/test/land/fake-gh
export BACKPLANE_LOCK_URL=http://127.0.0.1:9 BACKPLANE_LOCK_HOME=$T/nohub BACKPLANE_LOCK_DIR=$T/locks; mkdir -p "$TMPDIR" "$T/locks" "$FAKE" "$T/bin"
# the stand-ins: each call written to $CALLS as "<in|out> <seconds it is made to take> <what>" ("in": the land lock is held, BP_LOCK_NAME=land)
cat > "$T/bin/gh" <<'EOS'
#!/bin/bash
case "$1 $2" in "auth token") d=0.02;; "api user") d=0.37;; "api repos/"*) d=0.49;; "pr list") d=0.38;; "pr view") d=0.55;; "pr create") d=1.0;; "pr merge") d=1.5;; *) d=0.4;; esac
[ "${BP_LOCK_NAME:-}" = land ] && w=in || w=out
echo "$w $d gh $1 $2" >> "$CALLS"; [ -z "${LAND_BENCH_LATENCY:-}" ] || sleep "$d"
exec "$FAKEGH" "$@"
EOS
cat > "$T/bin/git" <<'EOS'
#!/bin/bash
for a in "$@"; do case "$a" in fetch) d=0.43;; push) d=1.2;; -*) continue;; *) d=;; esac; break; done
if [ -n "$d" ]; then [ "${BP_LOCK_NAME:-}" = land ] && w=in || w=out; echo "$w $d git $a" >> "$CALLS"; [ -z "${LAND_BENCH_LATENCY:-}" ] || sleep "$d"; fi
exec "$REALGIT" "$@"
EOS
chmod +x "$T/bin/gh" "$T/bin/git"; export LAND_GH=$T/bin/gh
email=231940135+i2cjak@users.noreply.github.com
export GIT_AUTHOR_NAME=i2cjak GIT_AUTHOR_EMAIL=$email GIT_COMMITTER_NAME=i2cjak GIT_COMMITTER_EMAIL=$email
git init -q --bare -b main "$ORIGIN"; W=$T/main; git clone -q "$ORIGIN" "$W" 2>/dev/null; git -C "$W" checkout -q -b main 2>/dev/null
mkdir -p "$W/scripts"; cp "$LAND" "$W/scripts/land.sh"; cp "$ROOT/scripts/bp-lock.sh" "$ROOT/scripts/i18n-gate.sh" "$W/scripts/"; printf '#!/bin/sh\nexit 0\n' > "$W/scripts/check-author.sh"; chmod +x "$W/scripts/"*
echo base > "$W/f"; git -C "$W" add -A; git -C "$W" commit -qm base; git -C "$W" push -q origin main
export LAND_TEST=true
one() { # one NAME ENV...: a new lane with one commit, landed; the calls and the time it took
  local name=$1 lane=$T/$1; shift
  git -C "$W" worktree add -q -b "$name" "$lane" main 2>/dev/null; echo "$name" > "$lane/doc-$name"; git -C "$lane" add -A; git -C "$lane" commit -qm "docs: $name"
  : > "$CALLS"; local s=$(date +%s.%N) rc=0
  (cd "$lane" && env PATH="$T/bin:$PATH" "$@" sh scripts/land.sh > "$T/$name.out" 2>&1) || rc=$?
  local e=$(date +%s.%N)
  [ "$rc" = 0 ] && grep -q "^land: landed $name" "$T/$name.out" || { echo "land-bench: $name did not land (rc $rc):"; cat "$T/$name.out"; exit 1; }
  awk -v n="$name" -v wall="$(echo "$e - $s" | bc)" -v lat="${LAND_BENCH_LATENCY:-}" '
    { c[$1]++; t[$1] += $2; k[$1 " " $3 " " $4 ($3 == "gh" ? " " $5 : "")]++ }
    END { printf "%-14s calls to origin/GitHub: %d before the lock (%.2f s as measured), %d in the land lock (%.2f s as measured)%s\n", n, c["out"], t["out"], c["in"], t["in"], lat != "" ? sprintf("; this run %.2f s", wall) : sprintf("; this run, no latency, %.2f s", wall)
          for (x in k) printf "    %2d  %s\n", k[x], x | "sort -k2,2r -k3"; close("sort -k2,2r -k3") }' "$CALLS"; }
echo CLEAN > "$FAKE/mergestate"; echo APPROVED > "$FAKE/review"
one clean
echo BLOCKED > "$FAKE/mergestate"; echo REVIEW_REQUIRED > "$FAKE/review"
one admin FAKE_ADMIN=true
