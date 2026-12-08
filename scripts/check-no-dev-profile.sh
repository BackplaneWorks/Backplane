#!/bin/bash
# check-no-dev-profile.sh [BINARY...]: developer profiling (cargo feature `dev-profile`, docs/DEV-PROFILE.md) never ships.
#   1. no workflow or release/land script turns the feature on (`--features ...dev-profile`, `BACKPLANE_DEV_PROFILE=1`);
#   2. no BINARY given carries bp_prof::MARKER, the string only a dev-profile build has (release.yml runs this on the built hub and window,
#      which covers nightly.yml too: it builds through release.yml).
# Exit 0 clean, 1 on a leak, 2 on a binary it cannot read.
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd); MARK=backplane-dev-profile-enabled; bad=0
for f in "$ROOT"/.github/workflows/*.yml "$ROOT"/scripts/release*.sh "$ROOT"/scripts/land*.sh "$ROOT"/scripts/main-build.sh; do
  [ -f "$f" ] || continue
  hits=$(grep -nE -- '--features[ =]+[^#]*dev-profile|BACKPLANE_DEV_PROFILE=1' "$f" | grep -vE '^[0-9]+:[[:space:]]*#')   # (comments that name it are fine)
  if [ -n "$hits" ]; then echo "check-no-dev-profile: $f turns dev-profile on:" >&2; printf '%s\n' "$hits" >&2; bad=1; fi
done
for b in "$@"; do
  [ -f "$b" ] && [ -r "$b" ] || { echo "::error::check-no-dev-profile: missing or unreadable $b" >&2; exit 2; }
  rc=0; grep -aq "$MARK" "$b" || rc=$?
  if [ "$rc" -eq 0 ]; then echo "::error::$b was built with feature dev-profile (developers only, never in a nightly or release)" >&2; bad=1
  elif [ "$rc" -ne 1 ]; then echo "::error::check-no-dev-profile: could not scan $b (grep exit $rc)" >&2; exit 2; fi
done
[ "$bad" = 0 ] && echo "check-no-dev-profile: clean (${#@} binaries scanned)"
exit $bad
