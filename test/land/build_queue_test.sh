#!/bin/bash
set -eu
. "$(dirname "$0")/../../scripts/lib-buildslot.sh"
d=$(mktemp -d "$BP_TMP/queue.XXXXXX")
trap 'rm -rf "$d"' EXIT
stamp=$(bq_start $$)
if [ -r "/proc/$$/stat" ]; then
  [ "$stamp" = "$(sed 's/^.*) //' "/proc/$$/stat" | cut -d' ' -f20)" ]
fi
for n in 13 11 12; do touch "$d/line.$n.$$.$stamp"; done
touch "$d/line.10.$$.0" "$d/boatline.14.$$.$stamp"
[ "$(bq_line "$d")" = "$(printf '%s\n' "$d"/line.1{1,2,3}.$$."$stamp")" ]
[ ! -e "$d/line.10.$$.0" ]
[ "$(bq_line "$d" boatline)" = "$d/boatline.14.$$.$stamp" ]
