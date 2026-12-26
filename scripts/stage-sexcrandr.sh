#!/bin/sh
# scripts/stage-sexcrandr.sh STAGE DEV: put the photo renderer (SexyRendr) into a staged dev build (scripts/dev-build.sh). Program, assets,
# libraries and Python part are always one set of sources, because they read each other's files:
#   this checkout's: the program from build-sexcrandr.sh --dev-cache (built when its sources changed, copied otherwise), the Python part
#     (deploy/sexcrandr) from the checkout itself, so a change in Python alone needs no compiler;
#   or, when that cannot be built (no compiler, no SDK here, a compile error), the whole renderer of the build now current. Then the reason and
#     its age go to stdout, one line, for dev-build.sh to say at its end.
# Only for a dev folder that has a renderer (DEV/sexcrandr, docs/PHONE-DATA.md). A publish downloads nothing: --dev-cache by hand does, once. SEXCRANDR_BUNDLE is
# dev-cut.sh's and wins over all of this.
set -u
D=$1; DEV=$2
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[ -z "${SEXCRANDR_BUNDLE:-}" ] || exit 0
own=$DEV/sexcrandr; log=$DEV/.sexcrandr-build.log; secs=${SEXCRANDR_BUILD_SECS:-900}
[ -x "$own/backplane-sexcrandr" ] || exit 0
# links where the folders share a disk: dev-cut.sh makes the real copy
put() { cp -al "$1" "$D/" 2>/dev/null || cp -a "$1" "$D/"; }
why=
if from=$(SEXCRANDR_OFFLINE=1 timeout -k 5 "$secs" sh "$ROOT/scripts/build-sexcrandr.sh" --dev-cache 2> "$log"); then py=$ROOT/deploy/sexcrandr
else
  why=$(grep -m1 -E 'rror:|not found' "$log" || grep -v '^[[:space:]]*$' "$log" | tail -1); why=$(echo "$why" | tr -d '\r' | cut -c1-200); why=${why:-stopped after $secs s}
  from=$DEV/builds/$(head -1 "$DEV/CURRENT" 2>/dev/null); [ -x "$from/backplane-sexcrandr" ] || from=$own
  py=$from/sexcrandr-py
fi
if put "$from/backplane-sexcrandr" && put "$from/sexcrandr-assets" && put "$from/sexcrandr-lib" && cp -a "$py" "$D/sexcrandr-py" &&
  { [ ! -d "$own/sexcrandr-venv" ] || put "$own/sexcrandr-venv"; }; then
  [ -z "$why" ] || echo "the photo renderer in this build is OLD, of $(date -r "$from/backplane-sexcrandr" '+%F %H:%M'): this checkout's could not be built ($why; see $log)"
else
  rm -rf "$D/backplane-sexcrandr" "$D"/sexcrandr-*
  echo "the photo renderer could not be copied from $from"
fi
